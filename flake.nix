{
  description = "SlopKit Decoy: the `decoy` CLI and the @slopkit/decoy Handler SDK";

  inputs.nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";

  outputs =
    { self, nixpkgs, ... }:
    let
      systems = [
        "x86_64-linux"
        "aarch64-linux"
      ];
      forAllSystems = f: nixpkgs.lib.genAttrs systems (system: f nixpkgs.legacyPackages.${system});
    in
    {
      # The Rig layer, for a workspace that has this repository as an archive
      # (`rig publish`). From git, take `?dir=rig/layers/decoy`: it has no inputs.
      layer = import ./rig/layers/decoy;

      packages = forAllSystems (
        pkgs:
        let
          built = pkgs.callPackage ./nix/package.nix { };
        in
        {
          inherit (built) decoy decoy-sdk;
          default = built.decoy;
          # What a release ships (cram.toml): the same binary with only the
          # shared libraries it loads, 10.5 MB less to download.
          decoy-slim = pkgs.callPackage ./nix/slim-closure.nix { package = built.decoy; };
          # Docker Compose and a cluster in a VM. Not a flake check: it needs KVM.
          containers-test = pkgs.callPackage ./nix/containers-test.nix { inherit (built) decoy; };
        }
      );

      # `decoy --version` from the release closure, with nothing else in the store.
      checks = forAllSystems (pkgs: {
        decoy-slim-starts = self.packages.${pkgs.stdenv.hostPlatform.system}.decoy-slim.tests.starts;
      });
    };
}
