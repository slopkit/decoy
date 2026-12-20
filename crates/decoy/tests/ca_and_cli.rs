//! The Decoy CA: persistence, export, and what it signs.

mod common;

use common::*;
use serde_json::json;

#[tokio::test]
async fn the_ca_is_persisted_and_exported_identically_everywhere() {
    let fx = Fixture::start().await;
    let pem = fx.ca_pem();
    assert!(pem.starts_with("-----BEGIN CERTIFICATE-----"));

    // The API serves it.
    let served = fx.ctl.get(fx.url("/ca")).send().await.unwrap();
    assert_eq!(served.headers()["content-type"], "application/x-pem-file");
    assert_eq!(served.text().await.unwrap(), pem);

    // It survives a restart: a second Decoy on the same state dir has the same CA.
    let state_dir = fx.dir.path().join("state");
    assert!(state_dir.join("ca.pem").exists() && state_dir.join("ca-key.pem").exists());
    let reloaded = decoy::ca::DecoyCa::load_or_create(&state_dir).unwrap();
    assert_eq!(reloaded.cert_pem(), pem);

    // And the CLI exports the same file; asking for it never needs a running instance.
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_decoy"))
        .env("DO_NOT_TRACK", "1")
        .args(["--state-dir"])
        .arg(&state_dir)
        .args(["ca", "export"])
        .output()
        .unwrap();
    assert!(output.status.success());
    assert_eq!(String::from_utf8(output.stdout).unwrap(), pem);

    let out_file = fx.dir.path().join("exported.pem");
    let status = std::process::Command::new(env!("CARGO_BIN_EXE_decoy"))
        .env("DO_NOT_TRACK", "1")
        .args(["--state-dir"])
        .arg(&state_dir)
        .args(["ca", "export", "--out"])
        .arg(&out_file)
        .status()
        .unwrap();
    assert!(status.success());
    assert_eq!(std::fs::read_to_string(out_file).unwrap(), pem);
}

#[cfg(unix)]
#[tokio::test]
async fn the_ca_private_key_is_not_world_readable() {
    use std::os::unix::fs::PermissionsExt;
    let fx = Fixture::start().await;
    let mode = std::fs::metadata(fx.dir.path().join("state/ca-key.pem"))
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o077, 0, "ca-key.pem mode is {mode:o}");
}

#[tokio::test]
async fn a_restarted_decoy_signs_with_the_persisted_ca() {
    let fx = Fixture::start().await;
    fx.intercept(json!("default")).await;
    let state_dir = fx.dir.path().join("state");
    let pem = fx.ca_pem();
    drop(fx.decoy);

    // New instance, same state dir, same exported CA: a client that trusts the old export
    // still trusts the new instance.
    let loopback: std::net::SocketAddr = "127.0.0.1:0".parse().unwrap();
    let second = decoy::Decoy::start(decoy::Config {
        state_dir,
        control_listen: loopback,
        dns_listen: None,
        proxy_listen: Some(loopback),
        tls_listen: None,
        http_listen: None,
        intercept: vec![("api.stripe.test".into(), Default::default())],
        ..decoy::Config::default()
    })
    .await
    .unwrap();
    let client = reqwest::Client::builder()
        .no_proxy()
        .tls_certs_only([reqwest::Certificate::from_pem(pem.as_bytes()).unwrap()])
        .proxy(reqwest::Proxy::all(format!("http://{}", second.proxy.unwrap())).unwrap())
        .build()
        .unwrap();
    // `fail` is the default policy for --intercept: a 502 from Decoy proves the TLS worked.
    let response = client.get("https://api.stripe.test/").send().await.unwrap();
    assert_eq!(response.status(), 502);
}

#[tokio::test]
async fn leaf_certificates_are_minted_per_host_and_cached() {
    let ca = decoy::ca::DecoyCa::ephemeral().unwrap();
    let a = ca.leaf_for("api.stripe.test").unwrap();
    let again = ca.leaf_for("API.stripe.test").unwrap();
    let b = ca.leaf_for("api.sendgrid.test").unwrap();
    assert!(
        std::sync::Arc::ptr_eq(&a, &again),
        "second lookup hits the cache"
    );
    assert!(!std::sync::Arc::ptr_eq(&a, &b));
    assert_ne!(a.cert[0].as_ref(), b.cert[0].as_ref());
}
