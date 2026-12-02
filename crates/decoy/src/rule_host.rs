//! Rule Host (C3): Handlers run in a JavaScript runtime that Decoy starts and talks to over
//! stdio JSON-RPC. See `docs/rule-host-protocol.md`. The host script ships inside the binary and
//! is written to the state directory on first use, so only the runtime command is configured.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as B64;
use http::{HeaderName, HeaderValue, StatusCode};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, Command};
use tokio::sync::{Mutex, oneshot};

use crate::handler::{HandlerError, HandlerRequest};
use crate::model::CompiledResponse;

pub const PROTOCOL_VERSION: &str = "0.1";
const HOST_SCRIPT: &str = include_str!("../../../packages/decoy/host.mjs");

type Pending = Arc<std::sync::Mutex<HashMap<u64, oneshot::Sender<Result<Value, String>>>>>;

struct Conn {
    stdin: Mutex<ChildStdin>,
    pending: Pending,
    next: AtomicU64,
    alive: Arc<AtomicBool>,
    _child: Child,
}

pub struct RuleHost {
    /// The runtime command, e.g. `["node"]`, `["bun"]`, `["deno", "run", "-A"]`.
    runtime: Vec<String>,
    script_dir: PathBuf,
    timeout: Duration,
    conn: Mutex<Option<Arc<Conn>>>,
}

impl RuleHost {
    pub fn new(runtime: Vec<String>, state_dir: &Path) -> RuleHost {
        RuleHost {
            runtime,
            script_dir: state_dir.to_owned(),
            timeout: Duration::from_secs(30),
            conn: Mutex::new(None),
        }
    }

    async fn connect(&self) -> Result<Arc<Conn>, String> {
        let mut slot = self.conn.lock().await;
        if let Some(conn) = slot.as_ref().filter(|c| c.alive.load(Ordering::SeqCst)) {
            return Ok(conn.clone());
        }
        let (program, args) = self
            .runtime
            .split_first()
            .ok_or("the Rule Host runtime command is empty")?;
        std::fs::create_dir_all(&self.script_dir).map_err(|e| e.to_string())?;
        // One file per protocol version and content, so different Decoy versions do not clash.
        let script = self.script_dir.join("rule-host.mjs");
        if std::fs::read_to_string(&script).ok().as_deref() != Some(HOST_SCRIPT) {
            std::fs::write(&script, HOST_SCRIPT).map_err(|e| e.to_string())?;
        }
        let mut child = Command::new(program)
            .args(args)
            .arg(&script)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .kill_on_drop(true)
            .spawn()
            .map_err(|e| format!("starting Rule Host `{}`: {e}", self.runtime.join(" ")))?;
        let stdin = child.stdin.take().unwrap();
        let stdout = child.stdout.take().unwrap();
        let pending: Pending = Default::default();
        let alive = Arc::new(AtomicBool::new(true));
        {
            let (pending, alive) = (pending.clone(), alive.clone());
            tokio::spawn(async move {
                let mut lines = BufReader::new(stdout).lines();
                while let Ok(Some(line)) = lines.next_line().await {
                    let Ok(message) = serde_json::from_str::<Value>(&line) else {
                        continue;
                    };
                    let Some(id) = message.get("id").and_then(Value::as_u64) else {
                        continue;
                    };
                    let outcome = match message.get("error") {
                        Some(error) => Err(error
                            .get("message")
                            .and_then(Value::as_str)
                            .unwrap_or("unknown error")
                            .to_owned()),
                        None => Ok(message.get("result").cloned().unwrap_or(Value::Null)),
                    };
                    if let Some(tx) = pending.lock().unwrap().remove(&id) {
                        let _ = tx.send(outcome);
                    }
                }
                alive.store(false, Ordering::SeqCst);
                for (_, tx) in pending.lock().unwrap().drain() {
                    let _ = tx.send(Err("the Rule Host exited".into()));
                }
            });
        }
        let conn = Arc::new(Conn {
            stdin: Mutex::new(stdin),
            pending,
            next: AtomicU64::new(1),
            alive,
            _child: child,
        });
        let hello = self
            .request(
                &conn,
                "initialize",
                json!({ "protocolVersion": PROTOCOL_VERSION }),
            )
            .await?;
        tracing::info!(
            "Rule Host started: {}",
            hello["runtime"].as_str().unwrap_or("unknown runtime")
        );
        *slot = Some(conn.clone());
        Ok(conn)
    }

