# Setup Helpers

Setup Helpers point a client at Decoy and make it trust the Decoy CA. They read the CA from the running Decoy (`--control`, default `http://127.0.0.1:7411`) and fall back to the state directory. See the [ADR](adr/2026-12-02-setup-helpers-trust-bundle-adr.md) for why the trust settings look the way they do.

## `decoy run -- <command>`

Starts the command with the proxy and trust environment, replacing the `decoy` process (the exit code, signals and stdio are the command's own).

```bash
decoy serve --intercept api.stripe.com &
decoy run -- curl https://api.stripe.com/v1/charges
decoy run -- node app.js
decoy run --proxy http://127.0.0.1:7412 --control http://127.0.0.1:7411 -- pytest
```

| Variable | Value |
|---|---|
| `HTTPS_PROXY`, `HTTP_PROXY` (and lowercase) | Decoy's proxy (`--proxy`, `DECOY_PROXY`, default `http://127.0.0.1:7412`) |
| `NO_PROXY` (and lowercase) | your own, plus `localhost,127.0.0.1,::1` |
| `NODE_USE_ENV_PROXY` | `1`. Node 24 ignores `HTTPS_PROXY` without it. |
| `SSL_CERT_FILE`, `REQUESTS_CA_BUNDLE`, `CURL_CA_BUNDLE`, `GIT_SSL_CAINFO`, `AWS_CA_BUNDLE`, `PIP_CERT`, `CARGO_HTTP_CAINFO`, `NPM_CONFIG_CAFILE` | the **bundle**: public roots plus the Decoy CA |
| `NODE_EXTRA_CA_CERTS`, `DENO_CERT` | the Decoy CA alone (these add to the client's own roots) |

The bundle is `<state-dir>/ca-bundle.pem`, rewritten on every run. The public roots come from the first of `SSL_CERT_FILE`, `NIX_SSL_CERT_FILE`, `/etc/ssl/certs/ca-certificates.crt`, `/etc/pki/tls/certs/ca-bundle.crt`, `/etc/ssl/ca-bundle.pem`, `/etc/pki/ca-trust/extracted/pem/tls-ca-bundle.pem`, `/etc/ssl/cert.pem` and a few more that exists, else the platform trust store; Decoy fails with a message if it finds none. `decoy ca bundle` writes the bundle and prints its path. A copy of the CA the client trusts is `<state-dir>/client-ca.pem`. Decoy warns when nothing listens at the proxy address.

Clients that ignore all of this (Rust `reqwest` with `webpki-roots`, pinned certificates, Java without a trust store import) still reject the Decoy CA; see the README.

## `decoy setup browser`

```bash
decoy setup browser                          # Chromium flags
decoy setup browser --format agent-browser   # --proxy ... --ca-cert ...
decoy setup browser --format agent-browser-env
```

Chromium flags: `--proxy-server`, `--proxy-bypass-list=<-loopback>` (so localhost goes through too; drop it to reach a local app directly) and `--ignore-certificate-errors-spki-list=<hash of the Decoy CA's public key>`, which makes Chromium accept certificates chaining to the Decoy CA without installing it in the NSS store. For Firefox or a system-wide install, import `client-ca.pem` yourself. For agent-browser, `--proxy` and `--ca-cert` (or `AGENT_BROWSER_PROXY`, `AGENT_BROWSER_CA_CERT`) do the same; Hunt's `hunt.toml` takes them in the Browser Host `args`.

## `decoy setup docker`

```bash
decoy serve --proxy-listen 0.0.0.0:7412          # reachable from containers
decoy setup docker --service api --service web --no-proxy db,cache --out decoy-docker
docker compose -f compose.yaml -f decoy-docker/compose.decoy.yaml up
```

Writes `ca.pem`, `ca-bundle.pem` and `compose.decoy.yaml` into `--out`. The override gives each named service the proxy environment (default proxy `http://host.docker.internal:7412`, change with `--proxy`), mounts the two files read-only at `/etc/decoy/` and adds `host.docker.internal:host-gateway` so the name resolves on Linux. The mounts have absolute paths, so generate the files on the machine that runs Compose.

Decoy runs outside the Compose network and cannot resolve the names of its services. The services you name with `--service` call each other directly; list the others they call over HTTP with `--no-proxy`.

## `decoy setup kubernetes`

```bash
decoy setup kubernetes --namespace shop --proxy http://decoy.shop.svc:7412 | kubectl apply -f -
```

Prints two ConfigMaps: `decoy-ca` (`ca.pem`, `ca-bundle.pem`) and `decoy-env` (the variables, with paths under `/etc/decoy`). The header comment shows the `envFrom` and volume to add to a pod spec. `--no-proxy` adds hosts that the pods call without Decoy.

[`deploy/kubernetes/decoy.yaml`](../deploy/kubernetes/decoy.yaml) runs Decoy itself in the cluster, with an image that holds the `decoy` binary. Decoy then resolves the cluster's service names, so the pods reach their neighbours through it. Its control API stays on the pod's loopback. Forward it, so that the ConfigMaps carry the CA that this Decoy made:

```bash
kubectl -n shop port-forward deploy/decoy 7411 &
decoy setup kubernetes --namespace shop | kubectl apply -f -
```

The ConfigMap limit is 1 MiB; a bundle of public roots is about 200 KB.

## What was verified

`nix build .#containers-test -L` ([`nix/containers-test.nix`](../nix/containers-test.nix)) runs both against the real things in a NixOS VM: Docker Compose, and k3s with containerd. It needs KVM. In both, a Node product and `curl` in a container get Decoy's answer for an Intercepted Host over TLS, reach a host that is not intercepted with the public roots, and still reach their neighbours. The first run found that the Compose override mounted empty directories in place of the CA files, which is fixed.

Not tried: Docker Desktop, Podman's Compose, and managed clusters.
