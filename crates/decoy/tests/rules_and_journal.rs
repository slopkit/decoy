//! Rule matching, bulk deletion, and the Call Journal's query API.

mod common;

use common::*;
use serde_json::json;
use std::time::{Duration, Instant};

async fn status_of(
    client: &reqwest::Client,
    method: reqwest::Method,
    url: &str,
    headers: &[(&str, &str)],
) -> (u16, String) {
    let mut request = client.request(method, url);
    for (name, value) in headers {
        request = request.header(*name, *value);
    }
    let response = request.send().await.unwrap();
    (response.status().as_u16(), response.text().await.unwrap())
}

#[tokio::test]
async fn rules_match_on_path_method_and_headers() {
    let fx = Fixture::start().await;
    fx.intercept(json!("fail")).await;
    fx.add_rule(json!({ "host": "api.stripe.test", "path": { "exact": "/exact" }, "respond": { "body": "exact" } })).await;
    fx.add_rule(json!({ "host": "api.stripe.test", "path": { "prefix": "/pre/" }, "respond": { "body": "prefix" } })).await;
    fx.add_rule(json!({ "host": "api.stripe.test", "path": { "glob": "/g/*/item" }, "respond": { "body": "glob" } })).await;
    fx.add_rule(json!({ "host": "api.stripe.test", "path": { "exact": "/m" }, "method": ["PUT", "patch"], "respond": { "body": "method" } })).await;
    fx.add_rule(json!({
        "host": "api.stripe.test",
        "path": { "exact": "/b" },
        "headers": [{ "name": "Baggage", "contains": "scenario=A" }],
        "respond": { "body": "scenario A" }
    }))
    .await;
    fx.add_rule(json!({
        "host": "api.stripe.test",
        "path": { "exact": "/b" },
        "headers": [{ "name": "baggage", "contains": "scenario=B" }, { "name": "x-key", "equals": "k" }],
        "respond": { "body": "scenario B" }
    }))
    .await;

    let c = fx.proxy_client();
    let base = "https://api.stripe.test";
    let get = reqwest::Method::GET;
    assert_eq!(
        status_of(&c, get.clone(), &format!("{base}/exact?q=1"), &[]).await,
        (200, "exact".into())
    );
    assert_eq!(
        status_of(&c, get.clone(), &format!("{base}/exact/more"), &[])
            .await
            .0,
        502
    );
    assert_eq!(
        status_of(&c, get.clone(), &format!("{base}/pre/anything/deep"), &[]).await,
        (200, "prefix".into())
    );
    assert_eq!(
        status_of(&c, get.clone(), &format!("{base}/g/42/item"), &[]).await,
        (200, "glob".into())
    );
    assert_eq!(
        status_of(&c, get.clone(), &format!("{base}/g/4/2/item"), &[])
            .await
            .0,
        502
    );
    assert_eq!(
        status_of(&c, reqwest::Method::PATCH, &format!("{base}/m"), &[]).await,
        (200, "method".into())
    );
    assert_eq!(
        status_of(&c, get.clone(), &format!("{base}/m"), &[])
            .await
            .0,
        502
    );

    // Substring match on baggage, header names case-insensitive, extra baggage members allowed.
    let a = [("baggage", "user=1,scenario=A,step=2")];
    assert_eq!(
        status_of(&c, get.clone(), &format!("{base}/b"), &a).await,
        (200, "scenario A".into())
    );
    let b = [("baggage", "scenario=B"), ("x-key", "k")];
    assert_eq!(
        status_of(&c, get.clone(), &format!("{base}/b"), &b).await,
        (200, "scenario B".into())
    );
    let b_wrong_key = [("baggage", "scenario=B"), ("x-key", "nope")];
    assert_eq!(
        status_of(&c, get.clone(), &format!("{base}/b"), &b_wrong_key)
            .await
            .0,
        502
    );
    assert_eq!(status_of(&c, get, &format!("{base}/b"), &[]).await.0, 502);
}

