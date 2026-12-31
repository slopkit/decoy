{
  description = "Decoy's Rig workspace: the `decoy` layer";

  # The workspace helper composes `rig.layers.base` (always) and the layers
  # under `layers/`. Another workspace takes the layer as an input with
  # `?dir=rig/layers/decoy`.
  inputs = {
    rig.url = "git+https://gitlab.techtailors.net/slopkit/rig?ref=main";
    nixpkgs.follows = "rig/nixpkgs";
  };

  outputs =
    { rig, nixpkgs, ... }:
    let
      workspace = rig.lib.workspace {
        self = ./.;
        inherit rig nixpkgs;
      };
      system = "x86_64-linux";
      pkgs = nixpkgs.legacyPackages.${system};
      layer = workspace.rig.layers.decoy;
    in
    {
      inherit (workspace)
        layers
        packages
        crossTargets
        crossPackages
        ;
      inherit (workspace) rig;

      # The layer builds with Rig's nixpkgs, which is not the one of ../flake.nix.
      checks.${system}.decoy-layer = pkgs.runCommand "check-layer-decoy" { } ''
        "${workspace.packages.${system}.layers-decoy-root}/bin/decoy" --version
        test -f "${layer.secrets.DECOY_SDK.default}/host.mjs"
        skill="${(builtins.head layer.skills).path}"
        test -f "$skill/SKILL.md"
        # Every file the skill links to is in it.
        grep -oE '\]\([^)]+\)' "$skill/SKILL.md" | sed 's/^](//; s/)$//' | while read -r file; do
          test -f "$skill/$file" || { echo "SKILL.md links to $file, which is missing" >&2; exit 1; }
        done
        touch "$out"
      '';
    };
}
