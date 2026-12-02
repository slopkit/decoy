//! C3: Handlers answered by a Rule Host in node, bun and deno, with real requests through the
//! proxy.

mod common;

use std::path::PathBuf;
use std::sync::Arc;

use common::*;
use decoy::handlers::{Handlers, Mode};
use decoy::rule_host::RuleHost;
use serde_json::{Value, json};

fn handler_path(name: &str) -> String {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/handlers")
        .join(name)
        .display()
        .to_string()
}

fn have(program: &str) -> bool {
    std::process::Command::new(program)
        .arg("--version")
        .output()
        .is_ok()
}

async fn fixture(runtime: &[&str], mode: Mode) -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let handlers = Handlers {
        host: RuleHost::new(runtime.iter().map(|s| s.to_string()).collect(), dir.path()),
        embedded: Default::default(),
        default_mode: mode,
    };
    let fx = Fixture::start_full(|_| {}, Some(Arc::new(handlers))).await;
    fx.intercept(json!("fail")).await;
    std::mem::forget(dir);
    fx
}

async fn exercise(fx: &Fixture) {
    let rule = fx
        .add_rule(json!({
            "label": "handler", "host": "api.stripe.test", "path": { "prefix": "/v1/" },
            "handler": { "module": handler_path("echo.ts"), "env": { "greeting": "hi" } }
        }))
        .await;
    fx.add_rule(json!({
        "host": "api.stripe.test", "path": { "exact": "/text" },
        "handler": { "module": handler_path("echo.ts"), "env": { "greeting": "hi" } }
    }))
    .await;
    fx.add_rule(json!({
        "host": "api.stripe.test", "path": { "exact": "/boom" },
        "handler": { "module": handler_path("echo.ts") }
    }))
    .await;

    let c = fx.proxy_client();
    let response = c
        .post("https://api.stripe.test/v1/charges?expand=x")
        .header("content-type", "application/json")
        .body(r#"{"amount":100}"#)
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 402);
    assert_eq!(response.headers()["x-handler"], "echo");
    assert_eq!(response.headers()["x-decoy-rule"], rule.as_str());
    assert_eq!(response.headers()["x-decoy-outcome"], "rule");
    assert!(response.headers()["content-type"]
        .to_str()
        .unwrap()
        .starts_with("application/json"));
    assert_eq!(response.headers()["set-cookie"], "a=1");
    let body: Value = response.json().await.unwrap();
    assert_eq!(body["seen"]["method"], "POST");
    assert_eq!(
        body["seen"]["url"],
        "https://api.stripe.test/v1/charges?expand=x"
    );
    assert_eq!(body["seen"]["json"]["amount"], 100);
    assert_eq!(body["query"]["expand"], "x");
    assert_eq!(body["rule"], rule.as_str());

    let response = c.get("https://api.stripe.test/text").send().await.unwrap();
    assert_eq!(response.status(), 202);
    assert_eq!(response.text().await.unwrap(), "plain hi");

    let response = c.get("https://api.stripe.test/boom").send().await.unwrap();
    assert_eq!(response.status(), 502);

    // The Handler's answer is journaled like any other.
    let calls = fx.calls("path_prefix=/v1/").await;
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0]["outcome"], "rule");
    assert_eq!(calls[0]["rule_id"], rule.as_str());
    assert_eq!(calls[0]["response"]["status"], 402);
    assert!(
        calls[0]["response"]["body"]
            .as_str()
            .unwrap()
            .contains("\"amount\":100")
    );
    let calls = fx.calls("path=/boom").await;
    assert!(calls[0]["error"].as_str().unwrap().contains("kaboom"), "{calls:?}");
}

async fn runtime_case(runtime: &[&str]) {
    assert!(
        have(runtime[0]),
        "{} is required for this test (devenv provides it)",
        runtime[0]
    );
    exercise(&fixture(runtime, Mode::Host).await).await;
}

#[tokio::test]
async fn rule_host_on_node() {
    runtime_case(&["node"]).await;
}

#[tokio::test]
async fn rule_host_on_bun() {
    runtime_case(&["bun"]).await;
}

#[tokio::test]
async fn rule_host_on_deno() {
    runtime_case(&["deno", "run", "-A"]).await;
}

#[tokio::test]
async fn embedded_mode() {
    exercise(&fixture(&["definitely-not-a-runtime"], Mode::Embedded).await).await;
}

