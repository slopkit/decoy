//! SlopKit Decoy: one binary that is a DNS server and an HTTP(S) proxy, answering third-party
//! traffic with Rules registered at runtime. Vocabulary lives in `CONTEXT.md`.

pub mod ca;
pub mod config;
pub mod control;
pub mod dns;
pub mod engine;
pub mod embedded;
pub mod handler;
pub mod handlers;
pub mod journal;
pub mod model;
pub mod proxy;
pub mod rule_host;
pub mod setup;
pub mod state;
pub mod upstream;

use std::net::SocketAddr;
use std::sync::Arc;

use anyhow::{Context, Result};
use tokio_rustls::TlsAcceptor;
use tokio_util::sync::CancellationToken;

pub use config::Config;
pub use handler::HandlerRuntime;

/// A running Decoy: listeners are bound and serving.
pub struct Decoy {
    pub control: SocketAddr,
    pub dns_udp: Option<SocketAddr>,
    pub dns_tcp: Option<SocketAddr>,
    pub proxy: Option<SocketAddr>,
    pub tls: Option<SocketAddr>,
    pub http: Option<SocketAddr>,
    pub state: state::SharedState,
    pub ca: Arc<ca::DecoyCa>,
    cancel: CancellationToken,
}

impl Decoy {
    pub async fn start(config: Config) -> Result<Decoy> {
        let handlers = handlers::Handlers {
            host: rule_host::RuleHost::new(config.rule_host.clone(), &config.state_dir),
            embedded: embedded::Embedded::default(),
            default_mode: config.handler_mode,
        };
        Self::start_with_handlers(config, Some(Arc::new(handlers))).await
    }

    /// Starts Decoy with a Handler runtime (the C3/C4 seam, see [`handler`]).
    pub async fn start_with_handlers(
        config: Config,
        handlers: Option<Arc<dyn HandlerRuntime>>,
    ) -> Result<Decoy> {
        let ca = Arc::new(ca::DecoyCa::load_or_create(&config.state_dir)?);
        let state = state::State::new(config.journal_capacity);
        for (name, policy) in &config.intercept {
            state
                .put_host(name, policy.clone())
                .map_err(|e| anyhow::anyhow!("--intercept {name}: {e}"))?;
        }
        let cancel = CancellationToken::new();

        // rustls 0.23.48 deprecates ring's provider (no post-quantum key exchange); SlopKit stays on ring by choice.
        #[allow(deprecated)]
        let mut tls_config = rustls::ServerConfig::builder_with_provider(Arc::new(
            rustls::crypto::ring::default_provider(),
        ))
        .with_safe_default_protocol_versions()?
        .with_no_client_auth()
        .with_cert_resolver(Arc::new(ca::SniResolver {
            ca: ca.clone(),
            state: state.clone(),
        }));
        tls_config.alpn_protocols = vec![b"h2".to_vec(), b"http/1.1".to_vec()];

        let engine = Arc::new(engine::Engine {
            state: state.clone(),
            upstream: upstream::Upstream::new(
                config.upstream_dns,
                config.upstream_timeout,
                &config.upstream_ca,
            )?,
            handlers: handlers.clone(),
            max_body: config.max_body,
            journal_body: config.journal_body,
        });
        let proxy_ctx = Arc::new(proxy::ProxyCtx {
            engine,
            acceptor: TlsAcceptor::from(Arc::new(tls_config)),
            transparent_https_port: config.transparent_https_port,
            transparent_http_port: config.transparent_http_port,
        });

        let mut listeners = control::Listeners::default();
        if let Some(listen) = config.dns_listen {
            let server = dns::start(
                listen,
                dns::DnsConfig {
                    state: state.clone(),
                    answer: config.dns_answer.clone(),
                    ttl: config.dns_ttl,
                    upstream: config.upstream_dns,
                },
                cancel.clone(),
            )
            .await
            .with_context(|| format!("starting DNS server on {listen}"))?;
            listeners.dns_udp = Some(server.udp);
            listeners.dns_tcp = Some(server.tcp);
        }
        if let Some(listen) = config.proxy_listen {
            listeners.proxy = Some(
                proxy::start_proxy(listen, proxy_ctx.clone(), cancel.clone())
                    .await
                    .with_context(|| format!("starting proxy on {listen}"))?,
            );
        }
        if let Some(listen) = config.tls_listen {
            listeners.tls = Some(
                proxy::start_tls(listen, proxy_ctx.clone(), cancel.clone())
                    .await
                    .with_context(|| format!("starting TLS listener on {listen}"))?,
            );
        }
        if let Some(listen) = config.http_listen {
            listeners.http = Some(
                proxy::start_proxy(listen, proxy_ctx.clone(), cancel.clone())
                    .await
                    .with_context(|| format!("starting HTTP listener on {listen}"))?,
            );
        }
        let control_listener = tokio::net::TcpListener::bind(config.control_listen)
            .await
            .with_context(|| format!("starting control API on {}", config.control_listen))?;
        let control = control_listener.local_addr()?;
        listeners.control = Some(control);
        let ctx = Arc::new(control::ControlCtx {
            state: state.clone(),
            ca: ca.clone(),
            handlers,
            listeners: listeners.clone(),
        });
        tokio::spawn(control::serve(control_listener, ctx, cancel.clone()));

        Ok(Decoy {
            control,
            dns_udp: listeners.dns_udp,
            dns_tcp: listeners.dns_tcp,
            proxy: listeners.proxy,
            tls: listeners.tls,
            http: listeners.http,
            state,
            ca,
            cancel,
        })
    }

    /// Stops accepting connections. Connections already open finish on their own.
    pub fn shutdown(&self) {
        self.cancel.cancel();
    }
}

impl Drop for Decoy {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}
