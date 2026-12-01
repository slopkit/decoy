//! DNS + transparent TLS: the client resolves the Intercepted Host through Decoy's DNS and
//! connects straight to Decoy's TLS port. Nothing is configured on the client but the CA.

mod common;

use common::*;
use hickory_proto::op::ResponseCode;
use hickory_proto::rr::RecordType;
use serde_json::json;
use std::net::Ipv4Addr;

#[tokio::test]
async fn dns_then_tls_answers_with_a_rule_and_journals_the_call() {
    let fx = Fixture::start().await;
    fx.intercept(json!("fail")).await;
    let rule_id = fx
        .add_rule(json!({
            "host": "api.stripe.test",
            "path": { "prefix": "/v1/" },
            "respond": { "status": 200, "json": { "id": "ch_stub" } }
        }))
        .await;

    let (client, ips) = fx.transparent_client("api.stripe.test").await;
    assert_eq!(
        ips,
        vec![Ipv4Addr::LOCALHOST],
        "Decoy's DNS answers with Decoy's address"
    );
    let response = client
        .get("https://api.stripe.test/v1/charges/ch_1")
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 200);
    assert_eq!(
        response.version(),
        reqwest::Version::HTTP_2,
        "ALPN negotiates h2"
    );
    let body: serde_json::Value = response.json().await.unwrap();
    assert_eq!(body["id"], "ch_stub");

    let calls = fx.calls("").await;
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0]["mode"], "transparent");
    assert_eq!(calls[0]["host"], "api.stripe.test");
    assert_eq!(calls[0]["path"], "/v1/charges/ch_1");
    assert_eq!(calls[0]["rule_id"], rule_id.as_str());
}

#[tokio::test]
async fn dns_answers_intercepted_hosts_and_forwards_everything_else() {
    let fx = Fixture::start().await;
    let dns = fx.decoy.dns_udp.unwrap();
    fx.post("/hosts", json!({ "name": "gone.test" })).await;

    // Intercepted: Decoy's address, over UDP and TCP.
    assert_eq!(
        dns_a(dns, "gone.test", false).await,
        vec![Ipv4Addr::LOCALHOST]
    );
    assert_eq!(
        dns_a(fx.decoy.dns_tcp.unwrap(), "gone.test", true).await,
        vec![Ipv4Addr::LOCALHOST]
    );
    // Every other name goes upstream, over UDP and TCP clients alike. (The fake upstream only
    // speaks UDP; Decoy forwards a TCP client's query over UDP first.)
    assert_eq!(
        dns_a(dns, "plain.test", false).await,
        vec![Ipv4Addr::new(203, 0, 113, 7)]
    );

    // Other record types for an Intercepted Host are NODATA, not forwarded, so a client cannot
    // find the real address through AAAA or HTTPS records.
    let aaaa = dns_query(dns, "gone.test", RecordType::AAAA, false).await;
    assert_eq!(aaaa.metadata.response_code, ResponseCode::NoError);
    assert!(aaaa.answers.is_empty());
    let https = dns_query(dns, "gone.test", RecordType::HTTPS, false).await;
    assert!(https.answers.is_empty());

    // Removing the Intercepted Host gives the real answer back.
    let (status, _) = fx.delete("/hosts/gone.test").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        dns_a(dns, "gone.test", false).await,
        vec![Ipv4Addr::new(203, 0, 113, 50)]
    );
}

#[tokio::test]
async fn wildcard_hosts_cover_subdomains() {
    let fx = Fixture::start().await;
    fx.post(
        "/hosts",
        json!({ "name": "*.stripe.test", "unmatched": "fail" }),
    )
    .await;
    let dns = fx.decoy.dns_udp.unwrap();
    assert_eq!(
        dns_a(dns, "files.stripe.test", false).await,
        vec![Ipv4Addr::LOCALHOST]
    );
    assert!(dns_a(dns, "plain.test", false).await != vec![Ipv4Addr::LOCALHOST]);
    fx.add_rule(json!({ "host": "*.stripe.test", "respond": { "body": "wild" } }))
        .await;

    let (client, _) = fx.transparent_client("files.stripe.test").await;
    let response = client
        .get("https://files.stripe.test/x")
        .send()
        .await
        .unwrap();
    assert_eq!(response.text().await.unwrap(), "wild");
    assert_eq!(fx.calls("").await[0]["host"], "files.stripe.test");
}

#[tokio::test]
async fn tls_handshake_for_a_host_that_is_not_intercepted_fails() {
    let fx = Fixture::start().await;
    fx.intercept(json!("fail")).await;
    // Connect to Decoy's TLS port asking for a host Decoy does not intercept.
    let tls = fx.decoy.tls.unwrap();
    let client = fx.plain_client_resolving("not-intercepted.test", tls);
    assert!(
        client
            .get("https://not-intercepted.test/")
            .send()
            .await
            .is_err()
    );
    assert!(fx.calls("").await.is_empty());
}

impl Fixture {
    fn plain_client_resolving(&self, host: &str, to: std::net::SocketAddr) -> reqwest::Client {
        reqwest::Client::builder()
            .no_proxy()
            .tls_certs_only([reqwest::Certificate::from_pem(self.ca_pem().as_bytes()).unwrap()])
            .resolve(host, to)
            .build()
            .unwrap()
    }
}

#[tokio::test]
async fn transparent_plain_http_routes_by_host_header() {
    let fx = Fixture::start().await;
    fx.intercept(json!("fail")).await;
    fx.add_rule(json!({ "host": "api.stripe.test", "respond": { "body": "plain http" } }))
        .await;
    let http = fx.decoy.http.unwrap();
    let client = reqwest::Client::builder()
        .no_proxy()
        .resolve("api.stripe.test", http)
        .build()
        .unwrap();
    let response = client
        .get("http://api.stripe.test/ping")
        .send()
        .await
        .unwrap();
    assert_eq!(response.text().await.unwrap(), "plain http");
    let calls = fx.calls("").await;
    assert_eq!(calls[0]["mode"], "transparent");
    assert_eq!(calls[0]["scheme"], "http");
}