#[tokio::test]
async fn portable_handlers_give_the_same_answer_in_both_modes() {
    let mut answers = Vec::new();
    for (runtime, mode) in [
        (&["node"][..], Mode::Host),
        (&["bun"][..], Mode::Host),
        (&["deno", "run", "-A"][..], Mode::Host),
        (&["none"][..], Mode::Embedded),
    ] {
        let fx = fixture(runtime, mode).await;
        fx.add_rule(json!({
            "host": "api.stripe.test",
            "handler": { "module": handler_path("portable.ts"), "env": { "who": "me" } }
        }))
        .await;
        let response = fx
            .proxy_client()
            .post("https://api.stripe.test/v1/x?q=1")
            .header("accept", "text/x")
            .body("amount=250&currency=eur")
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), 201, "{runtime:?}");
        assert_eq!(response.headers()["x-kind"], "form");
        let cookies: Vec<_> = response.headers().get_all("set-cookie").iter().collect();
        assert_eq!(cookies.len(), 2, "{runtime:?}");
        answers.push(response.text().await.unwrap());
    }
    let first: Value = serde_json::from_str(&answers[0]).unwrap();
    assert_eq!(first["origin"], "https://api.stripe.test");
    assert_eq!(first["path"], "/v1/x");
    assert_eq!(first["amount"], 250);
    assert_eq!(first["tagged"], "<me>");
    assert_eq!(first["accept"], "text/x");
    assert_eq!(first["emoji"], "héllo ✓");
    assert_eq!(first["b64"], "ZGVjb3k=");
    assert_eq!(first["fromUrl"], "https://a.test/b/x?y=1");
    for other in &answers[1..] {
        assert_eq!(other, &answers[0]);
    }
}

#[tokio::test]
async fn embedded_mode_refuses_npm_imports_and_bad_syntax_when_the_rule_is_registered() {
    let fx = fixture(&["node"], Mode::Embedded).await;
    let (status, body) = fx
        .post(
            "/rules",
            json!({ "host": "api.stripe.test", "handler": { "module": handler_path("imports_npm.ts") } }),
        )
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    let message = body["error"].as_str().unwrap();
    assert!(message.contains("cannot import `zod`"), "{message}");
    assert!(message.contains("Rule Host"), "{message}");

    let (status, body) = fx
        .post(
            "/rules",
            json!({ "host": "api.stripe.test", "handler": { "module": handler_path("syntax_error.ts") } }),
        )
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert!(body["error"].as_str().unwrap().contains("syntax_error.ts"));

    // The same Handler is fine in the Rule Host (the import fails only when it runs).
    let (status, _) = fx
        .post(
            "/rules",
            json!({ "host": "api.stripe.test", "handler": { "module": handler_path("imports_npm.ts"), "mode": "host" } }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED);
}

#[tokio::test]
async fn embedded_mode_provides_the_sdk_import() {
    let fx = fixture(&["none"], Mode::Embedded).await;
    fx.add_rule(json!({ "host": "api.stripe.test", "handler": { "module": handler_path("sdk_import.ts") } })).await;
    let response = fx
        .proxy_client()
        .get("https://api.stripe.test/")
        .send()
        .await
        .unwrap();
    assert_eq!(response.text().await.unwrap(), "sdk ok");
}

#[tokio::test]
async fn bad_handlers_are_refused_or_reported() {
    let fx = fixture(&["node"], Mode::Host).await;
    let (status, body) = fx
        .post(
            "/rules",
            json!({ "host": "api.stripe.test", "handler": { "module": "/nope/missing.ts" } }),
        )
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert!(body["error"].as_str().unwrap().contains("does not exist"));

    let (status, _) = fx
        .post(
            "/rules",
            json!({ "host": "api.stripe.test", "handler": { "module": handler_path("echo.ts"), "bogus": 1 } }),
        )
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);

    fx.add_rule(json!({ "host": "api.stripe.test", "handler": { "module": handler_path("not_a_handler.ts") } })).await;
    let response = fx
        .proxy_client()
        .get("https://api.stripe.test/")
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 502);
    let calls = fx.calls("").await;
    assert!(
        calls[0]["error"]
            .as_str()
            .unwrap()
            .contains("default export"),
        "{calls:?}"
    );
}

#[tokio::test]
async fn a_missing_runtime_is_reported_in_the_journal() {
    let fx = fixture(&["definitely-not-a-runtime"], Mode::Host).await;
    fx.add_rule(json!({ "host": "api.stripe.test", "handler": { "module": handler_path("echo.ts") } })).await;
    let response = fx
        .proxy_client()
        .get("https://api.stripe.test/x")
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 502);
    let calls = fx.calls("").await;
    assert!(calls[0]["error"].as_str().unwrap().contains("starting Rule Host"));
}
