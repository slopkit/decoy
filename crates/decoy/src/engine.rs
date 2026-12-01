//! Decides what to answer an intercepted request with and records it in the Call Journal.

use std::sync::Arc;
use std::time::Instant;

use bytes::Bytes;
use http::{HeaderMap, HeaderName, HeaderValue, Response, StatusCode};
use http_body_util::{BodyExt, Full, Limited};
use hyper::body::Incoming;
use serde_json::json;

use crate::handler::{HandlerRequest, HandlerRuntime};
use crate::journal::{
    BodyView, CallRecord, RequestRecord, ResponseRecord, headers_view, now_ms, rfc3339,
};
use crate::model::{CompiledResponse, ResponseSpec, RuleAction, UnmatchedPolicy};
use crate::state::SharedState;
use crate::upstream::{ForwardRequest, Target, Upstream};

/// Everything request handling needs. Cheap to share.
pub struct Engine {
    pub state: SharedState,
    pub upstream: Upstream,
    pub handlers: Option<Arc<dyn HandlerRuntime>>,
    /// Requests with a larger body are refused with 413.
    pub max_body: usize,
    /// How much of each body the Call Journal keeps.
    pub journal_body: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Proxy,
    Transparent,
}

impl Mode {
    fn as_str(self) -> &'static str {
        match self {
            Mode::Proxy => "proxy",
            Mode::Transparent => "transparent",
        }
    }
}

/// Where an intercepted request was headed, as known before reading it.
#[derive(Debug, Clone)]
pub struct Origin {
    pub mode: Mode,
    pub https: bool,
    /// The Intercepted Host: the CONNECT target, the absolute-form host, or the SNI.
    pub host: String,
    /// The real service's port, used by passthrough.
    pub port: u16,
}

/// When a request arrived. Calls are numbered in arrival order, not completion order.
struct Arrival {
    seq: u64,
    time_ms: i64,
    started: Instant,
}

struct Decision {
    response: CompiledResponse,
    rule_id: Option<String>,
    outcome: &'static str,
    error: Option<String>,
}

pub async fn handle(
    engine: Arc<Engine>,
    origin: Origin,
    req: http::Request<Incoming>,
) -> Response<Full<Bytes>> {
    let arrival = Arrival {
        seq: engine.state.journal.next_seq(),
        time_ms: now_ms(),
        started: Instant::now(),
    };
    let (parts, body) = req.into_parts();
    let body = match Limited::new(body, engine.max_body).collect().await {
        Ok(collected) => collected.to_bytes(),
        Err(error) => {
            let message = format!("request body rejected: {error}");
            let decision = Decision {
                response: error_response(StatusCode::PAYLOAD_TOO_LARGE, &message),
                rule_id: None,
                outcome: "fail",
                error: Some(message),
            };
            return finish(&engine, &origin, &parts, Bytes::new(), decision, arrival);
        }
    };
    let decision = decide(&engine, &origin, &parts, &body).await;
    finish(&engine, &origin, &parts, body, decision, arrival)
}

fn finish(
    engine: &Engine,
    origin: &Origin,
    parts: &http::request::Parts,
    body: Bytes,
    decision: Decision,
    arrival: Arrival,
) -> Response<Full<Bytes>> {
    let mut response = decision.response;
    if let Some(rule_id) = &decision.rule_id
        && let Ok(value) = HeaderValue::from_str(rule_id)
    {
        response
            .headers
            .push((HeaderName::from_static("x-decoy-rule"), value));
    }
    response.headers.push((
        HeaderName::from_static("x-decoy-outcome"),
        HeaderValue::from_static(decision.outcome),
    ));

    let mut builder = Response::builder().status(response.status);
    let mut sent_headers = HeaderMap::new();
    for (name, value) in &response.headers {
        sent_headers.append(name.clone(), value.clone());
    }
    if let Some(headers) = builder.headers_mut() {
        *headers = sent_headers.clone();
    }

    engine.state.journal.push(CallRecord {
        id: format!("c{}", arrival.seq),
        seq: arrival.seq,
        time: rfc3339(arrival.time_ms),
        time_ms: arrival.time_ms,
        mode: origin.mode.as_str(),
        scheme: if origin.https { "https" } else { "http" },
        host: origin.host.clone(),
        method: parts.method.as_str().to_owned(),
        path: parts.uri.path().to_owned(),
        query: parts.uri.query().map(str::to_owned),
        request: RequestRecord {
            headers: headers_view(&parts.headers),
            body: BodyView::new(&body, engine.journal_body),
        },
        response: ResponseRecord {
            status: response.status.as_u16(),
            headers: headers_view(&sent_headers),
            body: BodyView::new(&response.body, engine.journal_body),
        },
        rule_id: decision.rule_id,
        outcome: decision.outcome,
        duration_ms: arrival.started.elapsed().as_millis() as u64,
        error: decision.error,
    });
    builder
        .body(Full::new(response.body))
        .expect("response parts are valid")
}

