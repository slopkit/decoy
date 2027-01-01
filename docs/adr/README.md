# Architecture Decision Records

Accepted ADRs for SlopKit Decoy. Vocabulary: [`../../CONTEXT.md`](../../CONTEXT.md).

| ADR | Title |
|---|---|
| [2026-12-01](./2026-12-01-dns-proxy-binary-rule-host-adr.md) | One DNS + HTTP(S) proxy binary; Rule Host with embedded fallback |
| [2026-12-01](./2026-12-01-ca-and-leaf-certificates-adr.md) | One persisted Decoy CA; leaf certificates per SNI for Intercepted Hosts, long-lived |
| [2026-12-01](./2026-12-01-rule-matching-and-journal-adr.md) | Declarative Rule matching, in-memory state, buffered bodies |
| [2026-12-02](./2026-12-02-embedded-mode-swc-quickjs-adr.md) | Embedded Mode: swc_core strips TypeScript, rquickjs runs it, one runtime per request |
| [2026-12-02](./2026-12-02-setup-helpers-trust-bundle-adr.md) | Setup Helpers: `SSL_CERT_FILE` is public roots + Decoy CA; `NODE_USE_ENV_PROXY=1` |
| [2026-12-30](./2026-12-30-release-closure-adr.md) | The release stays a glibc build and ships only the shared libraries it loads |
| [2027-01-01](./2027-01-01-release-profile-adr.md) | The release is optimized as one unit (`lto`, one codegen unit) and keeps `opt-level = 3` |
