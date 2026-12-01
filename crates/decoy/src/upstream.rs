//! Reaching the real services: passthrough for Intercepted Hosts and tunnelling for everything
//! else in proxy mode.

use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result, anyhow};
use bytes::Bytes;
use http::{HeaderMap, HeaderName, Method, StatusCode, header};
use http_body_util::{BodyExt, Full};
use hyper_util::rt::TokioIo;
use rustls::pki_types::ServerName;
use tokio::net::TcpStream;
use tokio_rustls::TlsConnector;

use crate::dns;

pub struct Upstream {
    pub dns: SocketAddr,
    pub timeout: Duration,
    tls: TlsConnector,
}

/// The real service to reach.
#[derive(Clone, Copy)]
pub struct Target<'a> {
    pub https: bool,
    pub host: &'a str,
    pub port: u16,
    /// Resolve through the upstream resolver, not the system one (see [`Upstream::connect`]).
    pub bypass_decoy: bool,
}

pub struct ForwardRequest<'a> {
    pub method: &'a Method,
    pub path_and_query: &'a str,
    pub headers: &'a HeaderMap,
    pub body: Bytes,
}

pub struct UpstreamResponse {
    pub status: StatusCode,
    pub headers: HeaderMap,
    pub body: Bytes,
}

impl Upstream {
    /// `extra_roots` are PEM files added to the platform trust store, for origins behind a
    /// private CA.
    pub fn new(
        dns: SocketAddr,
        timeout: Duration,
        extra_roots: &[std::path::PathBuf],
    ) -> Result<Self> {
        let mut roots = rustls::RootCertStore::empty();
        let native = rustls_native_certs::load_native_certs();
        let (added, _ignored) = roots.add_parsable_certificates(native.certs);
        if added == 0 {
            tracing::warn!(
                "no platform root certificates found; passthrough to public HTTPS hosts will fail unless --upstream-ca is given"
            );
        }
        for path in extra_roots {
            let pem = std::fs::read(path).with_context(|| format!("reading {}", path.display()))?;
            for cert in rustls_pemfile::certs(&mut pem.as_slice()) {
                roots.add(cert.with_context(|| format!("parsing {}", path.display()))?)?;
            }
        }
        let mut config = rustls::ClientConfig::builder_with_provider(Arc::new(
            rustls::crypto::ring::default_provider(),
        ))
        .with_safe_default_protocol_versions()?
        .with_root_certificates(roots)
        .with_no_client_auth();
        config.alpn_protocols = vec![b"http/1.1".to_vec()];
        Ok(Upstream {
            dns,
            timeout,
            tls: TlsConnector::from(Arc::new(config)),
        })
    }

    /// Connects to the real `host:port`. With `bypass_decoy`, the name is resolved through the
    /// upstream resolver, because the system resolver may be Decoy itself and would hand us our
    /// own address.
    pub async fn connect(&self, host: &str, port: u16, bypass_decoy: bool) -> Result<TcpStream> {
        let ips: Vec<IpAddr> = if let Ok(ip) = host.parse() {
            vec![ip]
        } else if bypass_decoy {
            dns::resolve_upstream(self.dns, host).await?
        } else {
            tokio::net::lookup_host((host, port))
                .await?
                .map(|a| a.ip())
                .collect()
        };
        let mut last = anyhow!("{host} resolved to no addresses");
        for ip in ips {
            match tokio::time::timeout(self.timeout, TcpStream::connect((ip, port))).await {
                Ok(Ok(stream)) => {
                    let _ = stream.set_nodelay(true);
                    return Ok(stream);
                }
                Ok(Err(e)) => last = anyhow!("connecting to {ip}:{port}: {e}"),
                Err(_) => last = anyhow!("connecting to {ip}:{port}: timed out"),
            }
        }
        Err(last)
    }

    /// Sends one request to the real service and buffers the response.
    pub async fn forward(
        &self,
        target: &Target<'_>,
        request: ForwardRequest<'_>,
    ) -> Result<UpstreamResponse> {
        let Target {
            https,
            host,
            port,
            bypass_decoy,
        } = *target;
        let ForwardRequest {
            method,
            path_and_query,
            headers,
            body,
        } = request;
        tokio::time::timeout(self.timeout * 2, async {
            let tcp = self.connect(host, port, bypass_decoy).await?;
            let mut request = http::Request::builder().method(method).uri(path_and_query);
            let out = request.headers_mut().unwrap();
            for (name, value) in headers {
                if !is_hop_by_hop(name) && name != header::CONTENT_LENGTH && name != header::HOST {
                    out.append(name, value.clone());
                }
            }
            let default_port = if https { 443 } else { 80 };
            let authority = if port == default_port {
                host.to_owned()
            } else {
                format!("{host}:{port}")
            };
            out.insert(header::HOST, authority.parse()?);
            let request = request.body(Full::new(body))?;
            if https {
                let name = ServerName::try_from(host.to_owned())?;
                let tls = self
                    .tls
                    .connect(name, tcp)
                    .await
                    .context("TLS handshake with the real service")?;
                send(TokioIo::new(tls), request).await
            } else {
                send(TokioIo::new(tcp), request).await
            }
        })
        .await
        .map_err(|_| anyhow!("timed out"))?
    }
}

async fn send<I>(io: TokioIo<I>, request: http::Request<Full<Bytes>>) -> Result<UpstreamResponse>
where
    I: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static,
{
    let (mut sender, connection) = hyper::client::conn::http1::handshake(io).await?;
    tokio::spawn(async move {
        let _ = connection.await;
    });
    let response = sender.send_request(request).await?;
    let (parts, body) = response.into_parts();
    let body = body.collect().await?.to_bytes();
    let mut headers = parts.headers;
    strip_hop_by_hop(&mut headers);
    headers.remove(header::CONTENT_LENGTH);
    Ok(UpstreamResponse {
        status: parts.status,
        headers,
        body,
    })
}

pub fn is_hop_by_hop(name: &HeaderName) -> bool {
    matches!(
        name.as_str(),
        "connection"
            | "keep-alive"
            | "proxy-authenticate"
            | "proxy-authorization"
            | "proxy-connection"
            | "te"
            | "trailer"
            | "transfer-encoding"
            | "upgrade"
    )
}

pub fn strip_hop_by_hop(headers: &mut HeaderMap) {
    for name in [
        "connection",
        "keep-alive",
        "proxy-authenticate",
        "proxy-authorization",
        "proxy-connection",
        "te",
        "trailer",
        "transfer-encoding",
        "upgrade",
    ] {
        headers.remove(name);
    }
}
