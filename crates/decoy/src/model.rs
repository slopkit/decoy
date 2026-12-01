//! The data model of Intercepted Hosts, Rules and Unmatched Policies, as it appears in the
//! control API, plus the matching logic.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use base64::Engine as _;
use bytes::Bytes;
use http::{HeaderMap, HeaderName, HeaderValue, StatusCode};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// One value or a list of them.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(untagged)]
pub enum OneOrMany<T> {
    One(T),
    Many(Vec<T>),
}

impl<T: Clone> OneOrMany<T> {
    pub fn to_vec(&self) -> Vec<T> {
        match self {
            OneOrMany::One(one) => vec![one.clone()],
            OneOrMany::Many(many) => many.clone(),
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Responses
// ---------------------------------------------------------------------------------------------

/// A declarative response, as written by API clients.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResponseSpec {
    #[serde(default = "default_status")]
    pub status: u16,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub headers: BTreeMap<String, OneOrMany<String>>,
    /// Body as UTF-8 text. At most one of `body`, `body_base64` and `json`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body_base64: Option<String>,
    /// A JSON value, serialized as the body. Sets `content-type: application/json` unless given.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub json: Option<Value>,
    /// Wait this long before answering.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delay_ms: Option<u64>,
}

fn default_status() -> u16 {
    200
}

impl Default for ResponseSpec {
    fn default() -> Self {
        ResponseSpec {
            status: default_status(),
            headers: BTreeMap::new(),
            body: None,
            body_base64: None,
            json: None,
            delay_ms: None,
        }
    }
}

/// A [`ResponseSpec`] checked and ready to send.
#[derive(Debug, Clone)]
pub struct CompiledResponse {
    pub status: StatusCode,
    pub headers: Vec<(HeaderName, HeaderValue)>,
    pub body: Bytes,
    pub delay: Option<Duration>,
}

impl ResponseSpec {
    pub fn compile(&self) -> Result<CompiledResponse, String> {
        let status = StatusCode::from_u16(self.status)
            .map_err(|_| format!("invalid status {}", self.status))?;
        if status.is_informational() {
            return Err("status must not be 1xx".into());
        }
        let given = [
            self.body.is_some(),
            self.body_base64.is_some(),
            self.json.is_some(),
        ]
        .iter()
        .filter(|set| **set)
        .count();
        if given > 1 {
            return Err("give at most one of `body`, `body_base64` and `json`".into());
        }
        let mut headers = Vec::new();
        for (name, values) in &self.headers {
            let header_name = HeaderName::from_bytes(name.as_bytes())
                .map_err(|_| format!("invalid header name {name:?}"))?;
            for value in values.to_vec() {
                let header_value = HeaderValue::from_str(&value)
                    .map_err(|_| format!("invalid value for header {name:?}"))?;
                headers.push((header_name.clone(), header_value));
            }
        }
        let body = if let Some(text) = &self.body {
            Bytes::from(text.clone())
        } else if let Some(encoded) = &self.body_base64 {
            Bytes::from(
                base64::engine::general_purpose::STANDARD
                    .decode(encoded)
                    .map_err(|e| format!("`body_base64` is not valid base64: {e}"))?,
            )
        } else if let Some(json) = &self.json {
            if !headers
                .iter()
                .any(|(name, _)| name == http::header::CONTENT_TYPE)
            {
                headers.push((
                    http::header::CONTENT_TYPE,
                    HeaderValue::from_static("application/json"),
                ));
            }
            Bytes::from(serde_json::to_vec(json).map_err(|e| e.to_string())?)
        } else {
            Bytes::new()
        };
        Ok(CompiledResponse {
            status,
            headers,
            body,
            delay: self.delay_ms.map(Duration::from_millis),
        })
    }
}

// ---------------------------------------------------------------------------------------------
// Intercepted Hosts and Unmatched Policy
// ---------------------------------------------------------------------------------------------

/// What Decoy does with an intercepted request that no Rule matches.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "policy", rename_all = "snake_case", deny_unknown_fields)]
pub enum UnmatchedPolicy {
    /// Answer with an error that names the host and path. Default status 502.
    Fail {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        status: Option<u16>,
    },
    /// Forward the request to the real host.
    Passthrough,
    /// Answer with a canned response. Without `response`: 200 with `{}`.
    Default {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        response: Option<ResponseSpecEq>,
    },
}

/// [`ResponseSpec`] with equality, so policies can be compared. Compares the serialized form.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ResponseSpecEq(pub ResponseSpec);

impl PartialEq for ResponseSpecEq {
    fn eq(&self, other: &Self) -> bool {
        serde_json::to_value(&self.0).ok() == serde_json::to_value(&other.0).ok()
    }
}

impl Default for UnmatchedPolicy {
    fn default() -> Self {
        UnmatchedPolicy::Fail { status: None }
    }
}

impl UnmatchedPolicy {
    /// Accepts the shorthand strings `"fail"`, `"passthrough"` and `"default"`.
    pub fn parse_shorthand(name: &str) -> Option<Self> {
        match name {
            "fail" => Some(UnmatchedPolicy::Fail { status: None }),
            "passthrough" => Some(UnmatchedPolicy::Passthrough),
            "default" => Some(UnmatchedPolicy::Default { response: None }),
            _ => None,
        }
    }

    pub fn kind(&self) -> &'static str {
        match self {
            UnmatchedPolicy::Fail { .. } => "fail",
            UnmatchedPolicy::Passthrough => "passthrough",
            UnmatchedPolicy::Default { .. } => "default",
        }
    }

    pub fn validate(&self) -> Result<(), String> {
        match self {
            UnmatchedPolicy::Fail {
                status: Some(status),
            } => {
                let status = StatusCode::from_u16(*status)
                    .map_err(|_| format!("invalid status {status}"))?;
                if !(status.is_client_error() || status.is_server_error()) {
                    return Err("`fail` status must be 4xx or 5xx".into());
                }
                Ok(())
            }
            UnmatchedPolicy::Default {
                response: Some(response),
            } => response.0.compile().map(|_| ()),
            _ => Ok(()),
        }
    }
}

/// A host name Decoy takes over. `*.example.com` covers every name below `example.com`.
#[derive(Debug, Clone, Serialize)]
pub struct InterceptedHost {
    pub name: String,
    pub unmatched: UnmatchedPolicy,
}

/// Normalizes and checks a host name or `*.` wildcard pattern.
pub fn normalize_host(raw: &str) -> Result<String, String> {
    let host = raw.trim().trim_end_matches('.').to_ascii_lowercase();
    let body = host.strip_prefix("*.").unwrap_or(&host);
    if body.is_empty()
        || body.len() > 253
        || !body.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && label
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
                && !label.starts_with('-')
                && !label.ends_with('-')
        })
    {
        return Err(format!("{raw:?} is not a valid host name"));
    }
    if body.parse::<std::net::IpAddr>().is_ok()
        || body.chars().all(|c| c.is_ascii_digit() || c == '.')
    {
        return Err("IP addresses cannot be Intercepted Hosts".into());
    }
    Ok(host)
}

