# ADR: Setup Helpers trust a bundle of public roots plus the Decoy CA, and turn on Node's env proxy

**Status:** Accepted  
**Date:** 2026-12-02  
**Deciders:** SlopKit maintainers  

## Context

Setup Helpers (`decoy run`, browser, Docker, Kubernetes) have to make a client both reach Decoy and trust the Decoy CA. Two things are easy to get wrong, and both showed up while building the demo product:

- `SSL_CERT_FILE` does not add a root, it *replaces* where OpenSSL, Go and rustls with the platform verifier read their roots. Pointing it at the Decoy CA alone makes the client trust Decoy and nothing else. Every other HTTPS host the product calls (an identity provider, a CDN, a tunnelled real API) then fails verification, even though the proxy tunnels it untouched. We reproduced this with curl: the Decoy CA alone gives an error for `https://example.com/`, the bundle gives `200`.
- Node 24 (and fetch in it) ignores `HTTPS_PROXY` unless `NODE_USE_ENV_PROXY=1`. Without it, the client silently talks to the real service.

## Decision

- `SSL_CERT_FILE` (and the variables with the same replace semantics: `REQUESTS_CA_BUNDLE`, `CURL_CA_BUNDLE`, `GIT_SSL_CAINFO`, `AWS_CA_BUNDLE`, `PIP_CERT`, `CARGO_HTTP_CAINFO`, `NPM_CONFIG_CAFILE`) point at **a bundle of public roots plus the Decoy CA**, written to `<state-dir>/ca-bundle.pem`. The roots come from `SSL_CERT_FILE` or `NIX_SSL_CERT_FILE` if set, then the usual distro paths, then the platform trust store; failing to find any is an error, never a silent fall back to the CA alone.
- Variables with *add* semantics (`NODE_EXTRA_CA_CERTS`, `DENO_CERT`) get the Decoy CA alone.
- Every helper sets `NODE_USE_ENV_PROXY=1` along with `HTTPS_PROXY`, `HTTP_PROXY` and `NO_PROXY` (with loopback appended so the control API stays reachable).
- `decoy run` replaces itself with the command (`exec`), so exit codes and signals are the command's.
- The CA is read from the running Decoy's control API, so a client with a different state directory (a container, another user) trusts the CA that is in use. Local copies are written as `client-ca.pem`, never over `ca.pem`, which must stay paired with the CA's key.
- Chromium gets `--ignore-certificate-errors-spki-list` with the CA's public key hash instead of an NSS database import, so no certificate is installed anywhere. agent-browser uses its own `--proxy` and `--ca-cert`.
- Docker output is a compose override (environment, read-only mounts, `host.docker.internal:host-gateway`); Kubernetes output is two ConfigMaps (CA files, environment) plus pod-spec instructions. Neither runs Decoy for you.

## Consequences

- The bundle is a snapshot of the machine's public roots at the time it was written; it is rewritten on every `decoy run`, but a Docker or Kubernetes copy goes stale like any mounted bundle.
- Setting these variables is global to the command: a client that read `SSL_CERT_FILE` before (a corporate CA bundle) keeps it, because it is the first place roots are looked up.
- Clients that read none of these variables (Rust `reqwest` with `webpki-roots`, Java, pinned certificates) are not helped; the README lists them.
