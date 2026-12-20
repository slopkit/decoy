//! Test fixture: a running Decoy, a fake "real" HTTPS origin, and a fake upstream DNS server.
//!
//! * `api.stripe.test` is the Intercepted Host. Upstream DNS says it lives at 127.0.0.1, where
//!   the origin listens on `origin.port`, so passthrough has somewhere real to go.
//! * `plain.test` and `gone.test` exist only in upstream DNS (203.0.113.7 and 203.0.113.50).

#![allow(dead_code)]

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, Once};

use decoy::{Config, Decoy};
use hickory_proto::op::{Message, MessageType, OpCode, Query};
use hickory_proto::rr::rdata::A;
use hickory_proto::rr::{Name, RData, Record, RecordType};
use http_body_util::{BodyExt, Full};
use hyper::body::Bytes;
use hyper::service::service_fn;
use hyper_util::rt::{TokioExecutor, TokioIo};
use rcgen::{
    BasicConstraints, CertificateParams, DistinguishedName, DnType, IsCa, Issuer, KeyPair,
    KeyUsagePurpose,
};
use serde_json::{Value, json};
use tokio::net::{TcpListener, TcpStream, UdpSocket};

pub use reqwest::StatusCode;

static PROVIDER: Once = Once::new();

pub fn install_crypto_provider() {
    PROVIDER.call_once(|| {
        // rustls 0.23.48 deprecates ring's provider (no post-quantum key exchange); SlopKit stays on ring by choice.
        #[allow(deprecated)]
        let _ = rustls::crypto::ring::default_provider().install_default();
    });
}

/// What the fake origin saw.
#[derive(Default)]
pub struct OriginSeen {
    pub count: AtomicUsize,
    pub requests: Mutex<Vec<Value>>,
}

pub struct Origin {
    pub port: u16,
    pub ca_pem: String,
    pub seen: Arc<OriginSeen>,
}

/// An HTTPS server with a certificate for api.stripe.test and localhost, from its own CA.
async fn start_origin(dir: &std::path::Path) -> Origin {
    let ca_key = KeyPair::generate().unwrap();
    let mut ca_params = CertificateParams::default();
    let mut dn = DistinguishedName::new();
    dn.push(DnType::CommonName, "test origin CA");
    ca_params.distinguished_name = dn;
    ca_params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    ca_params.key_usages = vec![KeyUsagePurpose::KeyCertSign];
    let ca_cert = ca_params.self_signed(&ca_key).unwrap();
    let issuer = Issuer::new(ca_params, ca_key);

    let leaf_key = KeyPair::generate().unwrap();
    let leaf_params =
        CertificateParams::new(vec!["api.stripe.test".to_owned(), "localhost".to_owned()]).unwrap();
    let leaf = leaf_params.signed_by(&leaf_key, &issuer).unwrap();

    // rustls 0.23.48 deprecates ring's provider (no post-quantum key exchange); SlopKit stays on ring by choice.
    #[allow(deprecated)]
    let mut config = rustls::ServerConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .unwrap()
    .with_no_client_auth()
    .with_single_cert(
        vec![leaf.der().clone()],
        rustls::pki_types::PrivateKeyDer::Pkcs8(leaf_key.serialize_der().into()),
    )
    .unwrap();
    config.alpn_protocols = vec![b"http/1.1".to_vec()];
    let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(config));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let seen = Arc::new(OriginSeen::default());
    let seen_task = seen.clone();
    tokio::spawn(async move {
        loop {
            let Ok((stream, _)) = listener.accept().await else {
                break;
            };
            let (acceptor, seen) = (acceptor.clone(), seen_task.clone());
            tokio::spawn(async move {
                let Ok(tls) = acceptor.accept(stream).await else {
                    return;
                };
                let service = service_fn(move |req: hyper::Request<hyper::body::Incoming>| {
                    let seen = seen.clone();
                    async move {
                        let (parts, body) = req.into_parts();
                        let body = body.collect().await.unwrap().to_bytes();
                        seen.count.fetch_add(1, Ordering::SeqCst);
                        let view = json!({
                            "method": parts.method.as_str(),
                            "path": parts.uri.path_and_query().map(|p| p.as_str()).unwrap_or("/"),
                            "host": parts.headers.get("host").and_then(|v| v.to_str().ok()),
                            "baggage": parts.headers.get("baggage").and_then(|v| v.to_str().ok()),
                            "body": String::from_utf8_lossy(&body),
                        });
                        seen.requests.lock().unwrap().push(view.clone());
                        Ok::<_, std::convert::Infallible>(
                            hyper::Response::builder()
                                .status(200)
                                .header("content-type", "application/json")
                                .header("x-origin", "real")
                                .body(Full::new(Bytes::from(
                                    json!({ "origin": "real", "saw": view }).to_string(),
                                )))
                                .unwrap(),
                        )
                    }
                });
                let _ = hyper_util::server::conn::auto::Builder::new(TokioExecutor::new())
                    .serve_connection(TokioIo::new(tls), service)
                    .await;
            });
        }
    });
    let ca_pem = ca_cert.pem();
    std::fs::write(dir.join("origin-ca.pem"), &ca_pem).unwrap();
    Origin { port, ca_pem, seen }
}