/// Does `pattern` (exact name or `*.suffix`) cover `host`? Both lowercase.
pub fn host_matches(pattern: &str, host: &str) -> bool {
    match pattern.strip_prefix("*.") {
        Some(suffix) => {
            host.len() > suffix.len() + 1
                && host.ends_with(suffix)
                && host[..host.len() - suffix.len()].ends_with('.')
        }
        None => pattern == host,
    }
}

// ---------------------------------------------------------------------------------------------
// Rules
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum PathMatch {
    Exact(String),
    Prefix(String),
    /// `*` matches within one path segment, `**` across segments, `?` one character.
    Glob(String),
}

impl PathMatch {
    pub fn matches(&self, path: &str) -> bool {
        match self {
            PathMatch::Exact(exact) => exact == path,
            PathMatch::Prefix(prefix) => path.starts_with(prefix.as_str()),
            PathMatch::Glob(glob) => glob_match(glob.as_bytes(), path.as_bytes()),
        }
    }
}

fn glob_match(pattern: &[u8], text: &[u8]) -> bool {
    match pattern.first() {
        None => text.is_empty(),
        Some(b'*') => {
            let double = pattern.get(1) == Some(&b'*');
            let rest = &pattern[if double { 2 } else { 1 }..];
            for skip in 0..=text.len() {
                if glob_match(rest, &text[skip..]) {
                    return true;
                }
                if skip < text.len() && !double && text[skip] == b'/' {
                    break;
                }
            }
            false
        }
        Some(b'?') => !text.is_empty() && text[0] != b'/' && glob_match(&pattern[1..], &text[1..]),
        Some(literal) => text.first() == Some(literal) && glob_match(&pattern[1..], &text[1..]),
    }
}

/// A condition on one request header. Names are case-insensitive. With neither `equals` nor
/// `contains`, the header only has to be present. With several values for a name, one match is
/// enough.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct HeaderMatch {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub equals: Option<String>,
    /// Substring match, e.g. on `baggage`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub contains: Option<String>,
}

impl HeaderMatch {
    fn matches(&self, headers: &HeaderMap) -> bool {
        let Ok(name) = HeaderName::from_bytes(self.name.as_bytes()) else {
            return false;
        };
        let mut values = headers.get_all(&name).iter().peekable();
        if values.peek().is_none() {
            return false;
        }
        values.any(|value| {
            let value = String::from_utf8_lossy(value.as_bytes());
            self.equals
                .as_ref()
                .is_none_or(|equals| value == equals.as_str())
                && self
                    .contains
                    .as_ref()
                    .is_none_or(|part| value.contains(part.as_str()))
        })
    }
}

