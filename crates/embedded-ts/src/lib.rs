//! TypeScript inside a Rust program, without Node: swc strips the types, QuickJS runs the rest.
//!
//! The caller says which modules there are and what every import means ([`Scripts`]), then calls
//! one function ([`Scripts::call`]). Nothing is read from the disk or the network here, every call
//! has a runtime of its own, and a script that spins or eats memory is stopped.
//!
//! Decoy runs its Handlers with it, Crank reads its Workflows with it.

mod transpile;

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use rquickjs::loader::{ImportAttributes, Loader, Resolver};
use rquickjs::prelude::Rest;
use rquickjs::promise::MaybePromise;
use rquickjs::{Context, Ctx, Function, Module, Runtime, Value};

pub use transpile::{Transpiled, erase, transpile};

/// A [`Scripts::prelude`] with `Request`, `Response`, `Headers`, `URL`, `TextEncoder`, `atob`,
/// `crypto.randomUUID`, `console` and the like. Not a complete Fetch: no streams, no timers.
pub const WEB: &str = include_str!("web.js");

/// Modules as JavaScript, by name, and what their imports mean.
#[derive(Clone, Debug, Default)]
pub struct Scripts {
    modules: HashMap<String, String>,
    links: HashMap<(String, String), String>,
    prelude: Option<String>,
}

#[derive(Clone, Copy, Debug)]
pub struct Limits {
    pub time: Duration,
    pub memory: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            time: Duration::from_secs(10),
            memory: 128 * 1024 * 1024,
        }
    }
}

/// Why a call gave nothing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Fault {
    /// The script threw. `stack` names the modules as [`Scripts`] does.
    Threw {
        message: String,
        stack: String,
    },
    TooLong(Duration),
    /// It waits for something that never comes: there are no timers and no I/O.
    NeverFinished,
    /// The engine itself, such as an import that was not linked.
    Engine(String),
}

impl std::fmt::Display for Fault {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Threw { message, stack } if stack.is_empty() => f.write_str(message),
            Self::Threw { message, stack } => write!(f, "{message}\n{stack}"),
            Self::TooLong(limit) => write!(f, "it ran longer than {limit:?}"),
            Self::NeverFinished => {
                f.write_str("it never finished: timers and other async I/O are not available here")
            }
            Self::Engine(why) => f.write_str(why),
        }
    }
}

impl std::error::Error for Fault {}

impl Scripts {
    /// Adds a module of JavaScript. A second one with the same name replaces it.
    pub fn add(&mut self, name: impl Into<String>, js: impl Into<String>) {
        self.modules.insert(name.into(), js.into());
    }

    #[must_use]
    pub fn has(&self, name: &str) -> bool {
        self.modules.contains_key(name)
    }

    /// Says which module `import … from "<specifier>"` in the module `from` means.
    pub fn link(
        &mut self,
        from: impl Into<String>,
        specifier: impl Into<String>,
        to: impl Into<String>,
    ) {
        self.links
            .insert((from.into(), specifier.into()), to.into());
    }

    /// A classic script that runs before every call, for globals. `__log(text)` is there for it.
    pub fn prelude(&mut self, js: impl Into<String>) {
        self.prelude = Some(js.into());
    }

    /// Loads the module `entry` and calls `function` with it and `args`. `function` is a JavaScript
    /// expression, such as `(module, input) => module.default(input)`. What it returns, or what its
    /// promise becomes, has to be text. Blocks, so not for an async thread.
    ///
    /// # Errors
    /// See [`Fault`].
    pub fn call(
        &self,
        entry: &str,
        function: &str,
        args: &[&str],
        limits: Limits,
        log: impl Fn(String) + 'static,
    ) -> Result<String, Fault> {
        let source = self
            .modules
            .get(entry)
            .ok_or_else(|| Fault::Engine(format!("there is no module `{entry}`")))?;
        let engine = |e: rquickjs::Error| Fault::Engine(e.to_string());
        let runtime = Runtime::new().map_err(engine)?;
        runtime.set_memory_limit(limits.memory);
        let deadline = Instant::now() + limits.time;
        let stopped = Arc::new(AtomicBool::new(false));
        runtime.set_interrupt_handler(Some(Box::new({
            let stopped = stopped.clone();
            move || {
                let late = Instant::now() > deadline;
                if late {
                    stopped.store(true, Ordering::Relaxed);
                }
                late
            }
        })));
        runtime.set_loader(Links(self.links.clone()), Modules(self.modules.clone()));
        let context = Context::full(&runtime).map_err(engine)?;
        let out = context.with(|ctx| {
            self.run(&ctx, entry, source, function, args, log)
                .map_err(|e| fault(&ctx, &e))
        });
        if stopped.load(Ordering::Relaxed) {
            return Err(Fault::TooLong(limits.time));
        }
        out
    }

    fn run(
        &self,
        ctx: &Ctx,
        entry: &str,
        source: &str,
        function: &str,
        args: &[&str],
        log: impl Fn(String) + 'static,
    ) -> rquickjs::Result<String> {
        ctx.globals()
            .set("__log", Function::new(ctx.clone(), log)?)?;
        if let Some(prelude) = &self.prelude {
            ctx.eval::<(), _>(prelude.as_str())?;
        }
        let (module, loaded) = Module::declare(ctx.clone(), entry, source)?.eval()?;
        loaded.finish::<()>()?;
        let function: Function = ctx.eval(format!("({function})"))?;
        let result: MaybePromise = function.call((module.namespace()?, Rest(args.to_vec())))?;
        result.finish::<String>()
    }
}

fn fault(ctx: &Ctx, error: &rquickjs::Error) -> Fault {
    match error {
        rquickjs::Error::WouldBlock => Fault::NeverFinished,
        rquickjs::Error::Exception => {
            let caught: Value = ctx.catch();
            let Some(thrown) = caught.as_object() else {
                let message = caught
                    .as_string()
                    .and_then(|s| s.to_string().ok())
                    .unwrap_or_else(|| "uncaught exception".into());
                return Fault::Threw {
                    message,
                    stack: String::new(),
                };
            };
            let get = |key: &str| thrown.get::<_, String>(key).unwrap_or_default();
            let (name, message) = (get("name"), get("message"));
            Fault::Threw {
                message: if message.is_empty() {
                    name
                } else {
                    format!("{name}: {message}")
                },
                stack: get("stack"),
            }
        }
        other => Fault::Engine(other.to_string()),
    }
}

struct Links(HashMap<(String, String), String>);
struct Modules(HashMap<String, String>);

impl Resolver for Links {
    fn resolve<'js>(
        &mut self,
        _: &Ctx<'js>,
        base: &str,
        name: &str,
        _: Option<ImportAttributes<'js>>,
    ) -> rquickjs::Result<String> {
        self.0
            .get(&(base.to_owned(), name.to_owned()))
            .cloned()
            .ok_or_else(|| rquickjs::Error::new_resolving(base, name))
    }
}

impl Loader for Modules {
    fn load<'js>(
        &mut self,
        ctx: &Ctx<'js>,
        name: &str,
        _: Option<ImportAttributes<'js>>,
    ) -> rquickjs::Result<Module<'js, rquickjs::module::Declared>> {
        match self.0.get(name) {
            Some(js) => Module::declare(ctx.clone(), name, js.as_str()),
            None => Err(rquickjs::Error::new_loading(name)),
        }
    }
}
