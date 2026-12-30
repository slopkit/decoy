//! The control API: JSON over HTTP on a separate, localhost-only port. See `docs/api.md`.

use std::net::SocketAddr;
use std::sync::Arc;

use axum::Router;
use axum::body::Bytes;
use axum::extract::{Path, RawQuery, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use crate::ca::DecoyCa;
use crate::handler::HandlerRuntime;
use crate::journal::{CallFilter, CallRecord, parse_time};
use crate::model::{RuleSpec, UnmatchedPolicy};
use crate::state::{SharedState, StateError};

/// What the control API reports about this instance.
#[derive(Debug, Clone, Default, serde::Serialize)]
pub struct Listeners {
    pub control: Option<SocketAddr>,
    pub dns_udp: Option<SocketAddr>,
    pub dns_tcp: Option<SocketAddr>,
    pub proxy: Option<SocketAddr>,
    pub tls: Option<SocketAddr>,
    pub http: Option<SocketAddr>,
}

pub struct ControlCtx {
    pub state: SharedState,
    pub ca: Arc<DecoyCa>,
    pub handlers: Option<Arc<dyn HandlerRuntime>>,
    pub listeners: Listeners,
}

struct ApiError(StatusCode, String);

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (self.0, axum::Json(json!({ "error": self.1 }))).into_response()
    }
}

impl From<StateError> for ApiError {
    fn from(error: StateError) -> Self {
        let status = match &error {
            StateError::Invalid(_) => StatusCode::UNPROCESSABLE_ENTITY,
            StateError::UnknownHost(_) => StatusCode::UNPROCESSABLE_ENTITY,
            StateError::NotFound(_) => StatusCode::NOT_FOUND,
        };
        ApiError(status, error.to_string())
    }
}

type ApiResult<T = Response> = Result<T, ApiError>;

fn json_response(status: StatusCode, value: Value) -> Response {
    (status, axum::Json(value)).into_response()
}

fn parse_body<T: DeserializeOwned>(bytes: &Bytes) -> ApiResult<T> {
    serde_json::from_slice(bytes).map_err(|e| {
        ApiError(
            StatusCode::UNPROCESSABLE_ENTITY,
            format!("invalid JSON body: {e}"),
        )
    })
}

pub async fn serve(
    listener: tokio::net::TcpListener,
    ctx: Arc<ControlCtx>,
    cancel: CancellationToken,
) {
    let app = Router::new()
        .route("/health", get(health))
        .route("/info", get(info))
        .route("/ca", get(ca_pem))
        .route("/ca.pem", get(ca_pem))
        .route("/hosts", get(list_hosts).post(add_host))
        .route(
            "/hosts/{name}",
            get(get_host).put(put_host).delete(delete_host),
        )
        .route(
            "/rules",
            get(list_rules).post(add_rule).delete(delete_rules),
        )
        .route("/rules/{id}", get(get_rule).delete(delete_rule))
        .route("/calls", get(list_calls).delete(delete_calls))
        .route("/calls/{id}", get(get_call))
        .route("/reset", axum::routing::post(reset))
        .fallback(|| async {
            ApiError(
                StatusCode::NOT_FOUND,
                "no such endpoint; see docs/api.md".into(),
            )
        })
        .with_state(ctx);
    let result = axum::serve(listener, app)
        .with_graceful_shutdown(async move { cancel.cancelled().await })
        .await;
    if let Err(error) = result {
        tracing::error!(%error, "control API stopped");
    }
}

type Ctx = State<Arc<ControlCtx>>;

async fn health() -> Response {
    json_response(StatusCode::OK, json!({ "status": "ok" }))
}

async fn info(State(ctx): Ctx) -> Response {
    json_response(
        StatusCode::OK,
        json!({ "version": env!("CARGO_PKG_VERSION"), "listeners": ctx.listeners }),
    )
}

async fn ca_pem(State(ctx): Ctx) -> Response {
    (
        [(header::CONTENT_TYPE, "application/x-pem-file")],
        ctx.ca.cert_pem().to_owned(),
    )
        .into_response()
}

// ---- hosts ----

#[derive(Deserialize)]
#[serde(untagged)]
enum UnmatchedInput {
    Shorthand(String),
    Full(UnmatchedPolicy),
}

