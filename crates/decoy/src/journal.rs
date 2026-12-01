//! The Call Journal: every intercepted request and the response Decoy gave.

use std::collections::{BTreeMap, VecDeque};
use std::sync::Mutex;

use base64::Engine as _;
use bytes::Bytes;
use http::HeaderMap;
use serde::Serialize;
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

pub fn now_ms() -> i64 {
    (OffsetDateTime::now_utc().unix_timestamp_nanos() / 1_000_000) as i64
}

pub fn rfc3339(ms: i64) -> String {
    OffsetDateTime::from_unix_timestamp_nanos(ms as i128 * 1_000_000)
        .ok()
        .and_then(|t| t.format(&Rfc3339).ok())
        .unwrap_or_default()
}

/// Parses an RFC 3339 timestamp, or integer Unix milliseconds.
pub fn parse_time(text: &str) -> Option<i64> {
    if let Ok(ms) = text.parse::<i64>() {
        return Some(ms);
    }
    OffsetDateTime::parse(text, &Rfc3339)
        .ok()
        .map(|t| (t.unix_timestamp_nanos() / 1_000_000) as i64)
}

/// A body as shown in the API: text when it is UTF-8, base64 otherwise.
#[derive(Debug, Clone, Serialize, Default)]
pub struct BodyView {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub body: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub body_base64: Option<String>,
    pub body_size: usize,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub body_truncated: bool,
}

impl BodyView {
    pub fn new(bytes: &Bytes, limit: usize) -> Self {
        let shown = &bytes[..bytes.len().min(limit)];
        let truncated = shown.len() < bytes.len();
        let (body, body_base64) = match std::str::from_utf8(shown) {
            Ok(text) if !text.is_empty() => (Some(text.to_owned()), None),
            Ok(_) => (None, None),
            // A cut in the middle of a character still counts as text.
            Err(e) if truncated && e.error_len().is_none() => (
                Some(String::from_utf8_lossy(&shown[..e.valid_up_to()]).into_owned()),
                None,
            ),
            Err(_) => (
                None,
                Some(base64::engine::general_purpose::STANDARD.encode(shown)),
            ),
        };
        BodyView {
            body,
            body_base64,
            body_size: bytes.len(),
            body_truncated: truncated,
        }
    }
}

/// Header names are lowercased; repeated headers are joined with `, `.
pub fn headers_view(headers: &HeaderMap) -> BTreeMap<String, String> {
    let mut out: BTreeMap<String, String> = BTreeMap::new();
    for (name, value) in headers {
        let value = String::from_utf8_lossy(value.as_bytes());
        out.entry(name.as_str().to_owned())
            .and_modify(|existing| {
                existing.push_str(", ");
                existing.push_str(&value);
            })
            .or_insert_with(|| value.into_owned());
    }
    out
}

#[derive(Debug, Clone, Serialize)]
pub struct RequestRecord {
    pub headers: BTreeMap<String, String>,
    #[serde(flatten)]
    pub body: BodyView,
}

#[derive(Debug, Clone, Serialize)]
pub struct ResponseRecord {
    pub status: u16,
    pub headers: BTreeMap<String, String>,
    #[serde(flatten)]
    pub body: BodyView,
}

