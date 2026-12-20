# The `decoy` CLI and the @slopkit/decoy SDK. `callPackage`-able on its own, so
# other repos (the Rig `decoy` layer) can build them from a checkout of this one
# without evaluating its flake.
{ lib, rustPlatform, stdenvNoCC, pkg-config, aws-lc }:
let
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
    version = "0.1.0";
    src = rustSrc;
    cargoLock = {
      lockFile = root + "/Cargo.lock";
      # Git dependencies need their source hash.
      outputHashes."slopkit-analytics-0.2.0" = "sha256-w8GvV1uW2EzX3vy4Meig1Y49NgWxzBvVACzT4Z7Oqro=";
    };
    cargoBuildFlags = [ "--package" "decoy" ];
    # The telemetry client's TLS stack (reqwest, aws-lc-sys) links the system
    # AWS-LC instead of building its vendored copy.
    nativeBuildInputs = [ pkg-config ];
    buildInputs = [ aws-lc ];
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
    version = "0.1.0";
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
