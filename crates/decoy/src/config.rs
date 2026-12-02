//! Runtime configuration of a Decoy instance.

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::PathBuf;
use std::time::Duration;

use crate::model::UnmatchedPolicy;

pub const DEFAULT_CONTROL: &str = "127.0.0.1:7411";
pub const DEFAULT_PROXY: &str = "127.0.0.1:7412";
pub const DEFAULT_TLS: &str = "127.0.0.1:7413";
pub const DEFAULT_DNS: &str = "127.0.0.1:5300";

#[derive(Debug, Clone)]
pub struct Config {
    /// Holds the Decoy CA (`ca.pem`, `ca-key.pem`).
    pub state_dir: PathBuf,
    pub control_listen: SocketAddr,
    /// `None` disables the DNS server.
    pub dns_listen: Option<SocketAddr>,
    /// Explicit proxy (HTTP and CONNECT). `None` disables it.
    pub proxy_listen: Option<SocketAddr>,
    /// Transparent TLS: clients that resolved an Intercepted Host through Decoy's DNS connect
    /// here. `None` disables it.
    pub tls_listen: Option<SocketAddr>,
    /// Optional transparent plain HTTP (routes by `Host`).
    pub http_listen: Option<SocketAddr>,
    /// What Intercepted Hosts resolve to: A for IPv4 addresses, AAAA for IPv6 ones.
    pub dns_answer: Vec<IpAddr>,
    pub dns_ttl: u32,
    /// Where DNS queries for other names go, and what passthrough resolves real hosts with.
    pub upstream_dns: SocketAddr,
    /// Extra root certificates (PEM) trusted when Decoy talks to the real services.
    pub upstream_ca: Vec<PathBuf>,
    /// The real service's port behind a transparent TLS or HTTP connection.
    pub transparent_https_port: u16,
    pub transparent_http_port: u16,
    pub upstream_timeout: Duration,
    pub journal_capacity: usize,
    /// Larger request bodies are refused with 413.
    pub max_body: usize,
    /// The Call Journal keeps at most this much of each body.
    pub journal_body: usize,
    /// The Rule Host runtime command (`["node"]`, `["bun"]`, `["deno", "run", "-A"]`).
    pub rule_host: Vec<String>,
    /// Where Handlers run unless the Rule's `handler.mode` says otherwise.
    pub handler_mode: crate::handlers::Mode,
    /// Intercepted Hosts registered at startup.
    pub intercept: Vec<(String, UnmatchedPolicy)>,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            state_dir: default_state_dir(),
            control_listen: DEFAULT_CONTROL.parse().unwrap(),
            dns_listen: Some(DEFAULT_DNS.parse().unwrap()),
            proxy_listen: Some(DEFAULT_PROXY.parse().unwrap()),
            tls_listen: Some(DEFAULT_TLS.parse().unwrap()),
            http_listen: None,
            dns_answer: vec![IpAddr::V4(Ipv4Addr::LOCALHOST)],
            dns_ttl: 1,
            upstream_dns: system_resolver(None),
            upstream_ca: Vec::new(),
            transparent_https_port: 443,
            transparent_http_port: 80,
            upstream_timeout: Duration::from_secs(30),
            journal_capacity: 10_000,
            max_body: 16 * 1024 * 1024,
            journal_body: 1024 * 1024,
            rule_host: vec!["node".into()],
            handler_mode: crate::handlers::Mode::Host,
            intercept: Vec::new(),
        }
    }
}

/// `$DECOY_STATE_DIR`, else `$XDG_STATE_HOME/decoy`, else `~/.local/state/decoy`.
pub fn default_state_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("DECOY_STATE_DIR") {
        return dir.into();
    }
    if let Some(dir) = std::env::var_os("XDG_STATE_HOME") {
        return PathBuf::from(dir).join("decoy");
    }
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    home.join(".local/state/decoy")
}

/// The first nameserver in `/etc/resolv.conf` that is not `exclude`, else 1.1.1.1.
pub fn system_resolver(exclude: Option<SocketAddr>) -> SocketAddr {
    let parsed = std::fs::read_to_string("/etc/resolv.conf")
        .ok()
        .and_then(|text| {
            text.lines()
                .filter_map(|line| line.trim().strip_prefix("nameserver"))
                .filter_map(|rest| rest.trim().parse::<IpAddr>().ok())
                .map(|ip| SocketAddr::new(ip, 53))
                .find(|addr| Some(*addr) != exclude)
        });
    parsed.unwrap_or_else(|| SocketAddr::new(IpAddr::V4(Ipv4Addr::new(1, 1, 1, 1)), 53))
}
