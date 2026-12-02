# Decoy control API

JSON over HTTP on a separate, localhost-only port (default `127.0.0.1:7411`, `--control-listen`). It can change what Decoy answers, so do not expose it beyond the machine or the pod. There is no authentication in v1.

Vocabulary is in [`CONTEXT.md`](../CONTEXT.md). Errors are `{"error": "…"}` with a fitting status: `400` malformed query, `404` unknown id or host, `422` a body that parses but is invalid, `501` a Handler Rule with no Handler runtime.

| Endpoint | |
|---|---|
| `GET /health` | `{"status":"ok"}` |
| `GET /info` | version and the addresses Decoy is listening on |
| `GET /ca`, `GET /ca.pem` | the Decoy CA certificate, PEM (`application/x-pem-file`) |
| `GET /hosts`, `POST /hosts` | list / add Intercepted Hosts |
| `GET /hosts/{name}`, `PUT /hosts/{name}`, `DELETE /hosts/{name}` | read / upsert / remove one |
| `GET /rules`, `POST /rules`, `DELETE /rules` | list / create / bulk delete Rules |
| `GET /rules/{id}`, `DELETE /rules/{id}` | read / delete one Rule |
| `GET /calls`, `DELETE /calls`, `GET /calls/{id}` | query / clear the Call Journal, read one call |
| `POST /reset` | delete every Rule and clear the Call Journal; hosts stay |

## Intercepted Hosts

A host name Decoy takes over: its DNS answers point at Decoy and its HTTP(S) traffic is answered by Decoy. `*.example.com` covers every name below `example.com` (not `example.com` itself). IP addresses cannot be Intercepted Hosts. Names are lowercased.

```http
POST /hosts
{ "name": "api.stripe.com", "unmatched": "fail" }
```

