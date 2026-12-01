# ADR: Declarative Rule matching, in-memory state, buffered bodies

**Status:** Accepted  
**Date:** 2026-12-01  
**Deciders:** SlopKit maintainers  

## Context

The control API registers Intercepted Hosts, Rules and Unmatched Policies at runtime, and tests assert on what was called through the Call Journal. Hunt registers Rules per Scenario, scoped by `baggage`, and parallel Scenarios share one Decoy. The Handler work (C3, C4) will attach code to Rules later.

## Decision

- **Which Rule answers.** All Rules that match are candidates; the highest `priority` wins, and among equals the **newest**. A later Rule overrides an earlier one without deleting it, and deleting it restores the earlier answer. Rules are not consumed by use.
- **Grouping.** Rules carry an optional `label`; `DELETE /rules?label=…` removes a group. Removing an Intercepted Host removes the Rules scoped to exactly that host.
- **Rules need a registered host.** A Rule whose `host` is not an Intercepted Host is refused (`422`), which catches typos early. Bulk creation is all or nothing.
- **Handler seam.** A Rule has `respond` or `handler`. The `handler` value is opaque to the core and goes to a `HandlerRuntime` trait object; with none registered, such Rules are refused with `501`. C3 and C4 implement the trait, so they need no change to matching, the API or the journal.
- **State is in memory.** Hosts, Rules and the journal are lost on restart; only the CA persists. The journal is a bounded ring (`--journal-capacity`). Calls get a sequence number on arrival, so `after=<seq>` is a stable cursor.
- **Bodies are buffered**, up to `--max-body`, so that Rules, Handlers, the journal and passthrough all see the same bytes. The journal stores at most `--journal-body` bytes of each.
- **Tunnelled traffic is not journaled.** Only requests Decoy itself answered or forwarded for an Intercepted Host are calls.
- **Passthrough resolves through the upstream resolver**, never the system resolver (which may be Decoy). In transparent mode the original port is unknown, so it is configured (`--transparent-https-port`, default 443).
- **DNS answers for Intercepted Hosts are complete.** A and AAAA come from `--dns-answer`; every other type, and a family with no address, is answered empty (NODATA) rather than forwarded, so clients cannot discover the real address. The TTL defaults to 1 second so removing a host takes effect quickly.

## Alternatives considered

- **First registered Rule wins** (like most routers). Per-Scenario overrides would need deleting the general Rule first. **Rejected.**
- **Persisting Rules.** Rules are test fixtures owned by whoever registers them; surviving a restart would resurrect stale stubs. **Rejected.**
- **Streaming bodies.** Complicates Rules and journal for traffic that is small in tests. **Deferred;** SSE and large uploads are out of scope for v1.

## Consequences

- Rule evaluation is a linear scan under a read lock; fine for the hundreds of Rules a test run registers, not for thousands.
- Hunt must delete its Rules (by label) at the end of a Scenario; leftovers keep answering.
- Callers that need "the first matching call" must use `after`/`since`, since the journal is global.
