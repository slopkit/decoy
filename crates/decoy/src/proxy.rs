//! The HTTP(S) listeners.
//!
//! * The **proxy listener** speaks the explicit proxy protocol: `CONNECT host:port` and
//!   absolute-form `GET http://host/path`. CONNECT to an Intercepted Host is terminated with a
//!   leaf certificate from the Decoy CA; CONNECT to anything else is tunnelled untouched.
//! * The **TLS listener** is the transparent mode: clients that resolved an Intercepted Host
//!   through Decoy's DNS connect here directly, and the SNI picks the host.
//! * The optional **HTTP listener** is the same code as the proxy listener, so it also serves
//!   plain-HTTP requests that arrive in origin-form with a `Host` header.

use std::convert::Infallible;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use http::{Method, Response, StatusCode, header};
use http_body_util::{BodyExt, Full, Limited};
use hyper::body::Incoming;
use hyper::service::service_fn;
use hyper_util::rt::{TokioExecutor, TokioIo};
use hyper_util::server::conn::auto;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::TcpListener;
use tokio_rustls::TlsAcceptor;
use tokio_util::sync::CancellationToken;

use crate::engine::{self, Engine, Mode, Origin};
use crate::upstream::{ForwardRequest, Target};

const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);

pub struct ProxyCtx {
    pub engine: Arc<Engine>,
    pub acceptor: TlsAcceptor,
    /// The real port behind a transparent TLS connection (clients connected to us, so the
    /// original port is unknown).
    pub transparent_https_port: u16,
    pub transparent_http_port: u16,
}

/// Accepts connections on `listener` until cancelled and hands each to `serve`.
fn accept_loop<F, Fut>(
    listener: TcpListener,
    cancel: CancellationToken,
    ctx: Arc<ProxyCtx>,
    serve: F,
) where
    F: Fn(Arc<ProxyCtx>, tokio::net::TcpStream) -> Fut + Send + Sync + 'static,
    Fut: std::future::Future<Output = ()> + Send + 'static,
{
    tokio::spawn(async move {
        loop {
            tokio::select! {
                _ = cancel.cancelled() => break,
                accepted = listener.accept() => match accepted {
                    Ok((stream, _)) => { let _ = stream.set_nodelay(true); tokio::spawn(serve(ctx.clone(), stream)); }
                    Err(error) => tracing::debug!(%error, "accept failed"),
                }
            }
        }
    });
}

/// Explicit proxy listener (and the optional plain-HTTP listener).
pub async fn start_proxy(
    listen: SocketAddr,
    ctx: Arc<ProxyCtx>,
    cancel: CancellationToken,
) -> anyhow::Result<SocketAddr> {
    let listener = TcpListener::bind(listen).await?;
    let addr = listener.local_addr()?;
    accept_loop(listener, cancel, ctx, |ctx, stream| async move {
        let service = service_fn(move |req| {
            let ctx = ctx.clone();
            async move { Ok::<_, Infallible>(plain_request(ctx, req).await) }
        });
        let result = auto::Builder::new(TokioExecutor::new())
            .serve_connection_with_upgrades(TokioIo::new(stream), service)
            .await;
        if let Err(error) = result {
            tracing::debug!(%error, "proxy connection ended");
        }
    });
    Ok(addr)
}

/// Transparent TLS listener.
pub async fn start_tls(
    listen: SocketAddr,
    ctx: Arc<ProxyCtx>,
    cancel: CancellationToken,
) -> anyhow::Result<SocketAddr> {
    let listener = TcpListener::bind(listen).await?;
    let addr = listener.local_addr()?;
    accept_loop(listener, cancel, ctx, |ctx, stream| {
        serve_tls(ctx, stream, None)
    });
    Ok(addr)
}

/// Terminates TLS on `io` and serves HTTP over it. `fixed` is the Origin when the host is already
/// known (CONNECT); otherwise it comes from the SNI.
async fn serve_tls<IO>(ctx: Arc<ProxyCtx>, io: IO, fixed: Option<Origin>)
where
    IO: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let accepted = tokio::time::timeout(HANDSHAKE_TIMEOUT, ctx.acceptor.accept(io)).await;
    let tls = match accepted {
        Ok(Ok(tls)) => tls,
        Ok(Err(error)) => return tracing::debug!(%error, "TLS handshake failed"),
        Err(_) => return tracing::debug!("TLS handshake timed out"),
    };
    let origin = match fixed {
        Some(origin) => origin,
        None => {
            let Some(host) = tls.get_ref().1.server_name() else {
                return;
            };
            Origin {
                mode: Mode::Transparent,
                https: true,
                host: host.to_ascii_lowercase(),
                port: ctx.transparent_https_port,
            }
        }
    };
    let engine = ctx.engine.clone();
    let service = service_fn(move |req| {
        let (engine, origin) = (engine.clone(), origin.clone());
        async move { Ok::<_, Infallible>(engine::handle(engine, origin, req).await) }
    });
    let result = auto::Builder::new(TokioExecutor::new())
        .serve_connection_with_upgrades(TokioIo::new(tls), service)
        .await;
    if let Err(error) = result {
        tracing::debug!(%error, "TLS connection ended");
    }
}

