# ADR: The release is optimized as one unit and keeps `opt-level = 3`

**Status:** Accepted  
**Date:** 2027-01-01  
**Deciders:** SlopKit maintainers  

## Context

The release download was 10,874,674 bytes; the goal is under 10,000,000 with no loss of speed. The release profile was cargo's default: no link-time optimization, 16 codegen units. Of the download, 4,927,872 bytes are `decoy` itself, 3,788,432 cram's launcher, 1,539,700 the four glibc libraries, 532,078 cram's bwrap and proot, and 81,227 `libgcc_s`.

Each setting below was built and measured: the size as the compressed store path in the artifact (zstd 19), the speed with `decoy serve` under load (a Rule over HTTP, HTTPS and HTTP/2, a Handler in Embedded Mode, registering TypeScript Handlers) and the short commands, before and after alternating.

| setting | download | speed |
|---|---:|---|
| `lto = true`, 16 codegen units | -341,125 B | `serve` 6 to 10 % fewer CPU cycles |
| `lto = true`, `codegen-units = 1` | -696,027 B | `serve` 10 to 13 % fewer CPU cycles, Embedded Mode level |
| `lto = "thin"` | -76,651 B | not measured |
| `codegen-units = 1` without LTO | -536,574 B | not measured |
| relative relocations packed (`-z pack-relative-relocs`) | -29,239 B | level |
| QuickJS at `-O2` instead of `-O3` | -55,813 B | Embedded Mode Handler 6.5 % more instructions |
| `opt-level = 2` for everything | -183,779 B | Embedded Mode Handler 8.4 % more CPU cycles, registering a Handler 4.6 % more instructions |
| lld `--icf=all` | -9,374 B | not measured |
| lld `-O2` | -5,370 B | not measured |

## Decision

- `[profile.release]` has `lto = true` and `codegen-units = 1`.
- The Nix build links with `-z pack-relative-relocs`. The loader has to know that form; glibc does since 2.36, and the release carries its own glibc.
- `opt-level` stays 3 for Rust and for QuickJS: the smaller settings cost speed in Embedded Mode.
- `panic` stays `unwind`: a panic in one connection's task must not end `decoy serve`.

## Consequences

- The download is 10,158,109 bytes, 716,565 fewer; `bin/decoy` is 11.6 MB instead of 16.1 MB. It is still 158,109 bytes over the goal.
- `decoy serve` needs 6 to 8 % less CPU time for a Rule; `decoy --version` starts 7 % faster; Embedded Mode is unchanged.
- A release build takes about 75 s instead of 35 s. `cargo build` and `cargo test` use the dev profile and are unchanged.
- What is left to reach the goal is outside the profile: `libm.so.6` is 525,596 bytes of the download for the 24 math functions QuickJS imports (glibc's static `libm.a` does not link against a dynamic `libc.so.6`), and cram's bwrap and proot are 532,078 bytes.