/// A DNS server for "the real internet".
async fn start_upstream_dns() -> SocketAddr {
    let socket = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let addr = socket.local_addr().unwrap();
    tokio::spawn(async move {
        let mut buf = [0u8; 1500];
        loop {
            let Ok((len, peer)) = socket.recv_from(&mut buf).await else {
                break;
            };
            let Ok(query) = Message::from_vec(&buf[..len]) else {
                continue;
            };
            let mut response = Message::response(query.metadata.id, OpCode::Query);
            response.metadata.recursion_available = true;
            let question = query.queries[0].clone();
            let ip = match question.name().to_ascii().trim_end_matches('.') {
                "api.stripe.test" => Some(Ipv4Addr::LOCALHOST),
                "plain.test" => Some(Ipv4Addr::new(203, 0, 113, 7)),
                "gone.test" => Some(Ipv4Addr::new(203, 0, 113, 50)),
                _ => None,
            };
            if let (Some(ip), RecordType::A) = (ip, question.query_type()) {
                response.add_answer(Record::from_rdata(
                    question.name().clone(),
                    30,
                    RData::A(A(ip)),
                ));
            }
            response.add_query(question);
            let _ = socket.send_to(&response.to_vec().unwrap(), peer).await;
        }
    });
    addr
}

pub struct Fixture {
    pub decoy: Decoy,
    pub dir: tempfile::TempDir,
    pub origin: Origin,
    pub upstream_dns: SocketAddr,
    pub ctl: reqwest::Client,
}

impl Fixture {
    pub async fn start() -> Fixture {
        Self::start_with(|_| {}).await
    }

    pub async fn start_with(customize: impl FnOnce(&mut Config)) -> Fixture {
        Self::start_full(customize, None).await
    }

    pub async fn start_full(
        customize: impl FnOnce(&mut Config),
        handlers: Option<Arc<dyn decoy::HandlerRuntime>>,
    ) -> Fixture {
        install_crypto_provider();
        let dir = tempfile::tempdir().unwrap();
        let origin = start_origin(dir.path()).await;
        let upstream_dns = start_upstream_dns().await;
        let loopback: SocketAddr = "127.0.0.1:0".parse().unwrap();
        let mut config = Config {
            state_dir: dir.path().join("state"),
            control_listen: loopback,
            dns_listen: Some(loopback),
            proxy_listen: Some(loopback),
            tls_listen: Some(loopback),
            http_listen: Some(loopback),
            dns_answer: vec![IpAddr::V4(Ipv4Addr::LOCALHOST)],
            upstream_dns,
            upstream_ca: vec![dir.path().join("origin-ca.pem")],
            transparent_https_port: origin.port,
            transparent_http_port: origin.port,
            ..Config::default()
        };
        customize(&mut config);
        let decoy = Decoy::start_with_handlers(config, handlers).await.unwrap();
        let ctl = reqwest::Client::builder().no_proxy().build().unwrap();
        Fixture {
            decoy,
            dir,
            origin,
            upstream_dns,
            ctl,
        }
    }

    pub fn ca_pem(&self) -> String {
        self.decoy.ca.cert_pem().to_owned()
    }

    pub fn url(&self, path: &str) -> String {
        format!("http://{}{}", self.decoy.control, path)
    }

    pub async fn api(
        &self,
        method: reqwest::Method,
        path: &str,
        body: Option<Value>,
    ) -> (StatusCode, Value) {
        let mut request = self.ctl.request(method, self.url(path));
        if let Some(body) = body {
            request = request.json(&body);
        }
        let response = request.send().await.unwrap();
        let status = response.status();
        let text = response.text().await.unwrap();
        (
            status,
            serde_json::from_str(&text).unwrap_or(Value::String(text)),
        )
    }

