//! Embedded Mode (C4): the same Handler source, run inside Decoy. swc strips the TypeScript,
//! QuickJS runs the result. Only `@slopkit/decoy` and relative imports resolve; npm packages are
//! refused with a message that points at the Rule Host. See `docs/embedded-mode.md`.

pub mod transpile;

use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use rquickjs::loader::{Loader, Resolver};
use rquickjs::{Context, Ctx, Module, Promise, Runtime, Value, loader::ImportAttributes};
use serde_json::Value as Json;

use crate::handler::{HandlerError, HandlerRequest};
use crate::model::CompiledResponse;
use crate::rule_host::{encode_request, parse_response};

const PRELUDE: &str = include_str!("prelude.js");
const SDK: &str = include_str!("sdk.js");
const SDK_NAME: &str = "@slopkit/decoy";
const RUN_TIME_LIMIT: Duration = Duration::from_secs(10);
const MEMORY_LIMIT: usize = 128 * 1024 * 1024;

/// A Handler and everything it imports, as JavaScript, ready to load.
struct Graph {
    entry: String,
    modules: HashMap<String, String>,
}

#[derive(Default)]
pub struct Embedded {
    /// Transpiled files, by path and modification time.
    cache: Mutex<HashMap<PathBuf, (SystemTime, Arc<transpile::Transpiled>)>>,
}

impl Embedded {
    /// Compiles the Handler and its local imports, so a bad Handler is refused at registration.
    pub fn check(&self, module: &Path) -> Result<(), String> {
        self.graph(module).map(|_| ())
    }

    fn compile_file(&self, path: &Path) -> Result<Arc<transpile::Transpiled>, String> {
        let mtime = std::fs::metadata(path)
            .and_then(|m| m.modified())
            .map_err(|e| format!("{}: {e}", path.display()))?;
        if let Some((cached, out)) = self.cache.lock().unwrap().get(path)
            && *cached == mtime
        {
            return Ok(out.clone());
        }
        let source = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let out = Arc::new(transpile::transpile(&path.to_string_lossy(), &source)?);
        self.cache
            .lock()
            .unwrap()
            .insert(path.to_owned(), (mtime, out.clone()));
        Ok(out)
    }