#[tokio::test]
async fn newest_rule_wins_unless_priority_says_otherwise() {
    let fx = Fixture::start().await;
    fx.intercept(json!("fail")).await;
    let first = fx
        .add_rule(json!({ "host": "api.stripe.test", "respond": { "body": "first" } }))
        .await;
    let c = fx.proxy_client();
    assert_eq!(
        c.get("https://api.stripe.test/")
            .send()
            .await
            .unwrap()
            .text()
            .await
            .unwrap(),
        "first"
    );
    fx.add_rule(json!({ "host": "api.stripe.test", "respond": { "body": "second" } }))
        .await;
    assert_eq!(
        c.get("https://api.stripe.test/")
            .send()
            .await
            .unwrap()
            .text()
            .await
            .unwrap(),
        "second"
    );
    fx.add_rule(
        json!({ "host": "api.stripe.test", "priority": 10, "respond": { "body": "important" } }),
    )
    .await;
    fx.add_rule(json!({ "host": "api.stripe.test", "respond": { "body": "third" } }))
        .await;
    assert_eq!(
        c.get("https://api.stripe.test/")
            .send()
            .await
            .unwrap()
            .text()
            .await
            .unwrap(),
        "important"
    );

    let (_, rule) = fx.get(&format!("/rules/{first}")).await;
    assert_eq!(rule["hits"], 1);
}

#[tokio::test]
async fn responses_support_headers_delay_binary_bodies_and_multiple_values() {
    let fx = Fixture::start().await;
    fx.intercept(json!("fail")).await;
    fx.add_rule(json!({
        "host": "api.stripe.test",
        "path": { "exact": "/slow" },
        "respond": { "status": 201, "delay_ms": 300, "headers": { "set-cookie": ["a=1", "b=2"] }, "body": "late" }
    }))
    .await;
    fx.add_rule(json!({
        "host": "api.stripe.test",
        "path": { "exact": "/bin" },
        "respond": { "body_base64": "AP8A/w==" }
    }))
    .await;
    let c = fx.proxy_client();
    let started = Instant::now();
    let response = c.get("https://api.stripe.test/slow").send().await.unwrap();
    assert!(started.elapsed() >= Duration::from_millis(300));
    assert_eq!(response.status(), 201);
    assert_eq!(response.headers().get_all("set-cookie").iter().count(), 2);

    let bytes = c
        .get("https://api.stripe.test/bin")
        .send()
        .await
        .unwrap()
        .bytes()
        .await
        .unwrap();
    assert_eq!(&bytes[..], &[0u8, 255, 0, 255]);
    let calls = fx.calls("path=/bin").await;
    assert_eq!(calls[0]["response"]["body_base64"], "AP8A/w==");
    assert_eq!(calls[0]["response"]["body_size"], 4);
}

#[tokio::test]
async fn rules_are_deleted_by_id_label_and_host() {
    let fx = Fixture::start().await;
    fx.intercept(json!("fail")).await;
    fx.post("/hosts", json!({ "name": "other.stripe.test" }))
        .await;
    let a1 = fx
        .add_rule(json!({ "label": "run-1", "host": "api.stripe.test", "respond": {} }))
        .await;
    fx.add_rule(json!({ "label": "run-1", "host": "api.stripe.test", "respond": {} }))
        .await;
    fx.add_rule(json!({ "label": "run-1", "host": "other.stripe.test", "respond": {} }))
        .await;
    fx.add_rule(json!({ "label": "run-2", "host": "api.stripe.test", "respond": {} }))
        .await;

    let (_, listed) = fx.get("/rules?label=run-1").await;
    assert_eq!(listed["rules"].as_array().unwrap().len(), 3);
    let (_, listed) = fx.get("/rules?host=api.stripe.test").await;
    assert_eq!(listed["rules"].as_array().unwrap().len(), 3);

    let (status, _) = fx.delete(&format!("/rules/{a1}")).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        fx.delete(&format!("/rules/{a1}")).await.0,
        StatusCode::NOT_FOUND
    );

    let (status, body) = fx.delete("/rules?label=run-1").await;
    assert_eq!((status, &body["removed"]), (StatusCode::OK, &json!(2)));
    let (_, listed) = fx.get("/rules").await;
    assert_eq!(listed["rules"].as_array().unwrap().len(), 1);
    assert_eq!(listed["rules"][0]["label"], "run-2");

    // No filter at all is refused unless asked for explicitly.
    assert_eq!(fx.delete("/rules").await.0, StatusCode::BAD_REQUEST);
    let (_, body) = fx.delete("/rules?all=true").await;
    assert_eq!(body["removed"], 1);
}

