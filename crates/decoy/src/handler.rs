//! The seam for Handlers (C3 Rule Host, C4 Embedded Mode).
//!
//! A Rule whose `handler` field is set carries an opaque JSON value. The core never looks inside
//! it: it passes the value and the buffered request to the registered [`HandlerRuntime`] and
//! sends back the response that comes out. Rule Host (stdio JSON-RPC to Node, Bun or Deno) and
//! Embedded Mode (QuickJS) each implement this trait and are registered with
//! [`crate::Decoy::start_with_handlers`]. Until one is registered, Rules with a `handler` are
//! refused with `501`.

use std::future::Future;
use std::pin::Pin;

use bytes::Bytes;
use http::HeaderMap;
use serde_json::Value;

use crate::model::CompiledResponse;

/// The request a Handler receives. It is buffered: Handlers see the whole body.
#[derive(Debug, Clone)]
pub struct HandlerRequest {
    pub rule_id: String,
    pub host: String,
    pub scheme: &'static str,
    pub method: String,
    pub path: String,
    pub query: Option<String>,
    pub headers: HeaderMap,
    pub body: Bytes,
}

#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub struct HandlerError(pub String);

pub type HandlerFuture<'a> =
    Pin<Box<dyn Future<Output = Result<CompiledResponse, HandlerError>> + Send + 'a>>;

pub trait HandlerRuntime: Send + Sync + 'static {
    /// Checks a Rule's `handler` value when the Rule is registered.
    fn validate(&self, handler: &Value) -> Result<(), String>;

    /// Runs the Handler for one request.
    fn invoke<'a>(&'a self, handler: &'a Value, request: HandlerRequest) -> HandlerFuture<'a>;
}
