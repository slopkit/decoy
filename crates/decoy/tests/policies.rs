//! Unmatched Policy: what happens to an intercepted request that no Rule matches.

mod common;

use common::*;
use serde_json::json;
use std::sync::atomic::Ordering;

#[tokio::test]
async fn fail_answers_502_with_a_clear_body() {
    let fx = Fixture::start().await;
    fx.intercept(json!("fail")).await;
    let response = fx
        .proxy_client()
        .get("https://api.stripe.test/v1/unknown")
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 502);
    assert_eq!(response.headers()["x-decoy-outcome"], "fail");
    let body: serde_json::Value = response.json().await.unwrap();
    assert!(body["error"].as_str().unwrap().contains("no Rule matched"));
    assert_eq!(body["host"], "api.stripe.test");
    assert_eq!(body["path"], "/v1/unknown");
    assert_eq!(body["method"], "GET");

    let calls = fx.calls("").await;
    assert_eq!(calls[0]["outcome"], "fail");
    assert_eq!(calls[0]["rule_id"], serde_json::Value::Null);
    assert_eq!(fx.origin.seen.count.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn fail_status_is_configurable() {
    let fx = Fixture::start().await;
    fx.intercept(json!({ "policy": "fail", "status": 501 }))
        .await;
    let response = fx
        .proxy_client()
        .get("https://api.stripe.test/")
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 501);
}

#[tokio::test]
async fn default_answers_with_the_configured_canned_response() {
    let fx = Fixture::start().await;
    fx.intercept(json!({
        "policy": "default",
        "response": { "status": 200, "headers": { "x-canned": "1" }, "json": { "ok": true } }
    }))
    .await;
    let response = fx
        .proxy_client()
        .get("https://api.stripe.test/whatever")
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 200);
    assert_eq!(response.headers()["x-canned"], "1");
    assert_eq!(response.headers()["x-decoy-outcome"], "default");
    assert_eq!(
        response.json::<serde_json::Value>().await.unwrap(),
        json!({ "ok": true })
    );
    assert_eq!(fx.calls("").await[0]["outcome"], "default");
    assert_eq!(fx.origin.seen.count.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn default_without_a_response_answers_empty_json() {
    let fx = Fixture::start().await;
    fx.intercept(json!("default")).await;
    let response = fx
        .proxy_client()
        .get("https://api.stripe.test/")
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 200);
    assert_eq!(response.text().await.unwrap(), "{}");
}

#[tokio::test]
async fn passthrough_forwards_to_the_real_host_through_the_proxy() {
    let fx = Fixture::start().await;
    fx.intercept(json!("passthrough")).await;
    // The explicit port makes CONNECT carry the origin's port; Decoy resolves the name through
    // the upstream resolver (127.0.0.1), not through its own DNS answer.
    let url = format!("https://api.stripe.test:{}/v1/balance?x=1", fx.origin.port);
    let response = fx
        .proxy_client()
        .post(url)
        .header("baggage", "scenario=pt-1")
        .body("payload")
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 200);
    assert_eq!(response.headers()["x-origin"], "real");
    assert_eq!(response.headers()["x-decoy-outcome"], "passthrough");
    let body: serde_json::Value = response.json().await.unwrap();
    assert_eq!(body["origin"], "real");

    assert_eq!(fx.origin.seen.count.load(Ordering::SeqCst), 1);
    let seen = fx.origin.seen.requests.lock().unwrap()[0].clone();
    assert_eq!(seen["method"], "POST");
    assert_eq!(seen["path"], "/v1/balance?x=1");
    assert_eq!(seen["baggage"], "scenario=pt-1");
    assert_eq!(seen["body"], "payload");
    assert_eq!(seen["host"], format!("api.stripe.test:{}", fx.origin.port));

    let calls = fx.calls("").await;
    assert_eq!(calls[0]["outcome"], "passthrough");
    assert_eq!(calls[0]["response"]["status"], 200);
}

#[tokio::test]
async fn passthrough_forwards_to_the_real_host_in_transparent_mode() {
    let fx = Fixture::start().await;
    fx.intercept(json!("passthrough")).await;
    let (client, _) = fx.transparent_client("api.stripe.test").await;
    let response = client
        .get("https://api.stripe.test/v1/ping")
        .send()
        .await
        .unwrap();
    assert_eq!(response.headers()["x-origin"], "real");
    assert_eq!(fx.origin.seen.count.load(Ordering::SeqCst), 1);
    assert_eq!(fx.calls("").await[0]["mode"], "transparent");
}

#[tokio::test]
async fn passthrough_failure_is_a_clear_502() {
    let fx = Fixture::start_with(|c| c.transparent_https_port = 1).await;
    fx.intercept(json!("passthrough")).await;
    let (client, _) = fx.transparent_client("api.stripe.test").await;
    let response = client.get("https://api.stripe.test/").send().await.unwrap();
    assert_eq!(response.status(), 502);
    let body: serde_json::Value = response.json().await.unwrap();
    assert!(
        body["error"]
            .as_str()
            .unwrap()
            .contains("passthrough to api.stripe.test:1 failed")
    );
    assert!(fx.calls("").await[0]["error"].is_string());
}

#[tokio::test]
async fn a_rule_wins_over_the_policy_and_the_policy_changes_at_runtime() {
    let fx = Fixture::start().await;
    fx.intercept(json!("fail")).await;
    fx.add_rule(json!({ "host": "api.stripe.test", "path": { "exact": "/known" }, "respond": { "body": "known" } })).await;
    let client = fx.proxy_client();

    assert_eq!(
        client
            .get("https://api.stripe.test/known")
            .send()
            .await
            .unwrap()
            .status(),
        200
    );
    assert_eq!(
        client
            .get("https://api.stripe.test/other")
            .send()
            .await
            .unwrap()
            .status(),
        502
    );

    let (status, body) = fx
        .put("/hosts/api.stripe.test", json!({ "unmatched": "default" }))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["unmatched"]["policy"], "default");
    assert_eq!(
        client
            .get("https://api.stripe.test/other")
            .send()
            .await
            .unwrap()
            .status(),
        200
    );
}