/// What the client sends when registering a Rule.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RuleSpec {
    /// Free text to group Rules, e.g. a Scenario id. Rules can be deleted in bulk by label.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// An Intercepted Host name. Without it the Rule applies to every Intercepted Host.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub method: Option<OneOrMany<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<PathMatch>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub headers: Vec<HeaderMatch>,
    /// Higher first. Among equal priorities the newest Rule wins.
    #[serde(default)]
    pub priority: i32,
    /// A declarative response.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub respond: Option<ResponseSpec>,
    /// Reserved for Handlers (C3). Opaque to the core; see `handler.rs`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handler: Option<Value>,
}

/// The behavior of a Rule once it matches.
#[derive(Debug, Clone)]
pub enum RuleAction {
    Respond(CompiledResponse),
    /// Handed to the registered [`crate::handler::HandlerRuntime`].
    Handler(Value),
}

/// A registered Rule.
#[derive(Debug)]
pub struct Rule {
    pub id: String,
    pub seq: u64,
    pub created_at_ms: i64,
    pub spec: RuleSpec,
    pub action: RuleAction,
    pub hits: AtomicU64,
    methods: Vec<String>,
}

impl Rule {
    pub fn new(seq: u64, created_at_ms: i64, mut spec: RuleSpec) -> Result<Self, String> {
        if let Some(host) = &spec.host {
            spec.host = Some(normalize_host(host)?);
        }
        if spec.respond.is_some() == spec.handler.is_some() {
            return Err("give exactly one of `respond` and `handler`".into());
        }
        let action = match (&spec.respond, &spec.handler) {
            (Some(respond), _) => RuleAction::Respond(respond.compile()?),
            (_, Some(handler)) => RuleAction::Handler(handler.clone()),
            _ => unreachable!(),
        };
        let methods: Vec<String> = spec
            .method
            .as_ref()
            .map(|m| {
                m.to_vec()
                    .into_iter()
                    .map(|m| m.to_ascii_uppercase())
                    .collect()
            })
            .unwrap_or_default();
        for method in &methods {
            if method.is_empty() || !method.bytes().all(|b| b.is_ascii_alphabetic()) {
                return Err(format!("invalid method {method:?}"));
            }
        }
        for header in &spec.headers {
            HeaderName::from_bytes(header.name.as_bytes())
                .map_err(|_| format!("invalid header name {:?}", header.name))?;
        }
        if let Some(PathMatch::Exact(p) | PathMatch::Prefix(p)) = &spec.path
            && !p.starts_with('/')
        {
            return Err("`path` must start with /".into());
        }
        if let Some(PathMatch::Glob(p)) = &spec.path
            && !p.starts_with('/')
            && !p.starts_with('*')
        {
            return Err("`path` glob must start with / or *".into());
        }
        Ok(Rule {
            id: format!("r{seq}"),
            seq,
            created_at_ms,
            spec,
            action,
            hits: AtomicU64::new(0),
            methods,
        })
    }

    pub fn matches(&self, host: &str, method: &str, path: &str, headers: &HeaderMap) -> bool {
        self.spec
            .host
            .as_deref()
            .is_none_or(|pattern| host_matches(pattern, host))
            && (self.methods.is_empty() || self.methods.iter().any(|m| m == method))
            && self.spec.path.as_ref().is_none_or(|p| p.matches(path))
            && self.spec.headers.iter().all(|h| h.matches(headers))
    }

    pub fn hit(&self) {
        self.hits.fetch_add(1, Ordering::Relaxed);
    }

    /// JSON as returned by the API.
    pub fn view(&self) -> Value {
        let mut value = serde_json::to_value(&self.spec).unwrap_or(Value::Null);
        if let Value::Object(map) = &mut value {
            map.insert("id".into(), self.id.clone().into());
            map.insert(
                "created_at".into(),
                crate::journal::rfc3339(self.created_at_ms).into(),
            );
            map.insert("hits".into(), self.hits.load(Ordering::Relaxed).into());
        }
        value
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn globs() {
        let g = |p: &str, t: &str| PathMatch::Glob(p.into()).matches(t);
        assert!(g("/v1/*", "/v1/charges"));
        assert!(!g("/v1/*", "/v1/charges/ch_1"));
        assert!(g("/v1/**", "/v1/charges/ch_1"));
        assert!(g("/v1/charges/*/refund", "/v1/charges/ch_1/refund"));
        assert!(g("/v?/x", "/v1/x"));
        assert!(g("**/refund", "/a/b/refund"));
        assert!(!g("/v1/x", "/v1/xy"));
    }

    #[test]
    fn hosts() {
        assert!(host_matches("api.stripe.com", "api.stripe.com"));
        assert!(host_matches("*.stripe.com", "api.stripe.com"));
        assert!(host_matches("*.stripe.com", "a.b.stripe.com"));
        assert!(!host_matches("*.stripe.com", "stripe.com"));
        assert!(!host_matches("*.stripe.com", "evilstripe.com"));
        assert_eq!(normalize_host("API.Stripe.com.").unwrap(), "api.stripe.com");
        assert!(normalize_host("1.2.3.4").is_err());
        assert!(normalize_host("bad host").is_err());
    }
}
