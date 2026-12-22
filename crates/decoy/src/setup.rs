//! Setup Helpers (C5): point a client at Decoy and make it trust the Decoy CA.
//!
//! The central rule (see the ADR): `SSL_CERT_FILE` must name a bundle of the public roots plus
//! the Decoy CA, never the Decoy CA alone, because many clients (OpenSSL, Go, rustls with the
//! platform verifier) use that file *instead of* the system roots, and the product would lose
//! every other HTTPS host. Node adds `NODE_EXTRA_CA_CERTS` to its roots, so it gets the CA alone,
//! and needs `NODE_USE_ENV_PROXY=1` before `fetch` honors `HTTPS_PROXY`.

use std::fmt::Write as _;
use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as B64;

pub const DEFAULT_PROXY_URL: &str = "http://127.0.0.1:7412";
pub const DEFAULT_CONTROL_URL: &str = "http://127.0.0.1:7411";
pub const BUNDLE_FILE: &str = "ca-bundle.pem";

/// Where the helpers look for public roots, after `SSL_CERT_FILE` and `NIX_SSL_CERT_FILE`.
const COMMON_ROOT_FILES: &[&str] = &[
    "/etc/ssl/certs/ca-certificates.crt",
    "/etc/pki/tls/certs/ca-bundle.crt",
    "/etc/ssl/ca-bundle.pem",
    "/etc/pki/ca-trust/extracted/pem/tls-ca-bundle.pem",
    "/etc/ssl/cert.pem",
    "/etc/ssl/certs/ca-bundle.crt",
    "/usr/local/share/certs/ca-root-nss.crt",
    "/etc/pki/tls/cacert.pem",
];

/// The Decoy CA certificate: from the running Decoy's control API when it answers (so the CA
/// is the one actually in use), else from the state directory (creating it if needed).
pub fn load_ca_pem(control: Option<&str>, state_dir: &Path) -> Result<String> {
    if let Some(control) = control
        && let Some(pem) = fetch_ca(control)
    {
        return Ok(pem);
    }
    Ok(crate::ca::DecoyCa::load_or_create(state_dir)?
        .cert_pem()
        .to_owned())
}

fn fetch_ca(control: &str) -> Option<String> {
    let rest = control.strip_prefix("http://")?.trim_end_matches('/');
    let addr = rest.to_socket_addrs().ok()?.next()?;
    let mut stream = TcpStream::connect_timeout(&addr, Duration::from_millis(500)).ok()?;
    stream.set_read_timeout(Some(Duration::from_secs(2))).ok()?;
    write!(
        stream,
        "GET /ca.pem HTTP/1.1\r\nHost: {rest}\r\nConnection: close\r\n\r\n"
    )
    .ok()?;
    let mut raw = Vec::new();
    stream.read_to_end(&mut raw).ok()?;
    let text = String::from_utf8(raw).ok()?;
    let (head, body) = text.split_once("\r\n\r\n")?;
    (head.starts_with("HTTP/1.1 200") && body.contains("BEGIN CERTIFICATE"))
        .then(|| body.to_owned())
}

/// Public roots as PEM, and where they came from. Looks at `SSL_CERT_FILE` (unless it is
/// `skip`, our own bundle), `NIX_SSL_CERT_FILE`, the usual distro paths, and finally the
/// platform store.
pub fn find_public_roots(skip: &Path) -> Result<(String, String)> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    for var in ["SSL_CERT_FILE", "NIX_SSL_CERT_FILE"] {
        if let Some(path) = std::env::var_os(var) {
            candidates.push(path.into());
        }
    }
    candidates.extend(COMMON_ROOT_FILES.iter().map(PathBuf::from));
    for path in candidates {
        if path == skip || !path.is_file() {
            continue;
        }
        if let Ok(pem) = std::fs::read_to_string(&path)
            && pem.matches("BEGIN CERTIFICATE").count() > 1
        {
            return Ok((pem, path.display().to_string()));
        }
    }
    let native = rustls_native_certs::load_native_certs();
    if native.certs.is_empty() {
        bail!(
            "could not find public root certificates (looked at SSL_CERT_FILE, NIX_SSL_CERT_FILE, {} and the platform store): \
             set SSL_CERT_FILE to a CA bundle",
            COMMON_ROOT_FILES.join(", ")
        );
    }
    let mut pem = String::new();
    for cert in native.certs {
        pem.push_str(&der_to_pem(cert.as_ref()));
    }
    Ok((pem, "the platform trust store".into()))
}

