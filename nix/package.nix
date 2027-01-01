# The `decoy` CLI and the @slopkit/decoy SDK. `callPackage`-able on its own, so
# the Rig layer (rig/layers/decoy) and other repos can build them without
# evaluating this repository's flake.
{
  lib,
  buildPackages,
  makeRustPlatform,
  stdenvNoCC,
}:
let
  rust = import ./rust.nix buildPackages;
  rustPlatform = makeRustPlatform {
    cargo = rust;
    rustc = rust;
  };
  root = ../.;
  # The Rust workspace, and the Rule Host script it embeds with include_str!.
  rustSrc = lib.fileset.toSource {
    inherit root;
    fileset = lib.fileset.unions [
      (root + "/Cargo.toml")
      (root + "/Cargo.lock")
      (root + "/crates")
      (root + "/packages/decoy/host.mjs")
    ];
  };
in
{
  # The CLI: `decoy serve`, `decoy run`, `decoy ca`...
  decoy = rustPlatform.buildRustPackage {
    pname = "decoy";
    version = "0.2.0";
    src = rustSrc;
    cargoLock = {
      lockFile = root + "/Cargo.lock";
      # Git dependencies need their source hash.
      outputHashes."slopkit-analytics-0.3.1" = "sha256-4BQd4jjBqKrv/FbV+tPV1hdH/SANthUTe1yLYdNQ9+k=";
    };
    cargoBuildFlags = [
      "--package"
      "decoy"
    ];
    # Relative relocations in the packed form (DT_RELR): .rela.dyn shrinks from
    # 517 kB to 10 kB, 29 kB of the download. The loader has to know the form;
    # glibc does since 2.36, and a release carries its own.
    env.RUSTFLAGS = "-C link-arg=-Wl,-z,pack-relative-relocs";
    # The tests start Decoy, fake origins and Rule Hosts (node, bun, deno); run
    # them in the dev shell (`cargo test`), not in the sandbox.
    doCheck = false;
    meta = {
      description = "DNS server and HTTP(S) proxy that answers third-party traffic with runtime-registered rules";
      license = lib.licenses.mit;
      mainProgram = "decoy";
    };
  };

  # @slopkit/decoy, the Handler SDK and Rule Host, laid out as
  # $out/lib/node_modules/@slopkit/decoy, so a symlink into a product's
  # node_modules (or NODE_PATH) finds it. Plain JavaScript with no
  # dependencies, so there is nothing to build.
  decoy-sdk = stdenvNoCC.mkDerivation {
    pname = "slopkit-decoy-sdk";
    version = "0.2.0";
    src = lib.fileset.toSource {
      root = root + "/packages/decoy";
      fileset = root + "/packages/decoy";
    };
    dontBuild = true;
    installPhase = ''
      dest=$out/lib/node_modules/@slopkit/decoy
      mkdir -p "$dest"
      cp index.js index.d.ts host.mjs package.json "$dest"/
    '';
  };
}
