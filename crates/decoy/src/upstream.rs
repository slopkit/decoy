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
use rustls_platform_verifier::Verifier;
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
    /// `extra_roots` are PEM files trusted on top of the platform verifier, for origins behind
    /// a private CA.
    pub fn new(
        dns: SocketAddr,
        timeout: Duration,
        extra_roots: &[std::path::PathBuf],
    ) -> Result<Self> {
        // Checked here, so a bad --upstream-ca file fails as it always did.
        let mut extra = Vec::new();
        let mut roots = rustls::RootCertStore::empty();
        for path in extra_roots {
            let pem = std::fs::read(path).with_context(|| format!("reading {}", path.display()))?;
            for cert in rustls_pemfile::certs(&mut pem.as_slice()) {
                let cert = cert.with_context(|| format!("parsing {}", path.display()))?;
                roots.add(cert.clone())?;
                extra.push(cert);
            }
        }
        // rustls 0.23.48 deprecates ring's provider (no post-quantum key exchange); SlopKit stays on ring by choice.
        #[allow(deprecated)]
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let builder = rustls::ClientConfig::builder_with_provider(provider.clone())
            .with_safe_default_protocol_versions()?;
        let mut config = match Verifier::new_with_extra_roots(extra, provider) {
            Ok(verifier) => builder
                .dangerous()
                .with_custom_certificate_verifier(Arc::new(verifier))
                .with_no_client_auth(),
            // Only on Linux and the BSDs, when the system has no CA bundle and no
            // --upstream-ca was given. Decoy still serves its Rules; passthrough to HTTPS
            // hosts fails until there is one.
            Err(e) => {
                tracing::warn!(
                    "no platform root certificates found ({e}); passthrough to public HTTPS hosts will fail unless --upstream-ca is given"
                );
                builder.with_root_certificates(roots).with_no_client_auth()
            }
        };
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

#[cfg(test)]
mod tests {
    use super::*;

    fn new(extra_roots: &[std::path::PathBuf]) -> Result<Upstream> {
        Upstream::new(
            "127.0.0.1:53".parse().unwrap(),
            Duration::from_secs(1),
            extra_roots,
        )
    }

    #[test]
    fn a_valid_upstream_ca_is_accepted() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("ca.pem");
        let key = rcgen::KeyPair::generate().unwrap();
        let mut params = rcgen::CertificateParams::new(Vec::<String>::new()).unwrap();
        params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
        std::fs::write(&path, params.self_signed(&key).unwrap().pem()).unwrap();
        new(&[path]).unwrap();
    }

    #[test]
    fn a_broken_upstream_ca_fails_startup() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("ca.pem");
        std::fs::write(
            &path,
            "-----BEGIN CERTIFICATE-----\nAAAA\n-----END CERTIFICATE-----\n",
        )
        .unwrap();
        assert!(new(&[path]).is_err());
        assert!(new(&[dir.path().join("missing.pem")]).is_err());
    }
}