/// One intercepted request and the response Decoy gave.
#[derive(Debug, Clone, Serialize)]
pub struct CallRecord {
    pub id: String,
    pub seq: u64,
    pub time: String,
    #[serde(skip)]
    pub time_ms: i64,
    /// `proxy` for explicit proxy traffic (CONNECT or absolute-form), `transparent` for traffic
    /// that reached Decoy through its DNS answer.
    pub mode: &'static str,
    pub scheme: &'static str,
    pub host: String,
    pub method: String,
    /// Path without the query.
    pub path: String,
    pub query: Option<String>,
    pub request: RequestRecord,
    pub response: ResponseRecord,
    /// The id of the Rule that answered, when one did.
    pub rule_id: Option<String>,
    /// `rule`, or the Unmatched Policy applied: `fail`, `passthrough`, `default`.
    pub outcome: &'static str,
    pub duration_ms: u64,
    /// Set when a passthrough or Handler failed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Default, Clone)]
pub struct CallFilter {
    pub host: Option<String>,
    pub method: Option<String>,
    pub path: Option<String>,
    pub path_prefix: Option<String>,
    pub rule_id: Option<String>,
    pub outcome: Option<String>,
    /// `(name, substring)`; all must match. An empty substring only requires the header.
    pub headers: Vec<(String, String)>,
    pub since_ms: Option<i64>,
    pub after_seq: Option<u64>,
}

impl CallFilter {
    pub fn matches(&self, call: &CallRecord) -> bool {
        self.host
            .as_ref()
            .is_none_or(|h| h.eq_ignore_ascii_case(&call.host))
            && self
                .method
                .as_ref()
                .is_none_or(|m| m.eq_ignore_ascii_case(&call.method))
            && self.path.as_ref().is_none_or(|p| *p == call.path)
            && self
                .path_prefix
                .as_ref()
                .is_none_or(|p| call.path.starts_with(p.as_str()))
            && self
                .rule_id
                .as_ref()
                .is_none_or(|r| call.rule_id.as_deref() == Some(r.as_str()))
            && self.outcome.as_ref().is_none_or(|o| *o == call.outcome)
            && self.since_ms.is_none_or(|since| call.time_ms >= since)
            && self.after_seq.is_none_or(|after| call.seq > after)
            && self.headers.iter().all(|(name, part)| {
                call.request
                    .headers
                    .get(&name.to_ascii_lowercase())
                    .is_some_and(|value| value.contains(part.as_str()))
            })
    }
}

pub struct Journal {
    inner: Mutex<Inner>,
}

struct Inner {
    calls: VecDeque<CallRecord>,
    next_seq: u64,
    capacity: usize,
}

impl Journal {
    pub fn new(capacity: usize) -> Self {
        Journal {
            inner: Mutex::new(Inner {
                calls: VecDeque::new(),
                next_seq: 1,
                capacity: capacity.max(1),
            }),
        }
    }

    /// Allocates the next sequence number. Calls are numbered when they start so ids follow
    /// arrival order, not completion order.
    pub fn next_seq(&self) -> u64 {
        let mut inner = self.inner.lock().unwrap();
        let seq = inner.next_seq;
        inner.next_seq += 1;
        seq
    }

    pub fn push(&self, call: CallRecord) {
        let mut inner = self.inner.lock().unwrap();
        // Insert in seq order: slow calls finish after faster, later ones.
        let at = inner
            .calls
            .iter()
            .rposition(|c| c.seq < call.seq)
            .map_or(0, |i| i + 1);
        inner.calls.insert(at, call);
        while inner.calls.len() > inner.capacity {
            inner.calls.pop_front();
        }
    }

    pub fn query(&self, filter: &CallFilter, limit: Option<usize>) -> Vec<CallRecord> {
        let inner = self.inner.lock().unwrap();
        let mut matching: Vec<CallRecord> = inner
            .calls
            .iter()
            .filter(|c| filter.matches(c))
            .cloned()
            .collect();
        if let Some(limit) = limit
            && matching.len() > limit
        {
            matching.drain(..matching.len() - limit);
        }
        matching
    }

    pub fn get(&self, seq: u64) -> Option<CallRecord> {
        self.inner
            .lock()
            .unwrap()
            .calls
            .iter()
            .find(|c| c.seq == seq)
            .cloned()
    }

    /// Removes the calls that match, returning how many went.
    pub fn clear(&self, filter: &CallFilter) -> usize {
        let mut inner = self.inner.lock().unwrap();
        let before = inner.calls.len();
        inner.calls.retain(|c| !filter.matches(c));
        before - inner.calls.len()
    }
}