pub fn der_to_pem(der: &[u8]) -> String {
    let mut out = String::from("-----BEGIN CERTIFICATE-----\n");
    let b64 = B64.encode(der);
    for chunk in b64.as_bytes().chunks(64) {
        out.push_str(std::str::from_utf8(chunk).unwrap());
        out.push('\n');
    }
    out.push_str("-----END CERTIFICATE-----\n");
    out
}

/// Public roots plus the Decoy CA, as one PEM text.
pub fn bundle_pem(ca_pem: &str, roots: &str) -> String {
    // Keep only the certificates: bundles often carry comment headers.
    let mut out = String::new();
    let mut inside = false;
    for line in roots.lines() {
        if line.starts_with("-----BEGIN CERTIFICATE-----") {
            inside = true;
        }
        if inside {
            out.push_str(line.trim_end());
            out.push('\n');
        }
        if line.starts_with("-----END CERTIFICATE-----") {
            inside = false;
        }
    }
    if !out.contains(ca_pem.trim()) {
        out.push_str(ca_pem.trim());
        out.push('\n');
    }
    out
}

/// Writes (atomically) `<state_dir>/ca-bundle.pem` and returns its path with the source of the
/// public roots.
pub fn write_bundle(state_dir: &Path, ca_pem: &str) -> Result<(PathBuf, String)> {
    std::fs::create_dir_all(state_dir)?;
    let path = state_dir.join(BUNDLE_FILE);
    let (roots, source) = find_public_roots(&path)?;
    let text = bundle_pem(ca_pem, &roots);
    let tmp = state_dir.join(format!(".{BUNDLE_FILE}.{}", std::process::id()));
    std::fs::write(&tmp, text)?;
    std::fs::rename(&tmp, &path)?;
    Ok((path, source))
}

/// Where each path in the environment points: on the host the files are in the state
/// directory, in a container or pod they are mounted.
pub struct EnvPaths<'a> {
    pub ca: &'a str,
    pub bundle: &'a str,
}

/// The proxy and trust environment, in the order it is printed.
pub fn env_vars(
    proxy: &str,
    paths: &EnvPaths,
    extra_no_proxy: Option<&str>,
) -> Vec<(String, String)> {
    let mut no_proxy = String::from("localhost,127.0.0.1,::1");
    if let Some(extra) = extra_no_proxy.filter(|e| !e.is_empty()) {
        no_proxy = format!("{extra},{no_proxy}");
    }
    let (ca, bundle) = (paths.ca, paths.bundle);
    [
        ("HTTPS_PROXY", proxy),
        ("HTTP_PROXY", proxy),
        ("https_proxy", proxy),
        ("http_proxy", proxy),
        ("NO_PROXY", &no_proxy),
        ("no_proxy", &no_proxy),
        // Node 24 ignores HTTPS_PROXY for fetch and https without it.
        ("NODE_USE_ENV_PROXY", "1"),
        // Public roots + Decoy CA: these *replace* the system roots in the client.
        ("SSL_CERT_FILE", bundle),
        ("REQUESTS_CA_BUNDLE", bundle),
        ("CURL_CA_BUNDLE", bundle),
        ("GIT_SSL_CAINFO", bundle),
        ("AWS_CA_BUNDLE", bundle),
        ("PIP_CERT", bundle),
        ("CARGO_HTTP_CAINFO", bundle),
        ("NPM_CONFIG_CAFILE", bundle),
        // These *add* to the client's roots, so the Decoy CA alone is right.
        ("NODE_EXTRA_CA_CERTS", ca),
        ("DENO_CERT", ca),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_owned(), v.to_owned()))
    .collect()
}

