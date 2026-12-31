---
name: decoy
description: "Use when a product under test calls a third-party HTTP(S) API (payments, email, SMS, OAuth) and the call must get a canned or computed answer instead of reaching the real service, or when you need to see which third-party calls a product made: the `decoy` CLI, its Rules, Handlers and Call Journal."
---

# Decoy

`decoy` is a DNS server and HTTP(S) proxy. It answers traffic to Intercepted Hosts with Rules registered at runtime and records every call in the Call Journal; the product is not changed.

```sh
decoy serve --intercept api.stripe.com &          # control API on 127.0.0.1:7411
curl -s -X POST 127.0.0.1:7411/rules -d '{"host":"api.stripe.com","respond":{"status":200,"json":{"id":"pi_1"}}}'
decoy run -- curl https://api.stripe.com/v1/charges   # proxy and CA trust set for the command
curl -s '127.0.0.1:7411/calls?host=api.stripe.com'    # the Call Journal
```

- Start the product with `decoy run -- <command>`: it sets the proxy, `NODE_USE_ENV_PROXY=1` and a CA bundle of public roots plus the Decoy CA. Setting `SSL_CERT_FILE` to the Decoy CA alone breaks every other HTTPS host.
- A Rule's `host` must already be intercepted (`--intercept` or `POST /hosts`); a request no Rule matches gets the host's Unmatched Policy, `fail` (502) by default.
- A Handler (code that answers) is a Workers-style module typed by the `@slopkit/decoy` SDK at `$DECOY_SDK`. A product that does not list it in `package.json` can link it: `ln -s "$DECOY_SDK" node_modules/@slopkit/decoy`. Handlers run in a Rule Host, which needs `node`, `bun` or `deno` on the path; `--handler-mode embedded` needs none but allows no npm imports.

Reference, from the same Decoy: [README.md](README.md) (flags, CA trust per client, limits), [docs/api.md](docs/api.md) (control API: hosts, rules, calls), [docs/rule-host-protocol.md](docs/rule-host-protocol.md) (Handlers), [docs/embedded-mode.md](docs/embedded-mode.md), [docs/setup-helpers.md](docs/setup-helpers.md) (`decoy run`, `decoy setup`), [CONTEXT.md](CONTEXT.md) (vocabulary).
