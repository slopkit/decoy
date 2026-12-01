//! Real HTTPS calls through Decoy used as an explicit proxy (`HTTPS_PROXY`).

mod common;

use common::*;
use serde_json::json;

#[tokio::test]
async fn rule_answers_https_through_proxy_and_call_is_journaled() {
    let fx = Fixture::start().await;
    fx.intercept(json!("fail")).await;
    let rule_id = fx
        .add_rule(json!({
            "host": "api.stripe.test",
            "method": "POST",
            "path": { "exact": "/v1/charges" },
            "respond": {
                "status": 402,
                "headers": { "x-stub": "yes" },
                "json": { "error": { "code": "card_declined" } }
            }
        }))
        .await;

    let response = fx
        .proxy_client()
        .post("https://api.stripe.test/v1/charges?expand=x")
        .header("baggage", "scenario=sc-1,step=3")
        .body("amount=100")
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 402);
    assert_eq!(response.headers()["x-stub"], "yes");
    assert_eq!(response.headers()["x-decoy-rule"], rule_id.as_str());
    assert_eq!(response.headers()["content-type"], "application/json");
    let body: serde_json::Value = response.json().await.unwrap();
    assert_eq!(body["error"]["code"], "card_declined");

    // The real origin was never contacted.
    assert_eq!(
        fx.origin
            .seen
            .count
            .load(std::sync::atomic::Ordering::SeqCst),
        0
    );

    let calls = fx.calls("").await;
    assert_eq!(calls.len(), 1);
    let call = &calls[0];
    assert_eq!(call["host"], "api.stripe.test");
    assert_eq!(call["mode"], "proxy");
    assert_eq!(call["scheme"], "https");
    assert_eq!(call["method"], "POST");
    assert_eq!(call["path"], "/v1/charges");
    assert_eq!(call["query"], "expand=x");
    assert_eq!(call["request"]["body"], "amount=100");
    assert_eq!(
        call["request"]["headers"]["baggage"],
        "scenario=sc-1,step=3"
    );
    assert_eq!(call["response"]["status"], 402);
    assert_eq!(call["rule_id"], rule_id.as_str());
    assert_eq!(call["outcome"], "rule");
    assert!(
        call["response"]["body"]
            .as_str()
            .unwrap()
            .contains("card_declined")
    );
}

#[tokio::test]
async fn client_that_does_not_trust_the_decoy_ca_is_rejected() {
    let fx = Fixture::start().await;
    fx.intercept(json!("default")).await;
    let client = reqwest::Client::builder()
        .no_proxy()
        .tls_certs_only([reqwest::Certificate::from_pem(fx.origin.ca_pem.as_bytes()).unwrap()])
        .proxy(reqwest::Proxy::all(format!("http://{}", fx.decoy.proxy.unwrap())).unwrap())
        .build()
        .unwrap();
    assert!(client.get("https://api.stripe.test/").send().await.is_err());
    assert!(fx.calls("").await.is_empty());
}

#[tokio::test]
async fn plain_http_through_the_proxy_is_intercepted_too() {
    let fx = Fixture::start().await;
    fx.intercept(json!("fail")).await;
    fx.add_rule(json!({ "host": "api.stripe.test", "respond": { "body": "hello over http" } }))
        .await;
    let client = reqwest::Client::builder()
        .no_proxy()
        .proxy(reqwest::Proxy::all(format!("http://{}", fx.decoy.proxy.unwrap())).unwrap())
        .build()
        .unwrap();
    let response = client
        .get("http://api.stripe.test/anything")
        .send()
        .await
        .unwrap();
    assert_eq!(response.text().await.unwrap(), "hello over http");
    let calls = fx.calls("").await;
    assert_eq!(calls[0]["scheme"], "http");
    assert_eq!(calls[0]["mode"], "proxy");
}

#[tokio::test]
async fn hosts_that_are_not_intercepted_are_tunnelled_untouched() {
    let fx = Fixture::start().await;
    fx.intercept(json!("fail")).await;
    // `localhost` is not an Intercepted Host: CONNECT is tunnelled and the client sees the real
    // origin's certificate, issued by the origin CA, not the Decoy CA.
    let client = reqwest::Client::builder()
        .no_proxy()
        .tls_certs_only([reqwest::Certificate::from_pem(fx.origin.ca_pem.as_bytes()).unwrap()])
        .proxy(reqwest::Proxy::all(format!("http://{}", fx.decoy.proxy.unwrap())).unwrap())
        .build()
        .unwrap();
    let response = client
        .get(format!("https://localhost:{}/real", fx.origin.port))
        .send()
        .await
        .unwrap();
    assert_eq!(response.headers()["x-origin"], "real");
    assert_eq!(
        fx.origin
            .seen
            .count
            .load(std::sync::atomic::Ordering::SeqCst),
        1
    );
    // Tunnelled traffic is not part of the Call Journal.
    assert!(fx.calls("").await.is_empty());
}

#[tokio::test]
async fn connect_to_an_unreachable_host_answers_502() {
    let fx = Fixture::start().await;
    let client = reqwest::Client::builder()
        .no_proxy()
        .proxy(reqwest::Proxy::all(format!("http://{}", fx.decoy.proxy.unwrap())).unwrap())
        .build()
        .unwrap();
    // Port 1 on localhost: nothing listens there.
    assert!(client.get("https://localhost:1/").send().await.is_err());
}