    fn graph(&self, entry: &Path) -> Result<Graph, String> {
        let entry = std::path::absolute(entry).map_err(|e| e.to_string())?;
        let entry = normalize(&entry);
        let mut modules = HashMap::new();
        let mut queue = vec![entry.clone()];
        while let Some(path) = queue.pop() {
            let name = path.to_string_lossy().into_owned();
            if modules.contains_key(&name) {
                continue;
            }
            let out = self.compile_file(&path)?;
            for spec in &out.imports {
                if spec == SDK_NAME {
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
                    Some(target) => queue.push(target),
                    None => {
                        return Err(format!(
                            "{}: cannot resolve import `{spec}`",
                            path.display()
                        ));
                    }
                }
            }
            modules.insert(name, out.js.clone());
        }
        Ok(Graph {
            entry: entry.to_string_lossy().into_owned(),
            modules,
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
        let result = tokio::task::spawn_blocking(move || run(graph, &request_json, &env_json))
            .await
            .map_err(|e| HandlerError(format!("the embedded runtime panicked: {e}")))?
            .map_err(HandlerError)?;
        parse_response(&result).map_err(HandlerError)
    }
}

fn run(graph: Graph, request_json: &str, env_json: &str) -> Result<Json, String> {
    let rt = Runtime::new().map_err(|e| e.to_string())?;
    rt.set_memory_limit(MEMORY_LIMIT);
    let deadline = Instant::now() + RUN_TIME_LIMIT;
    rt.set_interrupt_handler(Some(Box::new(move || Instant::now() > deadline)));
    let entry = graph.entry.clone();
    let entry_source = graph.modules.get(&entry).cloned().unwrap_or_default();
    rt.set_loader(
        GraphResolver,
        GraphLoader {
            modules: graph.modules,
        },
    );
    let ctx = Context::full(&rt).map_err(|e| e.to_string())?;
    let out: Result<String, String> = ctx.with(|ctx| {
        let fail = |ctx: &Ctx, e: rquickjs::Error| describe(ctx, e);
        {
            let log = rquickjs::Function::new(ctx.clone(), |message: String| {
                eprintln!("decoy handler: {message}");
            })
            .map_err(|e| fail(&ctx, e))?;
            ctx.globals()
                .set("__decoy_log", log)
                .map_err(|e| fail(&ctx, e))?;
        }
        ctx.eval::<(), _>(PRELUDE).map_err(|e| fail(&ctx, e))?;
        let (module, promise) = Module::declare(ctx.clone(), entry.clone(), entry_source)
            .map_err(|e| fail(&ctx, e))?
            .eval()
            .map_err(|e| fail(&ctx, e))?;
        promise.finish::<()>().map_err(|e| fail(&ctx, e))?;
        let handler: Value = module.get("default").map_err(|_| {
            "the module has no default export (expected `export default { fetch }`)".to_owned()
        })?;
        let run: rquickjs::Function = ctx.globals().get("__decoy_run").map_err(|e| fail(&ctx, e))?;
        let promise: Promise = run
            .call((handler, request_json, env_json))
            .map_err(|e| fail(&ctx, e))?;
        promise.finish::<String>().map_err(|e| {
            if matches!(e, rquickjs::Error::WouldBlock) {
                "the Handler never finished: timers and other async I/O are not available in Embedded Mode".to_owned()
            } else {
                fail(&ctx, e)
            }
        })
    });
    let out = out?;
    serde_json::from_str(&out).map_err(|e| e.to_string())
}

fn describe(ctx: &Ctx, error: rquickjs::Error) -> String {
    if let rquickjs::Error::Exception = error {
        let caught = ctx.catch();
        if let Some(obj) = caught.as_object() {
            let message: String = obj.get("message").unwrap_or_default();
            let stack: String = obj.get("stack").unwrap_or_default();
            let name: String = obj.get("name").unwrap_or_default();
            let head = if message.is_empty() { name } else { format!("{name}: {message}") };
            return if stack.is_empty() { head } else { format!("{head}\n{stack}") };
        }
        if let Some(s) = caught.as_string().and_then(|s| s.to_string().ok()) {
            return s;
        }
        return "uncaught exception".into();
    }
    if error.to_string().contains("interrupted") {
        return format!("the Handler ran longer than {RUN_TIME_LIMIT:?}");
    }
    error.to_string()
}

struct GraphResolver;
struct GraphLoader {
    modules: HashMap<String, String>,
}

impl Resolver for GraphResolver {
    fn resolve<'js>(
        &mut self,
        _ctx: &Ctx<'js>,
        base: &str,
        name: &str,
        _attributes: Option<ImportAttributes<'js>>,
    ) -> rquickjs::Result<String> {
        if name == SDK_NAME {
            return Ok(name.to_owned());
        }
        let dir = Path::new(base).parent().unwrap_or(Path::new("/"));
        resolve_relative(dir, name)
            .map(|p| p.to_string_lossy().into_owned())
            .ok_or_else(|| rquickjs::Error::new_resolving(base, name))
    }
}

impl Loader for GraphLoader {
    fn load<'js>(
        &mut self,
        ctx: &Ctx<'js>,
        name: &str,
        _attributes: Option<ImportAttributes<'js>>,
    ) -> rquickjs::Result<Module<'js, rquickjs::module::Declared>> {
        let source = if name == SDK_NAME {
            Some(SDK)
        } else {
            self.modules.get(name).map(String::as_str)
        };
        match source {
            Some(source) => Module::declare(ctx.clone(), name, source),
            None => Err(rquickjs::Error::new_loading(name)),
        }
    }
}

/// Resolves `./x` against `dir`, trying the TypeScript conventions: the exact file, `.js`
/// replaced by `.ts`, an added `.ts` or `.js`, and `index.ts`.
fn resolve_relative(dir: &Path, spec: &str) -> Option<PathBuf> {
    let target = normalize(&dir.join(spec));
    let mut candidates = vec![target.clone()];
    let text = target.to_string_lossy().into_owned();
    if let Some(stem) = text.strip_suffix(".js").or_else(|| text.strip_suffix(".mjs")) {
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

