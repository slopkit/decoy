# ADR: One DNS + HTTP(S) proxy binary; Handlers run in a Rule Host with an embedded fallback

**Status:** Accepted  
**Date:** 2026-12-01  
**Deciders:** SlopKit maintainers  

## Context

Products under test call third parties (Stripe, SendGrid, Twilio, OAuth providers), and tests need those calls answered by stand-ins without changing the product. We found no existing tool that covers the whole job. The pieces exist separately: CoreDNS rewrite, cert-manager and trust-manager, mitmproxy, Hoverfly, WireMock. Meshes (Istio, Cilium, Linkerd) are too heavy to require in every environment. Research: [`slopkit-test/docs/research/egress-harness.md`](../../../slopkit-test/docs/research/egress-harness.md).

## Decision

- Decoy is **one Rust binary** that is both a DNS server and an HTTP(S) proxy. It mints leaf certificates on demand from the Decoy CA for Intercepted Hosts.
- **Setup Helpers** ship with it: browser proxy configuration, Docker and Kubernetes proxy and DNS settings, and a process wrapper (`decoy run -- curl https://…`) that sets the proxy and CA trust variables (`HTTPS_PROXY`, `SSL_CERT_FILE`, `NODE_EXTRA_CA_CERTS`...).
- Rules and Intercepted Hosts are registered at runtime through an API. Rules are either declarative or Handlers. Handlers use the Cloudflare Workers module shape (`export default { fetch(request, env) }`).
- Handlers run by default in a **Rule Host**: Decoy spawns the user's chosen runtime (Node, Bun, Deno), loads the Handlers from a Decoy npm package, and talks to it over stdio JSON-RPC. This is the same model as Hunt's Step Host, and npm packages work.
- **Embedded Mode** is the fallback: swc strips the TypeScript and QuickJS runs the Handler inside the binary. Only the Decoy SDK and local imports are allowed, with no npm packages. A Handler without npm imports runs unchanged in both modes.

## Alternatives considered

- **Generic interception only, with stub logic in each client.** Every consumer would rebuild a rule engine. **Rejected.**
- **workerd as the Handler runtime.** It is a separate C++ binary configured with Cap'n Proto, not something we can embed. **Rejected.**
- **V8 through deno_core.** Adds roughly 30–40 MB and still has no npm support. **Rejected** in favor of a Rule Host plus a QuickJS fallback.
- **A QuickJS JIT.** No maintained one could be confirmed. **Rejected.**

## Consequences

- Each Handler invocation in Rule Host mode crosses a process boundary. That is acceptable for testing traffic, not for production-scale proxying.
- Clients that ignore the system trust store (Rust `reqwest` with `webpki-roots`, possibly Bun's `fetch`) need an application change or a specific environment variable. Setup Helpers must detect and report this.
- Non-HTTP protocols (SMTP STARTTLS, raw TCP) and clients that connect by IP address are out of scope for v1.
