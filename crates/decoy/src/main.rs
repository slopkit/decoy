use std::net::{IpAddr, SocketAddr};
use std::path::PathBuf;
use std::time::Duration;

use anyhow::{Context, Result, anyhow};
use clap::{Args, Parser, Subcommand};
use decoy::config::{self, Config};
use decoy::model::UnmatchedPolicy;

/// SlopKit Decoy: a DNS server and HTTP(S) proxy that answers third-party traffic with Rules
/// registered at runtime.
#[derive(Parser)]
#[command(version, about)]
struct Cli {
    /// Holds the Decoy CA.
    #[arg(long, global = true, env = "DECOY_STATE_DIR")]
    state_dir: Option<PathBuf>,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Run Decoy.
    Serve(Box<ServeArgs>),
    /// Work with the Decoy CA.
    #[command(subcommand)]
    Ca(CaCommand),
}

#[derive(Subcommand)]
enum CaCommand {
    /// Print the CA certificate as PEM (creating the CA if it does not exist yet).
    Export {
        /// Write to a file instead of stdout.
        #[arg(short, long)]
        out: Option<PathBuf>,
    },
    /// Print the path of the CA certificate file (creating the CA if needed).
    Path,
}

#[derive(Args)]
struct ServeArgs {
    /// Control API listen address. Keep it on localhost: it can change what Decoy answers.
    #[arg(long, env = "DECOY_CONTROL_LISTEN", default_value = config::DEFAULT_CONTROL)]
    control_listen: SocketAddr,
    /// DNS listen address (UDP and TCP).
    #[arg(long, env = "DECOY_DNS_LISTEN", default_value = config::DEFAULT_DNS)]
    dns_listen: SocketAddr,
    /// Explicit proxy listen address (HTTP proxy and CONNECT; use with HTTPS_PROXY).
    #[arg(long, env = "DECOY_PROXY_LISTEN", default_value = config::DEFAULT_PROXY)]
    proxy_listen: SocketAddr,
    /// Transparent TLS listen address. Clients that resolve an Intercepted Host through Decoy's
    /// DNS connect here; the SNI picks the host. Use 443 where clients expect it.
    #[arg(long, env = "DECOY_TLS_LISTEN", default_value = config::DEFAULT_TLS)]
    tls_listen: SocketAddr,
    /// Optional transparent plain-HTTP listen address (routes by Host).
    #[arg(long, env = "DECOY_HTTP_LISTEN")]
    http_listen: Option<SocketAddr>,
    #[arg(long)]
    no_dns: bool,
    #[arg(long)]
    no_proxy: bool,
    #[arg(long)]
    no_tls: bool,
    /// Address Intercepted Hosts resolve to (A for IPv4, AAAA for IPv6). Repeatable.
    #[arg(
        long = "dns-answer",
        env = "DECOY_DNS_ANSWER",
        value_delimiter = ',',
        default_value = "127.0.0.1"
    )]
    dns_answer: Vec<IpAddr>,
    #[arg(long, default_value_t = 1)]
    dns_ttl: u32,
    /// Resolver for every other name, and for reaching real hosts in passthrough.
    /// Default: the first nameserver in /etc/resolv.conf that is not Decoy itself, else 1.1.1.1.
    #[arg(long, env = "DECOY_UPSTREAM_DNS")]
    upstream_dns: Option<SocketAddr>,
    /// Extra root certificate (PEM file) to trust when talking to real services. Repeatable.
    #[arg(long = "upstream-ca")]
    upstream_ca: Vec<PathBuf>,
    /// Real port behind a transparent TLS connection (passthrough target).
    #[arg(long, default_value_t = 443)]
    transparent_https_port: u16,
    /// Real port behind a transparent HTTP connection (passthrough target).
    #[arg(long, default_value_t = 80)]
    transparent_http_port: u16,
    /// Seconds before connecting to or hearing from a real service times out.
    #[arg(long, default_value_t = 30)]
    upstream_timeout: u64,
    /// Number of calls the Call Journal keeps.
    #[arg(long, default_value_t = 10_000)]
    journal_capacity: usize,
    /// Largest request body accepted, in bytes.
    #[arg(long, default_value_t = 16 * 1024 * 1024)]
    max_body: usize,
    /// Bytes of each body kept in the Call Journal.
    #[arg(long, default_value_t = 1024 * 1024)]
    journal_body: usize,
    /// Command that starts the Rule Host's JavaScript runtime, e.g. `node`, `bun` or
    /// `deno run -A`. Handlers run there, with npm imports.
    #[arg(long, env = "DECOY_RULE_HOST", default_value = "node")]
    rule_host: String,
    /// Where Handlers run unless the Rule says otherwise: `host` or `embedded`.
    #[arg(long, env = "DECOY_HANDLER_MODE", default_value = "host")]
    handler_mode: decoy::handlers::Mode,
    /// Register an Intercepted Host at startup: `host` or `host=fail|passthrough|default`.
    /// Repeatable.
    #[arg(long = "intercept", value_name = "HOST[=POLICY]")]
    intercept: Vec<String>,
}