impl UnmatchedInput {
    fn into_policy(self) -> ApiResult<UnmatchedPolicy> {
        match self {
            UnmatchedInput::Full(policy) => Ok(policy),
            UnmatchedInput::Shorthand(name) => {
                UnmatchedPolicy::parse_shorthand(&name).ok_or_else(|| {
                    ApiError(
                        StatusCode::UNPROCESSABLE_ENTITY,
                        format!(
                            "unknown unmatched policy {name:?}; use fail, passthrough or default"
                        ),
                    )
                })
            }
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct HostBody {
    name: String,
    #[serde(default)]
    unmatched: Option<UnmatchedInput>,
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct HostUpdate {
    #[serde(default)]
    unmatched: Option<UnmatchedInput>,
}

async fn list_hosts(State(ctx): Ctx) -> Response {
    json_response(StatusCode::OK, json!({ "hosts": ctx.state.hosts() }))
}

async fn add_host(State(ctx): Ctx, body: Bytes) -> ApiResult {
    let body: HostBody = parse_body(&body)?;
    let policy = body
        .unmatched
        .map(UnmatchedInput::into_policy)
        .transpose()?
        .unwrap_or_default();
    let (host, created) = ctx.state.put_host(&body.name, policy)?;
    Ok(json_response(
        if created {
            StatusCode::CREATED
        } else {
            StatusCode::OK
        },
        json!(host),
    ))
}

async fn get_host(State(ctx): Ctx, Path(name): Path<String>) -> ApiResult {
    ctx.state
        .host(&name)
        .map(|h| json_response(StatusCode::OK, json!(h)))
        .ok_or_else(|| {
            ApiError(
                StatusCode::NOT_FOUND,
                format!("host {name:?} is not intercepted"),
            )
        })
}

async fn put_host(State(ctx): Ctx, Path(name): Path<String>, body: Bytes) -> ApiResult {
    let update: HostUpdate = if body.is_empty() {
        HostUpdate::default()
    } else {
        parse_body(&body)?
    };
    let policy = update
        .unmatched
        .map(UnmatchedInput::into_policy)
        .transpose()?
        .unwrap_or_default();
    let (host, created) = ctx.state.put_host(&name, policy)?;
    Ok(json_response(
        if created {
            StatusCode::CREATED
        } else {
            StatusCode::OK
        },
        json!(host),
    ))
}

async fn delete_host(State(ctx): Ctx, Path(name): Path<String>) -> ApiResult {
    let rules_removed = ctx.state.remove_host(&name)?;
    Ok(json_response(
        StatusCode::OK,
        json!({ "removed": name, "rules_removed": rules_removed }),
    ))
}

// ---- rules ----

fn query_pairs(raw: &Option<String>) -> Vec<(String, String)> {
    raw.as_deref()
        .map(|q| form_urlencoded::parse(q.as_bytes()).into_owned().collect())
        .unwrap_or_default()
}

fn check_handler(ctx: &ControlCtx, spec: &RuleSpec) -> ApiResult<()> {
    let Some(handler) = &spec.handler else {
        return Ok(());
    };
    match &ctx.handlers {
        None => Err(ApiError(
            StatusCode::NOT_IMPLEMENTED,
            "Handlers are not available in this build: no Handler runtime is registered".into(),
        )),
        Some(runtime) => runtime
            .validate(handler)
            .map_err(|e| ApiError(StatusCode::UNPROCESSABLE_ENTITY, e)),
    }
}

async fn add_rule(State(ctx): Ctx, body: Bytes) -> ApiResult {
    let value: Value = parse_body(&body)?;
    if let Value::Array(items) = value {
        // Bulk create is all or nothing, so every item is read before any is added.
        let specs = items
            .into_iter()
            .map(serde_json::from_value)
            .collect::<Result<Vec<RuleSpec>, _>>()
            .map_err(|e| {
                ApiError(
                    StatusCode::UNPROCESSABLE_ENTITY,
                    format!("invalid rule: {e}"),
                )
            })?;
        let mut created = Vec::new();
        for spec in specs {
            let added = check_handler(&ctx, &spec)
                .and_then(|_| ctx.state.add_rule(spec).map_err(Into::into));
            match added {
                Ok(rule) => created.push(rule),
                Err(error) => {
                    for rule in &created {
                        ctx.state.remove_rule(&rule.id);
                    }
                    return Err(error);
                }
            }
        }
        let views: Vec<Value> = created.iter().map(|r| r.view()).collect();
        return Ok(json_response(
            StatusCode::CREATED,
            json!({ "rules": views }),
        ));
    }
    let spec: RuleSpec = serde_json::from_value(value).map_err(|e| {
        ApiError(
            StatusCode::UNPROCESSABLE_ENTITY,
            format!("invalid rule: {e}"),
        )
    })?;
    check_handler(&ctx, &spec)?;
    let rule = ctx.state.add_rule(spec)?;
    Ok(json_response(StatusCode::CREATED, rule.view()))
}

async fn list_rules(State(ctx): Ctx, RawQuery(raw): RawQuery) -> Response {
    let pairs = query_pairs(&raw);
    let find = |key: &str| pairs.iter().find(|(k, _)| k == key).map(|(_, v)| v.clone());
    let host = find("host").map(|h| h.to_ascii_lowercase());
    let rules: Vec<Value> = ctx
        .state
        .rules(find("label").as_deref(), host.as_deref())
        .iter()
        .map(|r| r.view())
        .collect();
    json_response(StatusCode::OK, json!({ "rules": rules }))
}

async fn get_rule(State(ctx): Ctx, Path(id): Path<String>) -> ApiResult {
    ctx.state
        .rule(&id)
        .map(|r| json_response(StatusCode::OK, r.view()))
        .ok_or_else(|| ApiError(StatusCode::NOT_FOUND, format!("no rule {id:?}")))
}

async fn delete_rule(State(ctx): Ctx, Path(id): Path<String>) -> ApiResult {
    if ctx.state.remove_rule(&id) {
        Ok(json_response(StatusCode::OK, json!({ "removed": id })))
    } else {
        Err(ApiError(StatusCode::NOT_FOUND, format!("no rule {id:?}")))
    }
}

/// Bulk delete: `?label=…` and/or `?host=…`. Without a filter you must pass `all=true`.
async fn delete_rules(State(ctx): Ctx, RawQuery(raw): RawQuery) -> ApiResult {
    let pairs = query_pairs(&raw);
    let find = |key: &str| pairs.iter().find(|(k, _)| k == key).map(|(_, v)| v.clone());
    let (label, host) = (find("label"), find("host").map(|h| h.to_ascii_lowercase()));
    if label.is_none() && host.is_none() && find("all").as_deref() != Some("true") {
        return Err(ApiError(
            StatusCode::BAD_REQUEST,
            "give `label` and/or `host` to choose Rules, or `all=true` to delete every Rule".into(),
        ));
    }
    let removed = ctx.state.remove_rules(label.as_deref(), host.as_deref());
    Ok(json_response(StatusCode::OK, json!({ "removed": removed })))
}

// ---- calls ----

fn call_filter(pairs: &[(String, String)]) -> ApiResult<CallFilter> {
    let bad = |what: &str, value: &str| {
        ApiError(
            StatusCode::BAD_REQUEST,
            format!("invalid {what}: {value:?}"),
        )
    };
    let mut filter = CallFilter::default();
    for (key, value) in pairs {
        match key.as_str() {
            "host" => filter.host = Some(value.clone()),
            "method" => filter.method = Some(value.clone()),
            "path" => filter.path = Some(value.clone()),
            "path_prefix" => filter.path_prefix = Some(value.clone()),
            "rule" => filter.rule_id = Some(value.clone()),
            "outcome" => filter.outcome = Some(value.clone()),
            "header" => {
                let (name, part) = value.split_once(':').unwrap_or((value.as_str(), ""));
                filter
                    .headers
                    .push((name.trim().to_owned(), part.trim().to_owned()));
            }
            "since" => {
                filter.since_ms = Some(parse_time(value).ok_or_else(|| bad("`since`", value))?)
            }
            "after" => {
                filter.after_seq = Some(
                    value
                        .trim_start_matches('c')
                        .parse()
                        .map_err(|_| bad("`after`", value))?,
                )
            }
            _ => {}
        }
    }
    Ok(filter)
}

fn call_view(call: &CallRecord, bodies: bool) -> Value {
    let mut value = serde_json::to_value(call).unwrap_or(Value::Null);
    if !bodies {
        for side in ["request", "response"] {
            if let Some(Value::Object(map)) = value.get_mut(side) {
                map.retain(|k, _| !k.starts_with("body"));
            }
        }
    }
    value
}

async fn list_calls(State(ctx): Ctx, RawQuery(raw): RawQuery) -> ApiResult {
    let pairs = query_pairs(&raw);
    let filter = call_filter(&pairs)?;
    let find = |key: &str| {
        pairs
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
    };
    let limit = match find("limit") {
        Some(v) => v
            .parse()
            .map_err(|_| ApiError(StatusCode::BAD_REQUEST, format!("invalid `limit`: {v:?}")))?,
        None => 1000,
    };
    let bodies = find("bodies") != Some("false");
    let calls = ctx.state.journal.query(&filter, Some(limit));
    let views: Vec<Value> = calls.iter().map(|c| call_view(c, bodies)).collect();
    Ok(json_response(
        StatusCode::OK,
        json!({ "count": views.len(), "calls": views }),
    ))
}

async fn get_call(State(ctx): Ctx, Path(id): Path<String>) -> ApiResult {
    let seq: u64 = id
        .trim_start_matches('c')
        .parse()
        .map_err(|_| ApiError(StatusCode::BAD_REQUEST, format!("invalid call id {id:?}")))?;
    ctx.state
        .journal
        .get(seq)
        .map(|c| json_response(StatusCode::OK, call_view(&c, true)))
        .ok_or_else(|| ApiError(StatusCode::NOT_FOUND, format!("no call {id:?}")))
}

/// Clears the Call Journal, or only the calls matching the same filters as `GET /calls`.
async fn delete_calls(State(ctx): Ctx, RawQuery(raw): RawQuery) -> ApiResult {
    let filter = call_filter(&query_pairs(&raw))?;
    let removed = ctx.state.journal.clear(&filter);
    Ok(json_response(StatusCode::OK, json!({ "removed": removed })))
}

/// Deletes every Rule and clears the Call Journal. Intercepted Hosts stay.
async fn reset(State(ctx): Ctx) -> Response {
    let rules = ctx.state.remove_rules(None, None);
    let calls = ctx.state.journal.clear(&CallFilter::default());
    json_response(
        StatusCode::OK,
        json!({ "rules_removed": rules, "calls_removed": calls }),
    )
}
