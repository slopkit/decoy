//! The seam C3 and C4 plug into: a Rule with a `handler` is answered by the registered runtime.

mod common;

use std::sync::Arc;

use common::*;
use decoy::handler::{HandlerError, HandlerFuture, HandlerRequest, HandlerRuntime};
use decoy::model::CompiledResponse;
use http::{HeaderValue, StatusCode as HttpStatus, header};
use serde_json::{Value, json};

/// A stand-in Rule Host: echoes the request, or fails on demand.
struct Echo;

impl HandlerRuntime for Echo {
    fn validate(&self, handler: &Value) -> Result<(), String> {
        handler
            .get("module")
            .and_then(Value::as_str)
            .map(|_| ())
            .ok_or_else(|| "handler needs a `module`".into())
    }

    fn invoke<'a>(&'a self, handler: &'a Value, request: HandlerRequest) -> HandlerFuture<'a> {
        Box::pin(async move {
            if handler["module"] == "boom" {
                return Err(HandlerError("handler exploded".into()));
            }
            let body = json!({
                "module": handler["module"],
                "rule": request.rule_id,
                "host": request.host,
                "method": request.method,
                "path": request.path,
                "body": String::from_utf8_lossy(&request.body),
            });
            Ok(CompiledResponse {
                status: HttpStatus::CREATED,
                headers: vec![(
                    header::CONTENT_TYPE,
                    HeaderValue::from_static("application/json"),
                )],
                body: body.to_string().into(),
                delay: None,
            })
        })
    }
}

#[tokio::test]
async fn a_registered_runtime_answers_handler_rules_and_failures_are_journaled() {
    let fx = Fixture::start_full(|_| {}, Some(Arc::new(Echo))).await;
    fx.intercept(json!("fail")).await;

    let (status, body) = fx
        .post(
            "/rules",
            json!({ "host": "api.stripe.test", "handler": {} }),
        )
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");

    let echo = fx.add_rule(json!({ "host": "api.stripe.test", "path": { "exact": "/echo" }, "handler": { "module": "echo.ts" } })).await;
    fx.add_rule(json!({ "host": "api.stripe.test", "path": { "exact": "/boom" }, "handler": { "module": "boom" } })).await;

    let c = fx.proxy_client();
    let response = c
        .post("https://api.stripe.test/echo")
        .body("hi")
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 201);
    let body: Value = response.json().await.unwrap();
    assert_eq!(body["module"], "echo.ts");
    assert_eq!(body["rule"], echo.as_str());
    assert_eq!(body["body"], "hi");

    let response = c.get("https://api.stripe.test/boom").send().await.unwrap();
    assert_eq!(response.status(), 502);
    let calls = fx.calls("path=/boom").await;
    assert_eq!(calls[0]["error"], "handler exploded");
    assert_eq!(calls[0]["outcome"], "rule");
}

#[tokio::test]
async fn oversized_request_bodies_are_refused_with_413_and_journaled() {
    let fx = Fixture::start_with(|c| c.max_body = 8).await;
    fx.intercept(json!("default")).await;
    let response = fx
        .proxy_client()
        .post("https://api.stripe.test/")
        .body("0123456789abcdef")
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 413);
    let calls = fx.calls("").await;
    assert_eq!(calls[0]["response"]["status"], 413);
    assert!(calls[0]["error"].as_str().unwrap().contains("rejected"));
}
