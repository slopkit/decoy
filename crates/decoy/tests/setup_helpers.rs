//! C5: `decoy run` and the setup commands, against a running Decoy and real clients.

mod common;

use std::process::Command;

use common::*;
use serde_json::json;

const DECOY: &str = env!("CARGO_BIN_EXE_decoy");

fn have(program: &str) -> bool {
    Command::new(program).arg("--version").output().is_ok()
}

struct Setup {
    fx: Fixture,
    state: std::path::PathBuf,
}

impl Setup {
    async fn start() -> Setup {
        let fx = Fixture::start().await;
        fx.intercept(json!("fail")).await;
        fx.add_rule(json!({
            "host": "api.stripe.test", "path": { "prefix": "/v1/" },
            "respond": { "status": 402, "json": { "error": { "type": "card_error" } } }
        }))
        .await;
        // A state dir of its own: `decoy run` must read the CA from the running Decoy.
        let state = fx.dir.path().join("client-state");
        Setup { fx, state }
    }

    fn decoy(&self) -> Command {
        let mut cmd = Command::new(DECOY);
        cmd.arg("--state-dir")
            .arg(&self.state)
            .env("DO_NOT_TRACK", "1")
            .env_remove("SSL_CERT_FILE")
            .env_remove("HTTPS_PROXY")
            .env_remove("NODE_EXTRA_CA_CERTS");
        cmd
    }

