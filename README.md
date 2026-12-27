# Decoy

[![AI:X, written by AI](https://img.shields.io/badge/AI-EXECUTE-grey?style=flat&logoSize=auto&labelColor=13171f)](https://wito.dev/blog/my-ai-philosophy)

Decoy answers calls to third-party APIs, such as `api.stripe.com`, with Rules you register at runtime, and records every call. Applications are not changed.

[![Decoy: stand-ins for third-party APIs](https://decoy.slopkit.dev/og-image.png)](https://decoy.slopkit.dev/)

![decoy fails an unmatched call with 502, then answers a registered Rule with 402](assets/demo.gif)

Decoy is one binary: a DNS server and an HTTP(S) proxy with its own certificate authority. Clients reach it as an explicit proxy, or through DNS and transparent TLS.

## Install

Requires Linux on x86-64 and `curl`. The release binary is self-extracting and needs no Nix.

```console
$ curl -fsSL https://decoy.slopkit.dev/install.sh | sh
$ decoy --version
decoy 0.2.0
```

The script installs to `~/.local/bin`. `decoy update` moves to the newest stable release.

## Answer your first call

Start Decoy and name the host to intercept. It listens on ports 7411, 7412, 7413 and 5300.

```console
$ decoy serve --intercept api.stripe.com &
```

Register a Rule on the control API, then call the host through `decoy run`, which sets the proxy and trusts the Decoy CA for one command:

```console
$ curl -s -X POST http://127.0.0.1:7411/rules -d '{
  "host": "api.stripe.com", "method": "POST",
  "path": {"prefix": "/v1/payment_intents"},
  "respond": {"status": 402, "json": {"error": {"code": "card_declined"}}}
}'
$ decoy run -- curl -s -X POST https://api.stripe.com/v1/payment_intents -d amount=1000
{"error":{"code":"card_declined"}}
```

The call never leaves the machine. `curl http://127.0.0.1:7411/calls` returns the Call Journal.

## Documentation

- [Answer your first call](https://decoy.slopkit.dev/start/): the full walkthrough, with expected output.
- [docs/guide.md](docs/guide.md): ports and flags, trusting the CA, transparent mode, Handlers, limits and releasing.
- [docs/api.md](docs/api.md): the control API.
- [docs/setup-helpers.md](docs/setup-helpers.md): `decoy setup` for browsers, Docker and Kubernetes.
- [CONTEXT.md](CONTEXT.md): the vocabulary.

## Status

Pre-alpha. Rules, hosts and the journal live in memory; only the CA persists. The control API has no authentication, so keep it on localhost.

## Telemetry

Each `decoy` command sends one anonymous usage event to [SlopKit Analytics](https://analytics.slopkit.dev). The first run prints a notice.

- Collected: an anonymous installation ID, the command name (such as `ca export`), exit code, duration, Decoy version, OS and architecture, and whether it ran in CI.
- Never collected: arguments, paths, file contents, environment variables, tokens or secrets, user identity, or anything Decoy intercepts.

Turn it off with `decoy analytics off`, or set `DO_NOT_TRACK=1` or `SLOPKIT_ANALYTICS=off`. `decoy analytics` prints the current setting.

## License

[EUPL-1.2](LICENSE)