/// Checks that something listens at `url` (`http://host:port`), for a friendly warning.
pub fn reachable(url: &str) -> bool {
    url.strip_prefix("http://")
        .map(|rest| rest.trim_end_matches('/'))
        .and_then(|rest| rest.to_socket_addrs().ok()?.next())
        .is_some_and(|addr| TcpStream::connect_timeout(&addr, Duration::from_millis(500)).is_ok())
}

/// A copy of the CA clients are pointed at. It is not `ca.pem`: the CA in use may belong to a
/// Decoy with another state directory, and `ca.pem` must stay paired with its key.
pub fn write_client_ca(state_dir: &Path, ca_pem: &str) -> Result<PathBuf> {
    std::fs::create_dir_all(state_dir)?;
    let path = state_dir.join("client-ca.pem");
    std::fs::write(&path, ca_pem)?;
    Ok(path)
}

/// `decoy run`: replaces this process with `command`, running with the proxy and trust
/// environment. Only returns on failure.
pub fn run(
    command: &[String],
    proxy: &str,
    control: &str,
    state_dir: &Path,
) -> Result<std::convert::Infallible> {
    use std::os::unix::process::CommandExt;
    let (program, args) = command
        .split_first()
        .ok_or_else(|| anyhow!("give a command after `--`"))?;
    let ca_pem = load_ca_pem(Some(control), state_dir)?;
    let ca_path = write_client_ca(state_dir, &ca_pem)?;
    let (bundle, _) = write_bundle(state_dir, &ca_pem)?;
    if !reachable(proxy) {
        eprintln!("decoy: warning: nothing is listening at {proxy}; is `decoy serve` running?");
    }
    let existing = std::env::var("NO_PROXY")
        .or_else(|_| std::env::var("no_proxy"))
        .ok();
    let mut cmd = std::process::Command::new(program);
    cmd.args(args);
    let paths = EnvPaths {
        ca: &ca_path.to_string_lossy(),
        bundle: &bundle.to_string_lossy(),
    };
    for (key, value) in env_vars(proxy, &paths, existing.as_deref()) {
        cmd.env(key, value);
    }
    let error = cmd.exec();
    Err(anyhow!("starting {program}: {error}"))
}

// ---------------------------------------------------------------------------------------------
// Browser
// ---------------------------------------------------------------------------------------------

