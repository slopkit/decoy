# ADR: The release stays a glibc build and ships only the shared libraries it loads

**Status:** Accepted  
**Date:** 2026-12-30  
**Deciders:** SlopKit maintainers  

## Context

The release is a cram artifact: a launcher plus every Nix store path in the closure of `decoy`. `decoy` is dynamically linked against glibc, so that closure held all of glibc (8.2 MB compressed, most of it locale, i18n and gconv data), gcc's library output (2.5 MB, for `libgcc_s.so.1` alone), libidn2 and libunistring. Of a 23.5 MB download, 11.6 MB were files `decoy` never opens.

A static musl build has a closure of one path and would drop all of it. We measured it: with musl's allocator, `decoy serve` needs 39 % more CPU for a Rule over plain HTTP, 84 % more for a new TLS connection and 51 % more for an Embedded Mode Handler. With mimalloc in place of musl's allocator the process keeps 186 MB resident after Handlers hit their memory limit, where the glibc build returns to 15 MB; the same pair was still slower than glibc in Hunt's server.

## Decision

- The release binary is the glibc build of `nix/package.nix`, unchanged: same compiler, same allocator, same machine code.
- cram packs `.#decoy-slim` (`nix/slim-closure.nix`), whose closure is three store paths: `decoy` itself, a `glibc` path with only the loader, `libc.so.6`, `libm.so.6` and `libnss_compat.so.2`, and nixpkgs' `gcc-…-libgcc` path, which holds only `libgcc_s.so.1`.
- glibc and libgcc stay separate store paths under their own names. cram writes the SBOM and `THIRD_PARTY_NOTICES` from the names of the store paths in an artifact, so both stay listed with their versions.
- The slim build fails when the binary needs a shared library outside that list, or imports a libc function that reads the data left out (`setlocale`, `iconv_open`, `dlopen`).
- The binary in the release has no symbol table. Tests, the dev shell and the Rig layer keep using `.#decoy`.

## Consequences

- The download is 10.5 MB smaller, and the unpacked store 50 MB smaller.
- A panic with `RUST_BACKTRACE=1` prints no frames in a release, and with `RUST_BACKTRACE=full` addresses without function names. Reproduce it with `.#decoy`, which is the same code with symbols.
- A new native dependency that brings a shared library has to be added to `nix/slim-closure.nix`, together with its license notice; the build says so.
- glibc features that need its data files do not work in a release: locales other than `C`, `iconv`, internationalized domain names through `getaddrinfo` (`AI_IDN`), and the NSS modules `db` and `hesiod`. `decoy` uses none of them.
- `nix/slim-closure.nix` is the same file in slopkit/hunt; a fix goes to both.
