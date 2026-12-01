# ADR: One persisted Decoy CA; leaf certificates minted per SNI, only for Intercepted Hosts, valid for decades

**Status:** Accepted  
**Date:** 2026-12-01  
**Deciders:** SlopKit maintainers  

## Context

Decoy answers HTTPS for hostnames it does not own, so clients must trust a CA that Decoy controls (see the [binary ADR](./2026-12-01-dns-proxy-binary-rule-host-adr.md)). The hostnames change at runtime, so certificates cannot be issued ahead of time. Hunt also shifts the clock of the product under test with Jetlag, in either direction, and TLS clients check certificate validity against that shifted clock.

## Decision

- The **Decoy CA** is generated on first use (ECDSA P-256, self-signed) and persisted in the state directory (`ca.pem`, and `ca-key.pem` with mode 0600). It is reloaded on every start, so an exported CA stays valid across restarts and a stack can distribute it once.
- **Leaf certificates** are minted in the TLS handshake from the SNI, cached by lowercase host name for the life of the process, and only for names that are Intercepted Hosts at that moment. A handshake for any other name fails, so Decoy never vouches for hosts it is not standing in for.
- Both CA and leaves are valid from 2020-01-01, the CA until 2100 and leaves until 2099. A client whose clock Jetlag moved forward by years, or back to the start of the project, still accepts them.
- TLS uses rustls with the `ring` provider and rcgen. No OpenSSL, no CMake.
- Leaves carry one SAN (the host) and `serverAuth`. No name constraints on the CA, because the allowed names change at runtime.

## Alternatives considered

- **One certificate with a fixed SAN list**, reissued when the host list changes. Needs a restart or hot reload on every change. **Rejected.**
- **A new CA per run.** Every consumer would have to re-fetch and re-trust it, and restarts would break clients that cached the PEM. **Rejected.**
- **Short-lived leaves** (the usual practice). They break as soon as a Jetlag Offset passes the expiry. **Rejected.**
- **Name constraints** limiting the CA to Intercepted Hosts. Client support is uneven and the list is dynamic. **Deferred.**

## Consequences

- Anyone who can read `ca-key.pem` can forge certificates for clients that trust the CA. It must stay in the state directory and the CA must never be trusted outside test environments.
- Long validity is deliberate and only acceptable because the CA is test-only.
- Leaf minting happens synchronously in the handshake (sub-millisecond for P-256); the first request to a new host pays it once.