/// Base64 SHA-256 of the CA's SubjectPublicKeyInfo, the form Chromium's
/// `--ignore-certificate-errors-spki-list` takes.
pub fn chromium_spki(ca_pem: &str) -> Result<String> {
    let der = rustls_pemfile::certs(&mut ca_pem.as_bytes())
        .next()
        .ok_or_else(|| anyhow!("no certificate in the CA PEM"))?
        .context("reading the CA PEM")?;
    let (_, cert) = x509_parser::parse_x509_certificate(der.as_ref())
        .map_err(|e| anyhow!("parsing the CA: {e}"))?;
    let digest = ring::digest::digest(&ring::digest::SHA256, cert.public_key().raw);
    Ok(B64.encode(digest.as_ref()))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub enum BrowserFormat {
    /// Chromium command-line flags.
    Flags,
    /// agent-browser command-line flags.
    AgentBrowser,
    /// agent-browser environment variables.
    AgentBrowserEnv,
}

pub fn browser_config(
    format: BrowserFormat,
    proxy: &str,
    ca_path: &Path,
    ca_pem: &str,
) -> Result<String> {
    let mut out = String::new();
    match format {
        BrowserFormat::Flags => {
            writeln!(out, "--proxy-server={proxy}")?;
            writeln!(out, "--proxy-bypass-list=<-loopback>")?;
            writeln!(
                out,
                "--ignore-certificate-errors-spki-list={}",
                chromium_spki(ca_pem)?
            )?;
        }
        BrowserFormat::AgentBrowser => {
            writeln!(out, "--proxy {proxy} --ca-cert {}", ca_path.display())?;
        }
        BrowserFormat::AgentBrowserEnv => {
            writeln!(out, "AGENT_BROWSER_PROXY={proxy}")?;
            writeln!(out, "AGENT_BROWSER_CA_CERT={}", ca_path.display())?;
        }
    }
    Ok(out)
}

// ---------------------------------------------------------------------------------------------
// Docker and Kubernetes
// ---------------------------------------------------------------------------------------------

fn yaml_quote(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
}

/// A compose override: `docker compose -f compose.yaml -f compose.decoy.yaml up`. `host_dir` holds
/// the CA files and must be absolute: Compose resolves a relative path against the directory of
/// the first `-f` file, not of this one, and mounts an empty directory when nothing is there.
pub fn compose_override(
    proxy: &str,
    services: &[String],
    no_proxy: Option<&str>,
    host_dir: &Path,
    container_dir: &str,
) -> String {
    let host = |file: &str| yaml_quote(&host_dir.join(file).to_string_lossy());
    let (host_ca, host_bundle) = (host("ca.pem"), host("ca-bundle.pem"));
    let ca = format!("{container_dir}/ca.pem");
    let bundle = format!("{container_dir}/ca-bundle.pem");
    let env = env_vars(
        proxy,
        &EnvPaths {
            ca: &ca,
            bundle: &bundle,
        },
        no_proxy,
    );
    let mut out = String::from(
        "# Generated by `decoy setup docker`. Use it as an override:\n\
         #   docker compose -f compose.yaml -f compose.decoy.yaml up\n\
         # Decoy must listen where the containers can reach it: decoy serve --proxy-listen 0.0.0.0:7412\n\
         services:\n",
    );
    for service in services {
        let _ = writeln!(out, "  {service}:\n    environment:");
        for (k, v) in &env {
            let _ = writeln!(out, "      {k}: {}", yaml_quote(v));
        }
        let _ = writeln!(
            out,
            "    volumes:\n      - {{ type: bind, source: {host_ca}, target: {ca}, read_only: true }}\n      - {{ type: bind, source: {host_bundle}, target: {bundle}, read_only: true }}\n    extra_hosts:\n      - \"host.docker.internal:host-gateway\""
        );
    }
    out
}

fn block(pem: &str, indent: usize) -> String {
    let pad = " ".repeat(indent);
    pem.trim_end()
        .lines()
        .map(|l| format!("{pad}{l}\n"))
        .collect()
}

/// ConfigMaps with the CA files and the environment, plus how to use them in a pod.
pub fn kubernetes_manifests(
    proxy: &str,
    namespace: &str,
    name: &str,
    no_proxy: Option<&str>,
    ca_pem: &str,
    bundle: &str,
) -> String {
    let dir = "/etc/decoy";
    let ca = format!("{dir}/ca.pem");
    let bundle_path = format!("{dir}/ca-bundle.pem");
    let env = env_vars(
        proxy,
        &EnvPaths {
            ca: &ca,
            bundle: &bundle_path,
        },
        no_proxy,
    );
    let mut out = String::new();
    let _ = writeln!(
        out,
        "# Generated by `decoy setup kubernetes`. Apply it, then add to each pod spec that must\n\
         # reach Decoy (the proxy at {proxy} must be reachable from the pods):\n\
         #\n\
         #   containers:\n\
         #     - name: app\n\
         #       envFrom:\n\
         #         - configMapRef: {{ name: {name}-env }}\n\
         #       volumeMounts:\n\
         #         - {{ name: decoy-ca, mountPath: {dir}, readOnly: true }}\n\
         #   volumes:\n\
         #     - name: decoy-ca\n\
         #       configMap: {{ name: {name}-ca }}\n\
         ---\n\
         apiVersion: v1\nkind: ConfigMap\nmetadata:\n  name: {name}-ca\n  namespace: {namespace}\ndata:\n  ca.pem: |"
    );
    out.push_str(&block(ca_pem, 4));
    out.push_str("  ca-bundle.pem: |\n");
    out.push_str(&block(bundle, 4));
    let _ = writeln!(
        out,
        "---\napiVersion: v1\nkind: ConfigMap\nmetadata:\n  name: {name}-env\n  namespace: {namespace}\ndata:"
    );
    for (k, v) in &env {
        let _ = writeln!(out, "  {k}: {}", yaml_quote(v));
    }
    out
}