`unmatched` is the [Unmatched Policy](#unmatched-policy), either a shorthand string or an object. Without it the policy is `fail`. The call returns `201` with the host, or `200` when the host already existed and only its policy changed. `PUT /hosts/{name}` does the same with the name in the path (`{"unmatched": …}` body, optional). `DELETE /hosts/{name}` removes the host and every Rule scoped to exactly that name, and answers `{"removed": "…", "rules_removed": n}`. DNS stops answering for it immediately; clients that cached the answer keep Decoy's address until the TTL (default 1 second) runs out.

### Unmatched Policy

What Decoy does with an intercepted request that no Rule matches.

| Policy | Behaviour |
|---|---|
| `{"policy":"fail"}` | Answer `502` with a JSON body that names the host, method and path and says how to fix it. `{"policy":"fail","status":501}` picks another 4xx/5xx status. |
| `{"policy":"passthrough"}` | Forward the request to the real host and relay its answer. |
| `{"policy":"default","response":{…}}` | Answer with the canned response (same shape as a Rule's `respond`). Without `response`: `200` with `{}`. |

Shorthand strings `"fail"`, `"passthrough"`, `"default"` are accepted wherever a policy is.

Passthrough resolves the real address through the upstream resolver (`--upstream-dns`), never through Decoy's own DNS, so it cannot loop. It connects to the CONNECT target's port in proxy mode, and to `--transparent-https-port` (default 443) or `--transparent-http-port` (default 80) in transparent mode. It verifies the real service's certificate against the platform trust store plus any `--upstream-ca` files. If the real service is unreachable the answer is a `502` whose body says why; the Call Journal entry carries the same text in `error`.

## Rules

A Rule matches intercepted requests and decides the answer.

```http
POST /rules
{
  "label": "scenario-42",
  "host": "api.stripe.com",
  "method": "POST",
  "path": { "prefix": "/v1/payment_intents" },
  "headers": [ { "name": "baggage", "contains": "scenario=42" } ],
  "priority": 0,
  "respond": {
    "status": 402,
    "headers": { "x-request-id": "req_123" },
    "json": { "error": { "code": "card_declined" } },
    "delay_ms": 150
  }
}
```

→ `201` with the Rule, including its `id` (`r1`, `r2`, …), `created_at` and `hits`. A JSON array of Rules creates them all or none (`201 {"rules":[…]}`).

| Field | Meaning |
|---|---|
| `label` | Free text. Groups Rules so they can be deleted together, e.g. one label per Scenario. |
| `host` | An Intercepted Host name (or wildcard entry) that must already be registered, else `422`. Omit to match every Intercepted Host. |
| `method` | One method or a list, case-insensitive. Omit for any. |
| `path` | `{"exact": "/a"}`, `{"prefix": "/a/"}` or `{"glob": "/a/*/b"}`. Matches the path without the query. In a glob, `*` stays within one segment, `**` crosses segments, `?` is one character. Omit for any. |
| `headers` | All conditions must hold. `{"name":"x"}` requires the header, `equals` compares the whole value, `contains` is a substring match (use it for `baggage`). Names are case-insensitive. |
| `priority` | Integer, default 0. |
| `respond` | The declarative answer: see below. |
| `handler` | Code that computes the answer: `{"module": "path.ts", "env": {…}, "mode": "host"}`, see [Rule Host protocol](rule-host-protocol.md). Exactly one of `respond` and `handler` is required. A Decoy with no Handler runtime refuses it with `501`; a missing module is `422`. |

**Which Rule answers.** Among all Rules that match, the highest `priority` wins, and among equals the newest. So a later Rule overrides an earlier one without deleting it: delete it (or its label) to go back.

**`respond`:**

| Field | |
|---|---|
| `status` | Default 200. 1xx is refused. |
| `headers` | Object of name → string or list of strings (several values, e.g. `set-cookie`). |
| `body` | UTF-8 text. |
| `body_base64` | Binary body. |
| `json` | Any JSON value. Sent as the body, with `content-type: application/json` unless you set one. |
| `delay_ms` | Wait before answering. |

At most one of `body`, `body_base64` and `json`. Decoy adds `x-decoy-outcome` (`rule`, `fail`, `passthrough`, `default`) to every answer it gives, and `x-decoy-rule: <id>` when a Rule answered.

### Listing and deleting

* `GET /rules` lists all Rules, in creation order. Filters: `?label=…`, `?host=…`.
* `DELETE /rules/{id}` deletes one.
* `DELETE /rules?label=scenario-42` deletes every Rule with that label; `?host=…` those scoped to that host; both together are ANDed. `{"removed": n}`.
* `DELETE /rules` with no filter is refused with `400`. `DELETE /rules?all=true` deletes every Rule.

## Call Journal

Every intercepted request and the answer Decoy gave. Traffic that was only tunnelled (a CONNECT to a host that is not intercepted) is not journaled. The journal lives in memory and keeps the newest `--journal-capacity` calls (default 10 000).

```http
GET /calls?host=api.stripe.com&header=baggage:scenario=42&since=2026-12-01T10:00:00Z
```

```json
{
  "count": 1,
  "calls": [
    {
      "id": "c17", "seq": 17,
      "time": "2026-12-01T10:00:03.412Z",
      "mode": "proxy", "scheme": "https",
      "host": "api.stripe.com", "method": "POST",
      "path": "/v1/payment_intents", "query": "expand=x",
      "request":  { "headers": { "baggage": "scenario=42" }, "body": "amount=100", "body_size": 10 },
      "response": { "status": 402, "headers": { "content-type": "application/json", "x-decoy-rule": "r3" },
                    "body": "{\"error\":…}", "body_size": 41 },
      "rule_id": "r3",
      "outcome": "rule",
      "duration_ms": 151
    }
  ]
}
```

* `mode` is `proxy` for explicit proxy traffic (CONNECT or absolute-form) and `transparent` for traffic that arrived through Decoy's DNS answer. `host` is the CONNECT target in proxy mode and the SNI (or `Host` header for plain HTTP) in transparent mode.
* `outcome` is `rule` or the Unmatched Policy applied. `rule_id` is null unless a Rule answered. `error` appears when a passthrough or Handler failed.
* Header names are lowercased; repeated headers are joined with `, `.
* Bodies appear as `body` (UTF-8 text) or `body_base64` (binary), plus `body_size` and, when cut at `--journal-body` bytes (default 1 MiB), `body_truncated: true`. Requests larger than `--max-body` (default 16 MiB) are refused with `413` (and journaled).
* Calls are numbered in arrival order (`seq`), even when a slow call finishes after a later fast one.

**Filters** (all ANDed): `host`, `method`, `path` (exact), `path_prefix`, `rule` (Rule id), `outcome`, `header=name:substring` (repeatable; `header=name` only requires the header; matches request headers), `since` (RFC 3339 timestamp or Unix milliseconds), `after` (a `seq` or id such as `c17`: only later calls — a cursor for "what happened since I last looked"), `limit` (default 1000; the newest `limit` matches are returned, oldest first), `bodies=false` (leave bodies out).

* `GET /calls/{id}` returns one call (`c17` or `17`).
* `DELETE /calls` clears the journal, or only the calls that match the same filters (`DELETE /calls?host=api.stripe.com`). `{"removed": n}`.

## Using the API from tests

```bash
decoy=http://127.0.0.1:7411
curl -s -X POST $decoy/hosts -d '{"name":"api.stripe.com"}'
curl -s -X POST $decoy/rules -d '{"label":"s1","host":"api.stripe.com","respond":{"status":200,"json":{"id":"pi_1"}}}'
# … run the product …
curl -s "$decoy/calls?host=api.stripe.com&header=baggage:scenario=s1" | jq '.count'
curl -s -X DELETE "$decoy/rules?label=s1"
```

## Seam for Handlers

`handler.rs` defines the `HandlerRuntime` trait. A Rule's `handler` value is opaque to the core: Decoy hands it and the buffered request to the registered runtime and sends back what it returns (a `CompiledResponse`). C3 (Rule Host over stdio JSON-RPC) and C4 (Embedded Mode) implement the trait and register with `Decoy::start_with_handlers`. Handler results are journaled like any other (`outcome: "rule"`, with `rule_id`); a failing Handler answers `502` and sets `error`.
