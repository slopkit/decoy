//! TypeScript to JavaScript with swc: parse, strip types, find the imports.

use std::sync::{Arc, Mutex};

use swc_core::common::Spanned;
use swc_core::common::comments::SingleThreadedComments;
use swc_core::common::errors::{DiagnosticBuilder, Emitter as DiagnosticEmitter, Handler};
use swc_core::common::sync::Lrc;
use swc_core::common::{BytePos, FileName, GLOBALS, Globals, Mark, SourceMap};
use swc_core::ecma::ast::{EsVersion, Module, ModuleDecl, ModuleItem, Program};
use swc_core::ecma::codegen::text_writer::JsWriter;
use swc_core::ecma::codegen::{Config as CodegenConfig, Emitter};
use swc_core::ecma::parser::{Syntax, TsSyntax, parse_file_as_module};
use swc_core::ecma::transforms::base::resolver;
use swc_core::ecma::transforms::typescript::strip;

pub struct Transpiled {
    pub js: String,
    /// Specifiers of the imports and re-exports that remain after types are stripped
    /// (`import type` and imports used only as types are gone).
    pub imports: Vec<String>,
}

/// Compiles everything TypeScript has, also enums and namespaces. Lines move.
///
/// # Errors
/// A syntax error, with its place.
pub fn transpile(filename: &str, source: &str) -> Result<Transpiled, String> {
    let (cm, module) = parse(filename, source)?;

    GLOBALS.set(&Globals::new(), || {
        let unresolved = Mark::new();
        let top_level = Mark::new();
        let mut program = Program::Module(module);
        program.mutate(resolver(unresolved, top_level, true));
        program.mutate(strip(unresolved, top_level));
        let Program::Module(module) = program else {
            unreachable!()
        };
        let imports = imports(&module);
        let mut buf = Vec::new();
        {
            let mut emitter = Emitter {
                cfg: CodegenConfig::default().with_target(EsVersion::latest()),
                cm: cm.clone(),
                comments: None,
                wr: JsWriter::new(cm.clone(), "\n", &mut buf, None),
            };
            emitter
                .emit_module(&module)
                .map_err(|e| format!("{filename}: printing: {e}"))?;
        }
        Ok(Transpiled {
            js: String::from_utf8(buf).map_err(|e| e.to_string())?,
            imports,
        })
    })
}

/// Only takes the types out, as Node does: every line and column stays where it was, and
/// syntax that needs code of its own (enums, namespaces, parameter properties) is refused.
/// An import used only as a type has to say so, with `import type`.
///
/// # Errors
/// A syntax error or syntax that cannot be erased, with its place.
pub fn erase(filename: &str, source: &str) -> Result<Transpiled, String> {
    let cm: Lrc<SourceMap> = Default::default();
    let refused = Refused::default();
    let handler = Handler::with_emitter(false, false, Box::new(refused.clone()));
    let options = swc_ts_fast_strip::Options {
        module: Some(true),
        filename: Some(filename.to_owned()),
        ..Default::default()
    };
    let stripped = GLOBALS.set(&Globals::new(), || {
        swc_ts_fast_strip::operate(&cm, &handler, source.to_owned(), options)
    });
    let js = stripped
        .map_err(|e| match refused.take() {
            Some((Some(at), message)) => {
                let at = cm.lookup_char_pos(at);
                format!("{filename}:{}:{}: {message}", at.line, at.col_display + 1)
            }
            Some((None, message)) => format!("{filename}: {message}"),
            None => format!("{filename}: {e}"),
        })?
        .code;
    let (_, module) = parse(&format!("{filename}.js"), &js)?;
    Ok(Transpiled {
        imports: imports(&module),
        js,
    })
}

/// The first thing swc objects to.
#[derive(Clone, Default)]
struct Refused(Arc<Mutex<Option<(Option<BytePos>, String)>>>);

impl Refused {
    fn take(&self) -> Option<(Option<BytePos>, String)> {
        self.0.lock().ok()?.take()
    }
}

impl DiagnosticEmitter for Refused {
    fn emit(&mut self, found: &mut DiagnosticBuilder<'_>) {
        let at = found.span.primary_span().map(|span| span.lo);
        if let Ok(mut first) = self.0.lock() {
            first.get_or_insert((at, found.message()));
        }
    }
}

fn parse(filename: &str, source: &str) -> Result<(Lrc<SourceMap>, Module), String> {
    let cm: Lrc<SourceMap> = Default::default();
    let fm = cm.new_source_file(
        Lrc::new(FileName::Custom(filename.to_owned())),
        source.to_owned(),
    );
    let comments = SingleThreadedComments::default();
    let mut recovered = Vec::new();
    let syntax = if filename.ends_with(".js") || filename.ends_with(".mjs") {
        Syntax::Es(Default::default())
    } else {
        Syntax::Typescript(TsSyntax::default())
    };
    let module = parse_file_as_module(
        &fm,
        syntax,
        EsVersion::latest(),
        Some(&comments),
        &mut recovered,
    )
    .map_err(|e| format!("{filename}:{}", describe(&cm, &e)))?;
    if let Some(e) = recovered.first() {
        return Err(format!("{filename}:{}", describe(&cm, e)));
    }
    Ok((cm, module))
}

fn imports(module: &Module) -> Vec<String> {
    let mut imports = Vec::new();
    for item in &module.body {
        if let ModuleItem::ModuleDecl(decl) = item {
            let src = match decl {
                ModuleDecl::Import(i) => Some(&i.src),
                ModuleDecl::ExportAll(e) => Some(&e.src),
                ModuleDecl::ExportNamed(e) => e.src.as_ref(),
                _ => None,
            };
            if let Some(src) = src {
                imports.push(src.value.to_string_lossy().into_owned());
            }
        }
    }
    imports
}

fn describe(cm: &Lrc<SourceMap>, error: &swc_core::ecma::parser::error::Error) -> String {
    let loc = cm.lookup_char_pos(error.span().lo);
    format!(
        "{}:{}: {}",
        loc.line,
        loc.col_display + 1,
        error.kind().msg()
    )
}