async fn decide(
    engine: &Engine,
    origin: &Origin,
    parts: &http::request::Parts,
    body: &Bytes,
) -> Decision {
    let state = &engine.state;
    let method = parts.method.as_str();
    let path = parts.uri.path();
    let Some(host_entry) = state.lookup_host(&origin.host) else {
        // Removed between the handshake and the request.
        let message = format!("{} is not an Intercepted Host", origin.host);
        return Decision {
            response: error_response(StatusCode::MISDIRECTED_REQUEST, &message),
            rule_id: None,
            outcome: "fail",
            error: Some(message),
        };
    };

    if let Some(rule) = state.find_rule(&origin.host, method, path, &parts.headers) {
        rule.hit();
        let rule_id = Some(rule.id.clone());
        match &rule.action {
            RuleAction::Respond(response) => {
                if let Some(delay) = response.delay {
                    tokio::time::sleep(delay).await;
                }
                return Decision {
                    response: response.clone(),
                    rule_id,
                    outcome: "rule",
                    error: None,
                };
            }
            RuleAction::Handler(handler) => {
                let Some(runtime) = &engine.handlers else {
                    let message =
                        "the Rule has a Handler but no Handler runtime is registered".to_owned();
                    return Decision {
                        response: error_response(StatusCode::NOT_IMPLEMENTED, &message),
                        rule_id,
                        outcome: "rule",
                        error: Some(message),
                    };
                };
                let request = HandlerRequest {
                    rule_id: rule.id.clone(),
                    host: origin.host.clone(),
                    scheme: if origin.https { "https" } else { "http" },
                    method: method.to_owned(),
                    path: path.to_owned(),
                    query: parts.uri.query().map(str::to_owned),
                    headers: parts.headers.clone(),
                    body: body.clone(),
                };
                return match runtime.invoke(handler, request).await {
                    Ok(response) => {
                        if let Some(delay) = response.delay {
                            tokio::time::sleep(delay).await;
                        }
                        Decision {
                            response,
                            rule_id,
                            outcome: "rule",
                            error: None,
                        }
                    }
                    Err(error) => Decision {
                        response: error_response(
                            StatusCode::BAD_GATEWAY,
                            &format!("Handler failed: {error}"),
                        ),
                        rule_id,
                        outcome: "rule",
                        error: Some(error.to_string()),
                    },
                };
            }
        }
    }

    match &host_entry.unmatched {
        UnmatchedPolicy::Fail { status } => {
            let status = status
                .and_then(|s| StatusCode::from_u16(s).ok())
                .unwrap_or(StatusCode::BAD_GATEWAY);
            let body = serde_json::to_vec_pretty(&json!({
                "error": "decoy: no Rule matched this request and the Unmatched Policy for this host is `fail`",
                "host": origin.host,
                "method": method,
                "path": path,
                "hint": "register a Rule with POST /rules on the control API, or change the host's `unmatched` policy",
            }))
            .unwrap_or_default();
            Decision {
                response: CompiledResponse {
                    status,
                    headers: vec![(
                        http::header::CONTENT_TYPE,
                        HeaderValue::from_static("application/json"),
                    )],
                    body: Bytes::from(body),
                    delay: None,
                },
                rule_id: None,
                outcome: "fail",
                error: None,
            }
        }
        UnmatchedPolicy::Default { response } => {
            let spec = response
                .as_ref()
                .map(|r| r.0.clone())
                .unwrap_or_else(|| ResponseSpec {
                    json: Some(json!({})),
                    ..Default::default()
                });
            match spec.compile() {
                Ok(response) => {
                    if let Some(delay) = response.delay {
                        tokio::time::sleep(delay).await;
                    }
                    Decision {
                        response,
                        rule_id: None,
                        outcome: "default",
                        error: None,
                    }
                }
                Err(error) => Decision {
                    response: error_response(StatusCode::INTERNAL_SERVER_ERROR, &error),
                    rule_id: None,
                    outcome: "default",
                    error: Some(error),
                },
            }
        }
        UnmatchedPolicy::Passthrough => {
            let path_and_query = parts.uri.path_and_query().map_or("/", |p| p.as_str());
            let target = Target {
                https: origin.https,
                host: &origin.host,
                port: origin.port,
                bypass_decoy: true,
            };
            let request = ForwardRequest {
                method: &parts.method,
                path_and_query,
                headers: &parts.headers,
                body: body.clone(),
            };
            match engine.upstream.forward(&target, request).await {
                Ok(real) => Decision {
                    response: CompiledResponse {
                        status: real.status,
                        headers: real
                            .headers
                            .iter()
                            .map(|(n, v)| (n.clone(), v.clone()))
                            .collect(),
                        body: real.body,
                        delay: None,
                    },
                    rule_id: None,
                    outcome: "passthrough",
                    error: None,
                },
                Err(error) => {
                    let message = format!(
                        "passthrough to {}:{} failed: {error:#}",
                        origin.host, origin.port
                    );
                    Decision {
                        response: error_response(StatusCode::BAD_GATEWAY, &message),
                        rule_id: None,
                        outcome: "passthrough",
                        error: Some(message),
                    }
                }
            }
        }
    }
}

/// A JSON error answered by Decoy itself.
pub fn error_response(status: StatusCode, message: &str) -> CompiledResponse {
    CompiledResponse {
        status,
        headers: vec![(
            http::header::CONTENT_TYPE,
            HeaderValue::from_static("application/json"),
        )],
        body: Bytes::from(
            serde_json::to_vec(&json!({ "error": format!("decoy: {message}") }))
                .unwrap_or_default(),
        ),
        delay: None,
    }
}