    pub async fn post(&self, path: &str, body: Value) -> (StatusCode, Value) {
        self.api(reqwest::Method::POST, path, Some(body)).await
    }

    pub async fn get(&self, path: &str) -> (StatusCode, Value) {
        self.api(reqwest::Method::GET, path, None).await
    }

    pub async fn delete(&self, path: &str) -> (StatusCode, Value) {
        self.api(reqwest::Method::DELETE, path, None).await
    }

    pub async fn put(&self, path: &str, body: Value) -> (StatusCode, Value) {
        self.api(reqwest::Method::PUT, path, Some(body)).await
    }

    /// Registers `api.stripe.test` with the given policy (a JSON value or shorthand string).
    pub async fn intercept(&self, policy: Value) {
        let (status, body) = self
            .post(
                "/hosts",
                json!({ "name": "api.stripe.test", "unmatched": policy }),
            )
            .await;
        assert!(status.is_success(), "{status}: {body}");
    }

    pub async fn add_rule(&self, rule: Value) -> String {
        let (status, body) = self.post("/rules", rule).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        body["id"].as_str().unwrap().to_owned()
    }

    pub async fn calls(&self, query: &str) -> Vec<Value> {
        let (status, body) = self.get(&format!("/calls?{query}")).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body["calls"].as_array().unwrap().clone()
    }

    fn builder(&self) -> reqwest::ClientBuilder {
        reqwest::Client::builder()
            .no_proxy()
            .tls_certs_only([reqwest::Certificate::from_pem(self.ca_pem().as_bytes()).unwrap()])
            .timeout(std::time::Duration::from_secs(15))
    }

    /// A client that uses Decoy as an HTTPS proxy and trusts only the Decoy CA.
    pub fn proxy_client(&self) -> reqwest::Client {
        self.builder()
            .proxy(reqwest::Proxy::all(format!("http://{}", self.decoy.proxy.unwrap())).unwrap())
            .build()
            .unwrap()
    }

    /// A client that resolves `host` through Decoy's DNS and connects to Decoy's TLS port,
    /// trusting only the Decoy CA. Returns the address DNS gave.
    pub async fn transparent_client(&self, host: &str) -> (reqwest::Client, Vec<Ipv4Addr>) {
        let ips = dns_a(self.decoy.dns_udp.unwrap(), host, false).await;
        assert!(!ips.is_empty(), "{host} did not resolve through Decoy DNS");
        let tls = self.decoy.tls.unwrap();
        let client = self
            .builder()
            .resolve(host, SocketAddr::new(IpAddr::V4(ips[0]), tls.port()))
            .build()
            .unwrap();
        (client, ips)
    }

    /// A client that trusts the Decoy CA and uses no proxy.
    pub fn plain_client(&self) -> reqwest::Client {
        self.builder().build().unwrap()
    }
}

/// Sends one A query to `server` and returns the addresses in the answer.
pub async fn dns_a(server: SocketAddr, name: &str, tcp: bool) -> Vec<Ipv4Addr> {
    let response = dns_query(server, name, RecordType::A, tcp).await;
    response
        .answers
        .iter()
        .filter_map(|r| match &r.data {
            RData::A(a) => Some(a.0),
            _ => None,
        })
        .collect()
}

pub async fn dns_query(
    server: SocketAddr,
    name: &str,
    record_type: RecordType,
    tcp: bool,
) -> Message {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let mut query = Message::query();
    query.metadata.message_type = MessageType::Query;
    query.metadata.recursion_desired = true;
    query.add_query(Query::query(Name::from_ascii(name).unwrap(), record_type));
    let bytes = query.to_vec().unwrap();
    let answer = if tcp {
        let mut stream = TcpStream::connect(server).await.unwrap();
        stream
            .write_all(&[&(bytes.len() as u16).to_be_bytes()[..], &bytes].concat())
            .await
            .unwrap();
        let mut len = [0u8; 2];
        stream.read_exact(&mut len).await.unwrap();
        let mut answer = vec![0u8; u16::from_be_bytes(len) as usize];
        stream.read_exact(&mut answer).await.unwrap();
        answer
    } else {
        let socket = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        socket.send_to(&bytes, server).await.unwrap();
        let mut buf = vec![0u8; 4096];
        let (len, _) = tokio::time::timeout(
            std::time::Duration::from_secs(5),
            socket.recv_from(&mut buf),
        )
        .await
        .expect("DNS timeout")
        .unwrap();
        buf.truncate(len);
        buf
    };
    Message::from_vec(&answer).unwrap()
}
