//! Embedded Mode (C4): placeholder until the QuickJS runtime lands.
use std::path::Path;

use serde_json::Value;

use crate::handler::{HandlerError, HandlerRequest};
use crate::model::CompiledResponse;

#[derive(Default)]
pub struct Embedded;

impl Embedded {
    pub fn check(&self, _module: &Path) -> Result<(), String> {
        Err("Embedded Mode is not built yet".into())
    }
    pub async fn invoke(
        &self,
        _module: &Path,
        _env: Option<&Value>,
        _request: HandlerRequest,
    ) -> Result<CompiledResponse, HandlerError> {
        Err(HandlerError("Embedded Mode is not built yet".into()))
    }
}
