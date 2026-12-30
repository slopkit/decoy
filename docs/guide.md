# Decoy guide

One binary that is a DNS server and an HTTP(S) proxy. It answers third-party traffic (say `api.stripe.com`) with Rules registered at runtime, and records every call in a Call Journal. Applications are not changed.

Vocabulary: [CONTEXT.md](../CONTEXT.md). Decisions: [docs/adr/](adr/). Control API: [docs/api.md](api.md). Setup Helpers: [docs/setup-helpers.md](setup-helpers.md). Developed inside the [stack-hunt](https://gitlab.techtailors.net/slopkit/stack-hunt) pot stack.

Status: core (C1), runtime control (C2), Handlers in a Rule Host (C3), Embedded Mode (C4) and Setup Helpers (C5).

## Run it

```bash
devenv shell
cargo run -- serve --intercept api.stripe.com
```

| What | Default | Flag |
|---|---|---|
| Control API | `127.0.0.1:7411` | `--control-listen` |
| Explicit proxy (HTTP + CONNECT) | `127.0.0.1:7412` | `--proxy-listen`, `--no-proxy` |
| Transparent TLS (route by SNI) | `127.0.0.1:7413` | `--tls-listen`, `--no-tls` |
| DNS, UDP and TCP | `127.0.0.1:5300` | `--dns-listen`, `--no-dns` |
| Transparent plain HTTP (route by Host), off by default | | `--http-listen` |
| State directory (the Decoy CA) | `$DECOY_STATE_DIR`, else `~/.local/state/decoy` | `--state-dir` |

Other flags: `--dns-answer` (what Intercepted Hosts resolve to, default `127.0.0.1`), `--upstream-dns` (default: first nameserver in `/etc/resolv.conf`), `--upstream-ca` (extra roots to trust for passthrough), `--transparent-https-port`, `--journal-capacity`, `--intercept host[=fail|passthrough|default]`. `decoy serve --help` lists them all.

## Nix and releases

`nix build .#decoy` builds the CLI and `nix build .#decoy-sdk` the `@slopkit/decoy` package (`$out/lib/node_modules/@slopkit/decoy`). [`nix/package.nix`](../nix/package.nix) is `callPackage`-able, so the Rig layer below and other repos build both from a checkout without evaluating the flake. A tag `X.Y.Z` releases a self-extracting `decoy` binary through the `slopkit/cram` release component ([`cram.toml`](../cram.toml)), packed from `.#decoy-slim`: the same binary with only the shared libraries it loads ([ADR](adr/2026-12-30-release-closure-adr.md)), and publishes `@slopkit/decoy` to this project's npm registry ([`.gitlab-ci.yml`](../.gitlab-ci.yml)). See [Releasing](#releasing).

### The Rig layer

[`rig/`](../rig/flake.nix) is a [Rig](https://rig.slopkit.dev/) workspace with the layer `decoy`: the CLI, the Handler SDK at `$DECOY_SDK` and the `decoy` skill, which carries this repository's README and docs. It builds from the revision it is read from, so it pins nothing. Another workspace takes it as a flake input:

```nix
inputs.decoy.url = "git+https://gitlab.techtailors.net/slopkit/decoy?ref=main&dir=rig/layers/decoy";
```

The CI job `rig:check` builds it with Rig's nixpkgs.

## Releasing

A release is one manual pipeline run; nothing is edited by hand.

1. Run a pipeline on `main` with `CRAM_BUMP_PART` set to `patch`, `minor` or `major`: Build → Pipelines → Run pipeline (branch `main`, variable `CRAM_BUMP_PART`), or `glab ci run -b main --variables CRAM_BUMP_PART:minor`.
2. Play the manual `cram:bump` job in that pipeline.

`cram:bump` (from the [`slopkit/cram` release component](https://gitlab.techtailors.net/slopkit/cram)) runs `cram bump decoy <part>`, which rewrites `version` in `cram.toml` and in every `version_files` entry together:

- `Cargo.lock`
- `crates/decoy/Cargo.toml`
- `packages/decoy/package.json`
- `nix/package.nix`

It commits the result as `decoy X.Y.Z`, tags that commit `X.Y.Z` and pushes both to `main` with the `CRAM_PUSH_TOKEN` CI variable (a protected, masked project access token named `cram-bump`, role Maintainer, scope `write_repository`, expires 2027-12-01; create a new one before then). If any listed file does not carry the current version, the bump writes nothing and the job lists the offenders.

The tag pipeline then releases `X.Y.Z`: `cram:release` first runs `cram version check decoy --expect "$CI_COMMIT_TAG"` and fails before building if `cram.toml` or a `version_files` entry disagrees with the tag, then builds and publishes the `decoy` binary, `npm:publish` pushes `@slopkit/decoy` to the npm registry (once `cram:release` has passed its check; it skips a version that is already published) and `catalog:release` creates the GitLab Release.

To add a file that carries the release version, list it in `version_files` in [`cram.toml`](../cram.toml). To check locally: `cram bump decoy patch` then `git diff`, and `cram version check decoy`.

## The short way: `decoy run`

```bash
decoy serve --intercept api.stripe.com &
decoy run -- curl https://api.stripe.com/v1/charges     # proxy, CA bundle and Node's env proxy set
decoy setup browser | docker | kubernetes                # see docs/setup-helpers.md
```

## Trust the Decoy CA

Do it by hand only if `decoy run` does not fit. **`SSL_CERT_FILE` replaces the client's roots**, so it must name a bundle of public roots plus the Decoy CA (`decoy ca bundle` writes it), not the Decoy CA alone, or every other HTTPS host fails.

Decoy mints leaf certificates for Intercepted Hosts from its own CA. Clients must trust it.

```bash
decoy ca export > decoy-ca.pem     # creates the CA on first use
decoy ca path                      # path of ca.pem in the state dir
curl localhost:7411/ca             # the same PEM, from a running instance
```

| Client | Trust the CA with |
|---|---|
| curl, OpenSSL, Python `requests`, Go, Ruby | `SSL_CERT_FILE=$(decoy ca bundle)` (`REQUESTS_CA_BUNDLE`, `CURL_CA_BUNDLE`); `--cacert ca.pem` only for a single call |
| Node | `NODE_EXTRA_CA_CERTS=ca.pem` |
| Bun | `NODE_EXTRA_CA_CERTS=ca.pem` or `SSL_CERT_FILE=<bundle>` (verified with `decoy run`) |
| Java | import into a trust store (`keytool -importcert`) |
| Rust `reqwest` with `webpki-roots` | needs `add_root_certificate` from the PEM; it ignores the environment |

The CA private key never leaves the state directory (mode 0600). Do not trust this CA outside test environments.

## Two ways to reach Decoy

**1. Explicit proxy.** Point the client at the proxy. Intercepted Hosts are answered by Decoy; every other host is tunnelled to the real destination untouched.

```bash
export HTTPS_PROXY=http://127.0.0.1:7412 HTTP_PROXY=http://127.0.0.1:7412
export SSL_CERT_FILE=$(decoy ca bundle) NODE_EXTRA_CA_CERTS=$(decoy ca path) NODE_USE_ENV_PROXY=1
curl https://api.stripe.com/v1/charges
```

Node ≥ 24 only honors `HTTPS_PROXY` for `fetch` when `NODE_USE_ENV_PROXY=1` is set. Without it, `fetch` goes straight to the real service.

**2. DNS + transparent TLS.** Use Decoy as the client's resolver. Intercepted Hosts resolve to Decoy's address, so the client connects to Decoy's TLS port and the SNI picks the host. Everything else is forwarded to the upstream resolver. Run Decoy with `--tls-listen 0.0.0.0:443 --dns-listen 0.0.0.0:53` (or forward the ports) and set `--dns-answer` to an address clients can reach. Other record types (AAAA when there is no IPv6 answer, HTTPS/SVCB) are answered empty for Intercepted Hosts so clients cannot find the real address.

## Register hosts and Rules at runtime

```bash
api=http://127.0.0.1:7411
curl -X POST $api/hosts -d '{"name":"api.stripe.com","unmatched":"fail"}'
curl -X POST $api/rules -d '{
  "label": "demo", "host": "api.stripe.com", "method": "POST",
  "path": {"prefix": "/v1/payment_intents"},
  "respond": {"status": 402, "json": {"error": {"code": "card_declined"}}}
}'
curl -s "$api/calls?host=api.stripe.com&header=baggage:scenario=demo" | jq
curl -X DELETE "$api/rules?label=demo"
```

Unmatched Policy per host: `fail` (502 with a body that names the request), `passthrough` (forward to the real host), `default` (a canned response). The full API is in [docs/api.md](api.md).

## Handlers

A Rule can be answered by code. Write a Workers-style module and reference it:

```ts
// handlers/stripe.ts
export default {
  async fetch(request: Request, env: { decoy: { ruleId: string } }) {
    return Response.json({ error: { type: "card_error", code: "card_declined" } }, { status: 402 });
  },
};
```

```bash
decoy serve --rule-host node          # or bun, or "deno run -A"
curl -X POST $api/rules -d '{"host":"api.stripe.com","handler":{"module":"handlers/stripe.ts"}}'
```

Handlers run in a Rule Host, a process in that runtime, so npm imports work. Without any runtime installed, `--handler-mode embedded` (or `"mode": "embedded"` on a Rule) runs the same file inside Decoy, with no npm imports: see [docs/embedded-mode.md](embedded-mode.md). Types are in [`packages/decoy`](../packages/decoy) (`@slopkit/decoy`); the protocol is in [docs/rule-host-protocol.md](rule-host-protocol.md).

## Limits

* Bodies are buffered (no streaming or SSE through Decoy). Requests over `--max-body` get `413`.
* HTTP(S) only: no SMTP STARTTLS or raw TCP, and clients that connect by IP address are not intercepted.
* Clients that ignore the system trust store or pin certificates will reject Decoy's certificates. See the table above.
* Rules, hosts and the journal live in memory; only the CA persists.
* The control API has no authentication; keep it on localhost.

## Tests

```bash
cargo test
```

The integration tests start Decoy, a fake HTTPS origin and a fake upstream DNS server, then make real HTTPS calls through the proxy and through DNS + transparent TLS with a client that trusts only the exported CA.