    fn run(&self, command: &[&str]) -> Command {
        let mut cmd = self.decoy();
        cmd.args([
            "run",
            "--proxy",
            &format!("http://{}", self.fx.decoy.proxy.unwrap()),
            "--control",
            &format!("http://{}", self.fx.decoy.control),
            "--",
        ])
        .args(command);
        cmd
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn run_sets_the_environment_and_a_bundle_with_roots_and_the_decoy_ca() {
    let s = Setup::start().await;
    let out = s
        .run(&[
            "sh",
            "-c",
            "echo $HTTPS_PROXY; echo $NODE_USE_ENV_PROXY; echo $SSL_CERT_FILE; echo $NODE_EXTRA_CA_CERTS; echo $NO_PROXY; echo $CURL_CA_BUNDLE",
        ])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let lines: Vec<String> = String::from_utf8(out.stdout)
        .unwrap()
        .lines()
        .map(String::from)
        .collect();
    assert_eq!(lines[0], format!("http://{}", s.fx.decoy.proxy.unwrap()));
    assert_eq!(lines[1], "1");
    assert_eq!(lines[5], lines[2], "CURL_CA_BUNDLE is the bundle");
    assert!(lines[4].contains("127.0.0.1"));
    let bundle = std::fs::read_to_string(&lines[2]).unwrap();
    assert!(
        bundle.contains(s.fx.ca_pem().trim()),
        "the Decoy CA is in the bundle"
    );
    assert!(
        bundle.matches("BEGIN CERTIFICATE").count() > 2,
        "the bundle holds the public roots too, not the Decoy CA alone"
    );
    // The CA alone goes to the variable that adds to the client's roots.
    assert_eq!(
        std::fs::read_to_string(&lines[3]).unwrap().trim(),
        s.fx.ca_pem().trim()
    );
    // The key pair of the client's own state dir is not touched.
    assert!(!s.state.join("ca-key.pem").exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn curl_through_decoy_run_gets_the_stub() {
    assert!(have("curl"), "curl is required");
    let s = Setup::start().await;
    let out = s
        .run(&["curl", "-sS", "-i", "https://api.stripe.test/v1/charges"])
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "{text}\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(text.contains("402"), "{text}");
    assert!(text.contains("card_error"), "{text}");
    let calls = s.fx.calls("").await;
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0]["outcome"], "rule");
}

#[tokio::test(flavor = "multi_thread")]
async fn node_fetch_through_decoy_run_gets_the_stub() {
    assert!(have("node"), "node is required");
    let s = Setup::start().await;
    let script = r#"
        const r = await fetch("https://api.stripe.test/v1/payment_intents", { method: "POST", body: "x" });
        console.log(r.status, JSON.stringify(await r.json()));
    "#;
    let out = s
        .run(&["node", "--input-type=module", "-e", script])
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "{text}\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        text.contains("402") && text.contains("card_error"),
        "{text}"
    );
    assert_eq!(s.fx.calls("").await.len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn bun_fetch_through_decoy_run_gets_the_stub() {
    assert!(have("bun"), "bun is required");
    let s = Setup::start().await;
    let script = r#"const r = await fetch("https://api.stripe.test/v1/x"); console.log(r.status, await r.text());"#;
    let out = s.run(&["bun", "-e", script]).output().unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "{text}\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        text.contains("402") && text.contains("card_error"),
        "{text}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_command_exit_code_and_arguments_pass_through() {
    let s = Setup::start().await;
    let status = s.run(&["sh", "-c", "exit 7"]).status().unwrap();
    assert_eq!(status.code(), Some(7));
}

#[tokio::test(flavor = "multi_thread")]
async fn browser_docker_and_kubernetes_output() {
    let s = Setup::start().await;
    let control = format!("http://{}", s.fx.decoy.control);

    let out = s
        .decoy()
        .args([
            "setup",
            "browser",
            "--control",
            &control,
            "--proxy",
            "http://127.0.0.1:7412",
        ])
        .output()
        .unwrap();
    let flags = String::from_utf8(out.stdout).unwrap();
    assert!(
        flags.contains("--proxy-server=http://127.0.0.1:7412"),
        "{flags}"
    );
    assert!(
        flags.contains("--ignore-certificate-errors-spki-list="),
        "{flags}"
    );

    let out = s
        .decoy()
        .args([
            "setup",
            "browser",
            "--control",
            &control,
            "--format",
            "agent-browser",
        ])
        .output()
        .unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(
        text.starts_with("--proxy http://127.0.0.1:7412 --ca-cert "),
        "{text}"
    );

    let dir = s.fx.dir.path().join("docker");
    let out = s
        .decoy()
        .args([
            "setup",
            "docker",
            "--control",
            &control,
            "--service",
            "api",
            "--service",
            "web",
            "--no-proxy",
            "db,cache",
            "--out",
        ])
        .arg(&dir)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let compose = std::fs::read_to_string(dir.join("compose.decoy.yaml")).unwrap();
    assert!(
        compose.contains("  api:") && compose.contains("  web:"),
        "{compose}"
    );
    assert!(compose.contains("HTTPS_PROXY: \"http://host.docker.internal:7412\""));
    assert!(compose.contains("SSL_CERT_FILE: \"/etc/decoy/ca-bundle.pem\""));
    // Absolute: Compose resolves relative paths against the directory of the first `-f` file.
    let source = dir.canonicalize().unwrap().join("ca-bundle.pem");
    assert!(
        compose.contains(&format!(
            "source: \"{}\", target: /etc/decoy/ca-bundle.pem",
            source.display()
        )),
        "{compose}"
    );
    assert!(compose.contains("NO_PROXY: \"api,web,db,cache,localhost,127.0.0.1,::1\""));
    assert!(
        std::fs::read_to_string(dir.join("ca-bundle.pem"))
            .unwrap()
            .contains(s.fx.ca_pem().trim())
    );

    let out = s
        .decoy()
        .args([
            "setup",
            "kubernetes",
            "--control",
            &control,
            "--namespace",
            "shop",
        ])
        .output()
        .unwrap();
    let yaml = String::from_utf8(out.stdout).unwrap();
    assert!(
        yaml.contains("kind: ConfigMap") && yaml.contains("namespace: shop"),
        "{yaml}"
    );
    assert!(yaml.contains("name: decoy-ca") && yaml.contains("name: decoy-env"));
    assert!(yaml.contains("HTTPS_PROXY: \"http://decoy.shop.svc:7412\""));
    assert!(yaml.contains("NODE_USE_ENV_PROXY: \"1\""));
    assert!(yaml.contains("  ca-bundle.pem: |\n    -----BEGIN CERTIFICATE-----"));
}
