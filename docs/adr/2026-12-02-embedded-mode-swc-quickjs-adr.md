# ADR: Embedded Mode compiles with swc_core and runs on rquickjs, one runtime per request

**Status:** Accepted  
**Date:** 2026-12-02  
**Deciders:** SlopKit maintainers  

## Context

[The first ADR](./2026-12-01-dns-proxy-binary-rule-host-adr.md) promised Embedded Mode: the same Handler source, TypeScript included, running inside Decoy with no external runtime. This records how it is built and what we measured.

## Decision

- **swc, through `swc_core`** with the `ecma_parser`, `ecma_transforms_typescript`, `ecma_codegen` features. A clean debug build of the swc crates adds about 20 s wall time on this machine (7.5 CPU-minutes for a clean release build, 43 s wall), which is acceptable, so there is no reason to swap to a lighter parser (oxc was the fallback). The `strip` pass drops types and unused imports; what remains of `import`/`export ... from` is checked against the allowed set before the code is printed.
- **QuickJS through `rquickjs`** (bundled C, `loader` feature). A pure-Rust interpreter would remove the C compiler from the build but is much slower and less complete.
- **One runtime and context per request, on a blocking thread.** Handlers share nothing, a runaway Handler is stopped by an interrupt handler (10 s) and a memory limit (128 MiB), and no QuickJS value has to be `Send`. The cost is a few hundred microseconds per call plus parsing the polyfills, which is fine for test traffic. Transpiled output is cached by file and modification time.
- **Imports.** The module graph is compiled up front. Only `@slopkit/decoy` (built in) and relative files resolve; any other specifier fails at registration with a message that names it and points at the Rule Host. This keeps "a Handler without npm imports runs unchanged in both modes" testable: one test runs the same file on node, bun, deno and Embedded Mode and compares the responses.
- **Web APIs are a small JavaScript prelude** (`Request`, `Response`, `Headers`, `URL`, `URLSearchParams`, `TextEncoder`/`Decoder`, base64, `console`, `crypto.randomUUID`), loaded in every runtime. It covers status, headers and text/JSON/bytes bodies. No `fetch`, timers, streams or `FormData`.
- **`handler.mode`** (`host` or `embedded`, default from `--handler-mode`) chooses per Rule where it runs, so one Decoy can use both.

## Consequences

- Decoy's binary now links swc and QuickJS. The release binary is about 19 MB.
- The prelude is not a conformant Fetch implementation. Handlers that depend on exact Fetch edge cases should use the Rule Host.
- Enums and namespaces compile in Embedded Mode but not under Node's type stripping; Handlers meant for both should avoid them.

## Amendment, 2026-12-30: the runtime is a crate of its own

Crank reads its Workflows, which are TypeScript too, the same way. So stripping, linking, limits, error messages and the Web APIs moved to [`crates/embedded-ts`](../../crates/embedded-ts), which hides swc and QuickJS. Decoy keeps what is its own: which imports a Handler may use, how a request reaches it and the wording of its errors. Decoy builds the crate from the folder. Others take it from the private Cargo registry on Pile, so building Decoy needs no token.
