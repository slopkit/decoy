# SlopKit Decoy

Decoy intercepts a process's or environment's DNS and HTTP(S) traffic and answers it according to Rules that can be registered at runtime. It sends calls to third-party services to stand-ins without changing the application.

## Language

**Intercepted Host**:
A hostname whose DNS answers and HTTP(S) traffic Decoy takes over. Every other hostname resolves and connects normally.
_Avoid_: override, spoofed host, target

**Rule**:
A registered behavior that matches intercepted requests (by host, path, method, headers) and decides the response: a fixed answer, a handler that computes one, forwarding to the real service, or failure.
_Avoid_: mock, mapping, route, stub

**Handler**:
The code part of a Rule, written as a Workers-style module that receives a request and returns a response.
_Avoid_: script, worker, function

**Rule Host**:
The process, running in whatever JavaScript runtime the user chooses, where Handlers run with full npm package support.
_Avoid_: worker, sidecar, plugin process

**Embedded Mode**:
Running Handlers inside Decoy itself, with no external runtime, at the cost of npm package support.
_Avoid_: lite mode, fallback mode, standalone mode

**Unmatched Policy**:
What Decoy does with an intercepted request that no Rule matches: fail, forward to the real service, or answer with a default. It is set per Intercepted Host.
_Avoid_: default rule, fallthrough

**Call Journal**:
The record of every intercepted request and the response Decoy gave, which others query to assert on what was called.
_Avoid_: log, history, recording

**Proxy Mode**:
Reaching Decoy by configuring the client to use it as an HTTP(S) proxy (`HTTPS_PROXY`). Intercepted Hosts are answered by Decoy; other hosts are tunnelled untouched.
_Avoid_: forward mode, explicit mode

**Transparent Mode**:
Reaching Decoy through its DNS: the client resolves an Intercepted Host to Decoy's address and connects straight to Decoy's TLS port, with no proxy setting on the client.
_Avoid_: reverse mode, DNS mode

**Decoy CA**:
The certificate authority Decoy uses to answer HTTPS for Intercepted Hosts. Clients must trust it.
_Avoid_: root cert, MITM cert, test CA

**Setup Helper**:
A Decoy-provided way to point a client at Decoy and make it trust the Decoy CA: for example a browser configuration, Docker or Kubernetes settings, or wrapping a single command.
_Avoid_: installer, integration, plugin
