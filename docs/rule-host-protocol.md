# Rule Host protocol (v0.1)

A Rule whose `handler` is set is answered by code. By default Decoy starts a **Rule Host** in the runtime you choose (`--rule-host node`, `bun`, `deno run -A`; also `DECOY_RULE_HOST`) and sends it each matched request. The host script is [`packages/decoy/host.mjs`](../packages/decoy/host.mjs); it is compiled into the Decoy binary and written to `<state-dir>/rule-host.mjs`, so only the runtime command needs configuring. The host starts on the first Handler request and is restarted if it dies. See the [ADR](adr/2026-12-01-dns-proxy-binary-rule-host-adr.md).

## Handlers

A Handler is a Workers-style module with a default export:

```ts
import type { Handler } from "@slopkit/decoy";

export default {
  async fetch(request, env) {
    const order = await request.json();
    return Response.json({ id: "pi_1", amount: order.amount }, { status: 402 });
  },
} satisfies Handler;
```

`request` is a standard `Request` whose URL is `scheme://host/path?query` as the client called it. `env` is the Rule's `handler.env` plus `env.decoy = { ruleId, host }`. TypeScript runs as is on Node 24 (type stripping), Bun and Deno. npm imports resolve from the Handler file's location.

Register it:

```http
POST /rules
{ "host": "api.stripe.com", "path": {"prefix": "/v1/"},
  "handler": { "module": "handlers/stripe.ts", "env": { "decline": true }, "mode": "host" } }
```

| Field | |
|---|---|
| `module` | Path to the Handler. Relative paths are resolved from Decoy's working directory. The file must exist when the Rule is registered (`422` otherwise). Editing the file takes effect on the next request. |
| `env` | JSON object passed to the Handler. |
| `mode` | `host` (default, `--handler-mode`) or `embedded` ([Embedded Mode](embedded-mode.md)). |

A Handler that throws, returns a non-`Response`, times out (30 s) or cannot be loaded answers `502`; the Call Journal entry has `outcome: "rule"` and the message in `error`. A missing runtime command shows up the same way (`starting Rule Host …`). Handler answers are journaled like any other.

## Transport

JSON-RPC 2.0, one JSON object per line: Decoy writes to the host's stdin and reads its stdout. The host's stderr is passed through; the host sends `console.log` to stderr. Requests are pipelined and may be answered out of order. When stdin closes, the host finishes running requests and exits.

## Decoy to host

| Method | Params | Result |
|---|---|---|
| `initialize` | `{ protocolVersion }` | `{ protocolVersion, runtime }` |
| `handler.load` | `{ module }` | `null` (imports the module and checks its default export) |
| `handler.fetch` | `{ module, env, request }` | `{ status, headers: [[name, value]], bodyBase64 }` |
| `shutdown` | `null` | `null`, then the host exits |

`request` is `{ ruleId, host, url, method, headers: [[name, value]], bodyBase64 }`. Bodies are buffered. Errors use the JSON-RPC `error` object; unknown methods get `-32601`.

## Versioning

`protocolVersion` is `major.minor`. Both sides refuse to talk when the major versions differ; minor versions only add methods or optional fields.