#[tokio::test]
async fn bulk_create_is_all_or_nothing_and_removing_a_host_removes_its_rules() {
    let fx = Fixture::start().await;
    fx.intercept(json!("fail")).await;
    let (status, body) = fx
        .post(
            "/rules",
            json!([
                { "host": "api.stripe.test", "respond": {} },
                { "host": "unknown.test", "respond": {} }
            ]),
        )
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(
        fx.get("/rules").await.1["rules"].as_array().unwrap().len(),
        0
    );

    // The second item is not a Rule: `host` has the wrong type.
    let (status, body) = fx
        .post(
            "/rules",
            json!([
                { "host": "api.stripe.test", "respond": {} },
                { "host": 7, "respond": {} }
            ]),
        )
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(
        fx.get("/rules").await.1["rules"].as_array().unwrap().len(),
        0
    );

    let (status, body) = fx
        .post(
            "/rules",
            json!([
                { "label": "x", "host": "api.stripe.test", "respond": {} },
                { "label": "x", "host": "api.stripe.test", "respond": {} }
            ]),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED);
    assert_eq!(body["rules"].as_array().unwrap().len(), 2);

    let (_, body) = fx.delete("/hosts/api.stripe.test").await;
    assert_eq!(body["rules_removed"], 2);
}

#[tokio::test]
async fn invalid_requests_are_rejected_with_clear_errors() {
    let fx = Fixture::start().await;
    fx.intercept(json!("fail")).await;
    for (rule, expect) in [
        (
            json!({ "host": "nope.test", "respond": {} }),
            "not an Intercepted Host",
        ),
        (
            json!({ "host": "api.stripe.test" }),
            "exactly one of `respond` and `handler`",
        ),
        (
            json!({ "host": "api.stripe.test", "respond": { "status": 99 } }),
            "status",
        ),
        (
            json!({ "host": "api.stripe.test", "respond": { "body": "a", "json": 1 } }),
            "at most one",
        ),
        (
            json!({ "host": "api.stripe.test", "respond": {}, "path": { "exact": "no-slash" } }),
            "must start with /",
        ),
        (
            json!({ "host": "api.stripe.test", "respond": {}, "typo": 1 }),
            "typo",
        ),
    ] {
        let (status, body) = fx.post("/rules", rule.clone()).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{rule}");
        assert!(
            body["error"].as_str().unwrap().contains(expect),
            "{rule}: {body}"
        );
    }
    assert_eq!(
        fx.post("/hosts", json!({ "name": "1.2.3.4" })).await.0,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    assert_eq!(
        fx.post(
            "/hosts",
            json!({ "name": "a.test", "unmatched": "nonsense" })
        )
        .await
        .0,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    assert_eq!(
        fx.post(
            "/hosts",
            json!({ "name": "a.test", "unmatched": { "policy": "fail", "status": 200 } })
        )
        .await
        .0,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    assert_eq!(
        fx.delete("/hosts/never.test").await.0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(fx.get("/nope").await.0, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn handlers_are_refused_until_a_handler_runtime_exists() {
    let fx = Fixture::start().await;
    fx.intercept(json!("fail")).await;
    let (status, body) = fx
        .post(
            "/rules",
            json!({ "host": "api.stripe.test", "handler": { "module": "x.ts" } }),
        )
        .await;
    assert_eq!(status, StatusCode::NOT_IMPLEMENTED, "{body}");
}

#[tokio::test]
async fn the_call_journal_filters_by_host_path_header_and_time() {
    let fx = Fixture::start().await;
    fx.intercept(json!("default")).await;
    fx.post(
        "/hosts",
        json!({ "name": "api.sendgrid.test", "unmatched": "default" }),
    )
    .await;
    let c = fx.proxy_client();

    c.get("https://api.stripe.test/v1/charges")
        .header("baggage", "scenario=one")
        .send()
        .await
        .unwrap();
    let (_, after_first) = {
        let calls = fx.calls("").await;
        (0, calls[0]["seq"].as_u64().unwrap())
    };
    tokio::time::sleep(Duration::from_millis(20)).await;
    let marker = {
        let now = time::OffsetDateTime::now_utc();
        now.format(&time::format_description::well_known::Rfc3339)
            .unwrap()
    };
    tokio::time::sleep(Duration::from_millis(20)).await;
    c.post("https://api.stripe.test/v1/refunds")
        .header("baggage", "scenario=two")
        .body("r")
        .send()
        .await
        .unwrap();
    c.get("https://api.sendgrid.test/v3/mail/send")
        .send()
        .await
        .unwrap();

    assert_eq!(fx.calls("").await.len(), 3);
    assert_eq!(fx.calls("host=api.sendgrid.test").await.len(), 1);
    assert_eq!(fx.calls("path_prefix=/v1/").await.len(), 2);
    assert_eq!(fx.calls("path=/v1/refunds").await.len(), 1);
    assert_eq!(fx.calls("method=post").await.len(), 1);
    assert_eq!(fx.calls("header=baggage:scenario=two").await.len(), 1);
    assert_eq!(fx.calls("header=baggage:scenario").await.len(), 2);
    assert_eq!(fx.calls("header=baggage").await.len(), 2);
    assert_eq!(
        fx.calls("header=baggage:scenario=one&host=api.stripe.test")
            .await
            .len(),
        1
    );
    assert_eq!(fx.calls("outcome=default").await.len(), 3);
    assert_eq!(fx.calls("outcome=fail").await.len(), 0);
    let since = fx
        .calls(&format!("since={}", marker.replace('+', "%2B")))
        .await;
    assert_eq!(since.len(), 2, "{since:?}");
    assert_eq!(fx.calls(&format!("after={after_first}")).await.len(), 2);
    assert_eq!(fx.calls("limit=1").await.len(), 1);
    assert_eq!(
        fx.calls("limit=1").await[0]["host"],
        "api.sendgrid.test",
        "limit keeps the newest"
    );
    let lean = fx.calls("bodies=false").await;
    assert!(lean[0]["request"].get("body").is_none() && lean[0]["response"].get("body").is_none());

    // One call by id.
    let id = fx.calls("path=/v1/refunds").await[0]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let (status, call) = fx.get(&format!("/calls/{id}")).await;
    assert_eq!(
        (status, call["request"]["body"].clone()),
        (StatusCode::OK, json!("r"))
    );

    // Clear by filter, then everything.
    assert_eq!(
        fx.delete("/calls?host=api.sendgrid.test").await.1["removed"],
        1
    );
    assert_eq!(fx.calls("").await.len(), 2);
    assert_eq!(fx.delete("/calls").await.1["removed"], 2);
    assert!(fx.calls("").await.is_empty());
    assert_eq!(
        fx.get("/calls?since=garbage").await.0,
        StatusCode::BAD_REQUEST
    );
}

#[tokio::test]
async fn the_journal_is_bounded_and_truncates_large_bodies() {
    let fx = Fixture::start_with(|c| {
        c.journal_capacity = 3;
        c.journal_body = 4;
    })
    .await;
    fx.intercept(json!("default")).await;
    let c = fx.proxy_client();
    for i in 0..5 {
        c.post(format!("https://api.stripe.test/n{i}"))
            .body("0123456789")
            .send()
            .await
            .unwrap();
    }
    let calls = fx.calls("").await;
    assert_eq!(calls.len(), 3);
    assert_eq!(calls[0]["path"], "/n2");
    assert_eq!(calls[0]["request"]["body"], "0123");
    assert_eq!(calls[0]["request"]["body_size"], 10);
    assert_eq!(calls[0]["request"]["body_truncated"], true);
}

#[tokio::test]
async fn reset_clears_rules_and_calls_but_keeps_hosts() {
    let fx = Fixture::start().await;
    fx.intercept(json!("default")).await;
    fx.add_rule(json!({ "host": "api.stripe.test", "respond": {} }))
        .await;
    fx.proxy_client()
        .get("https://api.stripe.test/")
        .send()
        .await
        .unwrap();
    let (status, body) = fx.post("/reset", json!({})).await;
    assert_eq!(
        (
            status,
            body["rules_removed"].clone(),
            body["calls_removed"].clone()
        ),
        (StatusCode::OK, json!(1), json!(1))
    );
    assert_eq!(
        fx.get("/hosts").await.1["hosts"].as_array().unwrap().len(),
        1
    );
}