fn parse_intercept(spec: &str) -> Result<(String, UnmatchedPolicy)> {
    let (host, policy) = match spec.split_once('=') {
        Some((host, policy)) => (
            host,
            UnmatchedPolicy::parse_shorthand(policy).ok_or_else(|| {
                anyhow!("--intercept {spec}: policy must be fail, passthrough or default")
            })?,
        ),
        None => (spec, UnmatchedPolicy::default()),
    };
    Ok((host.to_owned(), policy))
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "decoy=info".into()),
        )
        .with_writer(std::io::stderr)
        .init();
    let cli = Cli::parse();
    let state_dir = cli.state_dir.unwrap_or_else(config::default_state_dir);
    match cli.command {
        Command::Ca(command) => {
            let ca = decoy::ca::DecoyCa::load_or_create(&state_dir)?;
            match command {
                CaCommand::Export { out: Some(path) } => std::fs::write(&path, ca.cert_pem())
                    .with_context(|| format!("writing {}", path.display()))?,
                CaCommand::Export { out: None } => print!("{}", ca.cert_pem()),
                CaCommand::Path => println!("{}", state_dir.join("ca.pem").display()),
            }
            Ok(())
        }
        Command::Serve(args) => serve(state_dir, *args).await,
    }
}

async fn serve(state_dir: PathBuf, args: ServeArgs) -> Result<()> {
    let intercept = args
        .intercept
        .iter()
        .map(|s| parse_intercept(s))
        .collect::<Result<Vec<_>>>()?;
    let config = Config {
        state_dir: state_dir.clone(),
        control_listen: args.control_listen,
        dns_listen: (!args.no_dns).then_some(args.dns_listen),
        proxy_listen: (!args.no_proxy).then_some(args.proxy_listen),
        tls_listen: (!args.no_tls).then_some(args.tls_listen),
        http_listen: args.http_listen,
        dns_answer: args.dns_answer,
        dns_ttl: args.dns_ttl,
        upstream_dns: args
            .upstream_dns
            .unwrap_or_else(|| config::system_resolver(Some(args.dns_listen))),
        upstream_ca: args.upstream_ca,
        transparent_https_port: args.transparent_https_port,
        transparent_http_port: args.transparent_http_port,
        upstream_timeout: Duration::from_secs(args.upstream_timeout),
        journal_capacity: args.journal_capacity,
        max_body: args.max_body,
        journal_body: args.journal_body,
        rule_host: args.rule_host.split_whitespace().map(str::to_owned).collect(),
        handler_mode: args.handler_mode,
        intercept,
    };
    if config.rule_host.is_empty() {
        return Err(anyhow!("--rule-host must not be empty"));
    }
    let decoy = decoy::Decoy::start(config.clone()).await?;
    eprintln!("decoy: control API   http://{}", decoy.control);
    if let (Some(udp), Some(_)) = (decoy.dns_udp, decoy.dns_tcp) {
        eprintln!(
            "decoy: DNS           {udp} (udp+tcp), upstream {}",
            config.upstream_dns
        );
    }
    if let Some(proxy) = decoy.proxy {
        eprintln!("decoy: proxy         http://{proxy}  (HTTPS_PROXY / HTTP_PROXY)");
    }
    if let Some(tls) = decoy.tls {
        eprintln!("decoy: transparent   tls://{tls}");
    }
    if let Some(http) = decoy.http {
        eprintln!("decoy: transparent   http://{http}");
    }
    eprintln!(
        "decoy: CA            {}",
        state_dir.join("ca.pem").display()
    );
    tokio::signal::ctrl_c().await?;
    decoy.shutdown();
    Ok(())
}
