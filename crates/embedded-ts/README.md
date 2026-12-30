# embedded-ts

Runs TypeScript inside a Rust program, without Node. swc strips the types, QuickJS runs the rest with a time and a memory limit. Nothing is read from the disk or the network: the caller names the modules and says what each import means.

```rust
let mut scripts = Scripts::default();
let file = embedded_ts::erase("hello.ts", "export default (name: string) => `Hello ${name}`;")?;
scripts.add("hello.ts", file.js);
let text = scripts.call("hello.ts", "(module, name) => module.default(name)", &["Ada"], Limits::default(), |line| eprintln!("{line}"))?;
```

`erase` only takes types out, as Node does, and keeps every line where it was. `transpile` also compiles enums and namespaces.

## Who uses it

- Decoy, for Embedded Mode, from this folder.
- Crank, from the registry `slopkit` on Pile.

## Publishing a version

Raise `version` in `Cargo.toml`, merge, then with a Pile token that may release:

```bash
export CARGO_REGISTRIES_SLOPKIT_INDEX=sparse+https://code.slopkit.dev/pkg/slopkit/cargo/
export CARGO_REGISTRY_GLOBAL_CREDENTIAL_PROVIDERS=cargo:token
CARGO_REGISTRIES_SLOPKIT_TOKEN="Bearer $PILE_TOKEN" cargo publish -p embedded-ts --registry slopkit
```

A published version never changes.