fn plain(status: StatusCode, message: &str) -> Response<Full<Bytes>> {
    let response = engine::error_response(status, message);
    let mut out = Response::builder().status(response.status);
    for (name, value) in response.headers {
        out = out.header(name, value);
    }
    out.body(Full::new(response.body)).expect("valid response")
}

async fn plain_request(ctx: Arc<ProxyCtx>, req: http::Request<Incoming>) -> Response<Full<Bytes>> {
    if req.method() == Method::CONNECT {
        return connect(ctx, req).await;
    }
    // Absolute-form means explicit proxy use; origin-form with a Host header is a client that
    // reached us through DNS.
    let (host, port, absolute) = match req.uri().host() {
        Some(host) => (host.to_owned(), req.uri().port_u16().unwrap_or(80), true),
        None => {
            let authority = req
                .headers()
                .get(header::HOST)
                .and_then(|v| v.to_str().ok())
                .and_then(|v| v.parse::<http::uri::Authority>().ok());
            match authority {
                Some(a) => (
                    a.host().to_owned(),
                    a.port_u16().unwrap_or(ctx.transparent_http_port),
                    false,
                ),
                None => return plain(StatusCode::BAD_REQUEST, "request has no host"),
            }
        }
    };
    let host = host
        .trim_matches(['[', ']'])
        .trim_end_matches('.')
        .to_ascii_lowercase();
    if ctx.engine.state.is_intercepted(&host) {
        let origin = Origin {
            mode: if absolute {
                Mode::Proxy
            } else {
                Mode::Transparent
            },
            https: false,
            host,
            port: if absolute {
                port
            } else {
                ctx.transparent_http_port
            },
        };
        return engine::handle(ctx.engine.clone(), origin, req).await;
    }
    if !absolute {
        return plain(
            StatusCode::MISDIRECTED_REQUEST,
            &format!("{host} is not an Intercepted Host and this is not a proxy request"),
        );
    }
    // Plain-HTTP proxying of a host that is not intercepted.
    let (parts, body) = req.into_parts();
    let body = match Limited::new(body, ctx.engine.max_body).collect().await {
        Ok(collected) => collected.to_bytes(),
        Err(error) => return plain(StatusCode::PAYLOAD_TOO_LARGE, &error.to_string()),
    };
    let path_and_query = parts.uri.path_and_query().map_or("/", |p| p.as_str());
    let target = Target {
        https: false,
        host: &host,
        port,
        bypass_decoy: false,
    };
    let request = ForwardRequest {
        method: &parts.method,
        path_and_query,
        headers: &parts.headers,
        body,
    };
    match ctx.engine.upstream.forward(&target, request).await {
        Ok(real) => {
            let mut out = Response::builder().status(real.status);
            if let Some(headers) = out.headers_mut() {
                *headers = real.headers;
            }
            out.body(Full::new(real.body)).expect("valid response")
        }
        Err(error) => plain(
            StatusCode::BAD_GATEWAY,
            &format!("forwarding to {host}:{port} failed: {error:#}"),
        ),
    }
}

async fn connect(ctx: Arc<ProxyCtx>, req: http::Request<Incoming>) -> Response<Full<Bytes>> {
    let Some(authority) = req.uri().authority().cloned() else {
        return plain(StatusCode::BAD_REQUEST, "CONNECT needs host:port");
    };
    let host = authority
        .host()
        .trim_matches(['[', ']'])
        .trim_end_matches('.')
        .to_ascii_lowercase();
    let port = authority.port_u16().unwrap_or(443);

    if ctx.engine.state.is_intercepted(&host) {
        let origin = Origin {
            mode: Mode::Proxy,
            https: true,
            host,
            port,
        };
        tokio::spawn(async move {
            match hyper::upgrade::on(req).await {
                Ok(upgraded) => serve_tls(ctx, TokioIo::new(upgraded), Some(origin)).await,
                Err(error) => tracing::debug!(%error, "CONNECT upgrade failed"),
            }
        });
        return Response::new(Full::new(Bytes::new()));
    }

    // Not intercepted: a plain tunnel to the real destination.
    match ctx.engine.upstream.connect(&host, port, false).await {
        Ok(mut target) => {
            tokio::spawn(async move {
                match hyper::upgrade::on(req).await {
                    Ok(upgraded) => {
                        let mut client = TokioIo::new(upgraded);
                        let _ = tokio::io::copy_bidirectional(&mut client, &mut target).await;
                    }
                    Err(error) => tracing::debug!(%error, "CONNECT upgrade failed"),
                }
            });
            Response::new(Full::new(Bytes::new()))
        }
        Err(error) => plain(
            StatusCode::BAD_GATEWAY,
            &format!("cannot reach {host}:{port}: {error:#}"),
        ),
    }
}