    async fn request(&self, conn: &Conn, method: &str, params: Value) -> Result<Value, String> {
        let id = conn.next.fetch_add(1, Ordering::SeqCst);
        let (tx, rx) = oneshot::channel();
        conn.pending.lock().unwrap().insert(id, tx);
        let mut line = json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params })
            .to_string();
        line.push('\n');
        {
            let mut stdin = conn.stdin.lock().await;
            if let Err(e) = stdin.write_all(line.as_bytes()).await {
                conn.pending.lock().unwrap().remove(&id);
                return Err(format!("writing to the Rule Host: {e}"));
            }
            let _ = stdin.flush().await;
        }
        match tokio::time::timeout(self.timeout, rx).await {
            Ok(Ok(result)) => result,
            Ok(Err(_)) => Err("the Rule Host exited".into()),
            Err(_) => {
                conn.pending.lock().unwrap().remove(&id);
                Err(format!("the Handler did not answer within {:?}", self.timeout))
            }
        }
    }

    pub async fn invoke(
        &self,
        module: &str,
        env: Option<&Value>,
        request: HandlerRequest,
    ) -> Result<CompiledResponse, HandlerError> {
        let conn = self.connect().await.map_err(HandlerError)?;
        let params = json!({
            "module": module,
            "env": env.cloned().unwrap_or(Value::Null),
            "request": encode_request(&request),
        });
        let result = self
            .request(&conn, "handler.fetch", params)
            .await
            .map_err(HandlerError)?;
        parse_response(&result).map_err(HandlerError)
    }
}

pub(crate) fn parse_response(result: &Value) -> Result<CompiledResponse, String> {
    let status = result["status"]
        .as_u64()
        .and_then(|s| StatusCode::from_u16(s as u16).ok())
        .ok_or("the Handler returned an invalid status")?;
    let mut headers = Vec::new();
    for pair in result["headers"].as_array().into_iter().flatten() {
        let (Some(name), Some(value)) = (pair[0].as_str(), pair[1].as_str()) else {
            continue;
        };
        // The body is buffered and re-framed by Decoy.
        if matches!(
            name.to_ascii_lowercase().as_str(),
            "content-length" | "transfer-encoding" | "connection"
        ) {
            continue;
        }
        headers.push((
            HeaderName::from_bytes(name.as_bytes()).map_err(|e| format!("header {name}: {e}"))?,
            HeaderValue::from_str(value).map_err(|e| format!("header {name}: {e}"))?,
        ));
    }
    let body = B64
        .decode(result["bodyBase64"].as_str().unwrap_or(""))
        .map_err(|e| format!("invalid body from the Rule Host: {e}"))?;
    Ok(CompiledResponse {
        status,
        headers,
        body: body.into(),
        delay: None,
    })
}

/// A request as the Rule Host and Embedded Mode see it (`request` in `handler.fetch`).
pub(crate) fn encode_request(request: &HandlerRequest) -> Value {
    let query = request
        .query
        .as_deref()
        .map(|q| format!("?{q}"))
        .unwrap_or_default();
    let headers: Vec<Value> = request
        .headers
        .iter()
        .filter_map(|(k, v)| Some(json!([k.as_str(), v.to_str().ok()?])))
        .collect();
    json!({
        "ruleId": request.rule_id,
        "host": request.host,
        "url": format!("{}://{}{}{}", request.scheme, request.host, request.path, query),
        "method": request.method,
        "headers": headers,
        "bodyBase64": B64.encode(&request.body),
    })
}
