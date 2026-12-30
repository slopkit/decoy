//! Embedded Mode (C4): the same Handler source, run inside Decoy by `embedded-ts`. Only `@slopkit/decoy` and relative imports resolve; npm packages are
//! refused with a message that points at the Rule Host. See `docs/embedded-mode.md`.

use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

use embedded_ts::{Fault, Limits, Scripts, Transpiled, WEB, transpile};
use serde_json::Value as Json;

use crate::handler::{HandlerError, HandlerRequest};
use crate::model::CompiledResponse;
use crate::rule_host::{encode_request, parse_response};

const HANDLE: &str = include_str!("run.js");
const SDK: &str = include_str!("sdk.js");
const SDK_NAME: &str = "@slopkit/decoy";
const RUN: &str = r#"(module, request, env) => {
    if (!("default" in module)) throw "the module has no default export (expected `export default { fetch }`)";
    return __decoy_run(module.default, request, env);
}"#;

/// A Handler and everything it imports, as JavaScript, ready to load.
struct Graph {
    entry: String,
    scripts: Scripts,
}

#[derive(Default)]
pub struct Embedded {
    /// Transpiled files, by path and modification time.
    cache: Mutex<HashMap<PathBuf, (SystemTime, Arc<Transpiled>)>>,
}

impl Embedded {
    /// Compiles the Handler and its local imports, so a bad Handler is refused at registration.
    pub fn check(&self, module: &Path) -> Result<(), String> {
        self.graph(module).map(|_| ())
    }

    fn compile_file(&self, path: &Path) -> Result<Arc<Transpiled>, String> {
        let mtime = std::fs::metadata(path)
            .and_then(|m| m.modified())
            .map_err(|e| format!("{}: {e}", path.display()))?;
        if let Some((cached, out)) = self.cache.lock().unwrap().get(path)
            && *cached == mtime
        {
            return Ok(out.clone());
        }
        let source =
            std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let out = Arc::new(transpile(&path.to_string_lossy(), &source)?);
        self.cache
            .lock()
            .unwrap()
            .insert(path.to_owned(), (mtime, out.clone()));
        Ok(out)
    }

    fn graph(&self, entry: &Path) -> Result<Graph, String> {
        let entry = std::path::absolute(entry).map_err(|e| e.to_string())?;
        let entry = normalize(&entry);
        let mut scripts = Scripts::default();
        scripts.prelude(format!("{WEB}\n{HANDLE}"));
        scripts.add(SDK_NAME, SDK);
        let mut queue = vec![entry.clone()];
        while let Some(path) = queue.pop() {
            let name = path.to_string_lossy().into_owned();
            if scripts.has(&name) {
                continue;
            }
            let out = self.compile_file(&path)?;
            for spec in &out.imports {
                if spec == SDK_NAME {
                    scripts.link(&name, spec, SDK_NAME);
                    continue;
                }
                if !spec.starts_with("./") && !spec.starts_with("../") {
                    return Err(format!(
                        "{}: Embedded Mode cannot import `{spec}`: only `{SDK_NAME}` and relative imports work. \
                         Use the Rule Host (`mode: \"host\"`) for npm packages",
                        path.display()
                    ));
                }
                let dir = path.parent().unwrap_or(Path::new("/"));
                match resolve_relative(dir, spec) {
                    Some(target) => {
                        scripts.link(&name, spec, target.to_string_lossy());
                        queue.push(target);
                    }
                    None => {
                        return Err(format!(
                            "{}: cannot resolve import `{spec}`",
                            path.display()
                        ));
                    }
                }
            }
            scripts.add(name, out.js.clone());
        }
        Ok(Graph {
            entry: entry.to_string_lossy().into_owned(),
            scripts,
        })
    }

    pub async fn invoke(
        &self,
        module: &Path,
        env: Option<&Json>,
        request: HandlerRequest,
    ) -> Result<CompiledResponse, HandlerError> {
        let graph = self.graph(module).map_err(HandlerError)?;
        let request_json = encode_request(&request).to_string();
        let env_json = env.cloned().unwrap_or(Json::Null).to_string();
        // QuickJS values are not Send and a Handler may spin: run each call on a blocking
        // thread with its own runtime, which is also what isolates Handlers from each other.
        let result = tokio::task::spawn_blocking(move || run(&graph, &request_json, &env_json))
            .await
            .map_err(|e| HandlerError(format!("the embedded runtime panicked: {e}")))?
            .map_err(HandlerError)?;
        parse_response(&result).map_err(HandlerError)
    }
}

fn run(graph: &Graph, request_json: &str, env_json: &str) -> Result<Json, String> {
    let log = |message| eprintln!("decoy handler: {message}");
    let out = graph
        .scripts
        .call(&graph.entry, RUN, &[request_json, env_json], Limits::default(), log)
        .map_err(|fault| match fault {
            Fault::TooLong(limit) => format!("the Handler ran longer than {limit:?}"),
            Fault::NeverFinished => {
                "the Handler never finished: timers and other async I/O are not available in Embedded Mode".into()
            }
            other => other.to_string(),
        })?;
    serde_json::from_str(&out).map_err(|e| e.to_string())
}

/// Resolves `./x` against `dir`, trying the TypeScript conventions: the exact file, `.js`
/// replaced by `.ts`, an added `.ts` or `.js`, and `index.ts`.
fn resolve_relative(dir: &Path, spec: &str) -> Option<PathBuf> {
    let target = normalize(&dir.join(spec));
    let mut candidates = vec![target.clone()];
    let text = target.to_string_lossy().into_owned();
    if let Some(stem) = text
        .strip_suffix(".js")
        .or_else(|| text.strip_suffix(".mjs"))
    {
        candidates.push(format!("{stem}.ts").into());
    }
    for ext in ["ts", "js", "mjs"] {
        candidates.push(format!("{text}.{ext}").into());
        candidates.push(target.join(format!("index.{ext}")));
    }
    candidates.into_iter().find(|c| c.is_file())
}

fn normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            other => out.push(other),
        }
    }
    out
}
