//! The Handler runtime Decoy ships: Rule Host (C3) and Embedded Mode (C4) behind one
//! [`HandlerRuntime`]. A Rule's `handler` value is
//! `{"module": "path/to/handler.ts", "env": {...}, "mode": "host" | "embedded"}`; `mode`
//! defaults to the runtime's default mode.

use std::path::PathBuf;
use std::str::FromStr;

use serde::Deserialize;
use serde_json::Value;

use crate::embedded::Embedded;
use crate::handler::{HandlerError, HandlerFuture, HandlerRequest, HandlerRuntime};
use crate::rule_host::RuleHost;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    /// Run in the Rule Host (an external JavaScript runtime, npm imports work).
    Host,
    /// Run inside Decoy (Embedded Mode: QuickJS, no imports).
    Embedded,
}

impl FromStr for Mode {
    type Err = String;
    fn from_str(s: &str) -> Result<Mode, String> {
        match s {
            "host" => Ok(Mode::Host),
            "embedded" => Ok(Mode::Embedded),
            _ => Err("mode must be `host` or `embedded`".into()),
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Spec {
    module: PathBuf,
    #[serde(default)]
    env: Option<Value>,
    #[serde(default)]
    mode: Option<Mode>,
}

pub struct Handlers {
    pub host: RuleHost,
    pub embedded: Embedded,
    pub default_mode: Mode,
}

impl Handlers {
    fn spec(&self, handler: &Value) -> Result<(Spec, Mode), String> {
        let spec: Spec = serde_json::from_value(handler.clone()).map_err(|e| {
            format!("a Handler is {{\"module\": \"path\", \"env\"?: {{…}}, \"mode\"?: \"host\"|\"embedded\"}}: {e}")
        })?;
        if let Some(env) = &spec.env
            && !env.is_object()
            && !env.is_null()
        {
            return Err("`env` must be an object".into());
        }
        let mode = spec.mode.unwrap_or(self.default_mode);
        Ok((spec, mode))
    }
}

impl HandlerRuntime for Handlers {
    fn validate(&self, handler: &Value) -> Result<(), String> {
        let (spec, mode) = self.spec(handler)?;
        if !spec.module.is_file() {
            return Err(format!(
                "Handler module {} does not exist (relative paths are resolved from Decoy's working directory)",
                spec.module.display()
            ));
        }
        if mode == Mode::Embedded {
            // Compile now so a bad Handler is refused when the Rule is registered.
            self.embedded.check(&spec.module)?;
        }
        Ok(())
    }

    fn invoke<'a>(&'a self, handler: &'a Value, request: HandlerRequest) -> HandlerFuture<'a> {
        Box::pin(async move {
            let (spec, mode) = self.spec(handler).map_err(HandlerError)?;
            match mode {
                Mode::Host => {
                    self.host
                        .invoke(&spec.module.to_string_lossy(), spec.env.as_ref(), request)
                        .await
                }
                Mode::Embedded => {
                    self.embedded
                        .invoke(&spec.module, spec.env.as_ref(), request)
                        .await
                }
            }
        })
    }
}
