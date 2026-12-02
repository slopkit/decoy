# Embedded Mode

Embedded Mode runs a Handler inside Decoy: no Node, Bun or Deno needed. swc strips the TypeScript, QuickJS runs the JavaScript. The same Handler source runs in the [Rule Host](rule-host-protocol.md) and here, as long as it stays inside the limits below.

```bash
decoy serve --handler-mode embedded          # every Handler Rule, or
curl -X POST $api/rules -d '{"host":"api.stripe.com","handler":{"module":"handlers/stripe.ts","mode":"embedded"}}'
```

A Handler is compiled when its Rule is registered: a syntax error or an unsupported import is refused with `422`. Editing the file (or a file it imports) takes effect on the next request. Each request runs in a fresh QuickJS runtime on a blocking thread, so Handlers share no state.

## What works

* TypeScript syntax: types, interfaces, `satisfies`, `as`, generics, `import type`. Enums, namespaces and parameter properties are also compiled here, but Node's built-in type stripping rejects them, so avoid them if the Handler must also run in a Rule Host on Node.
* `export default { fetch(request, env) }`, sync or async, returning a `Response`.
* Imports of `@slopkit/decoy` (`defineHandler`) and relative files (`./lib/util.ts`, `.js` for `.ts`, `index.ts`). Imports used only as types are dropped, so `import type { Env } from "@slopkit/decoy"` is free.
* Globals: `Request`, `Response` (`Response.json`, `Response.redirect`), `Headers`, `URL`, `URLSearchParams`, `TextEncoder`, `TextDecoder`, `atob`, `btoa`, `structuredClone` (JSON round trip), `crypto.randomUUID` and `getRandomValues` (not secure, for test ids), `console` (to Decoy's stderr), plus everything QuickJS has: `JSON`, `Promise`, `Map`, `Date`, `Math`, `RegExp`, typed arrays.
* Bodies are strings, bytes or `URLSearchParams`; `request.text()`, `json()`, `arrayBuffer()`, `bytes()`.

## What does not

* npm packages and `node:` imports: refused with a message that names the specifier and points at the Rule Host.
* `fetch`, timers (`setTimeout`), streams, `FormData`, `Blob`, `crypto.subtle`. A Handler that waits on a timer fails with "never finished". Use the Rule's `delay_ms`-style behaviour in a declarative Rule, or run the Handler in the Rule Host.
* A Handler gets 10 seconds of run time and 128 MiB of memory.

Errors (thrown, unsupported import at run time, no `Response`) answer `502` and appear in the Call Journal's `error`, like in the Rule Host.
