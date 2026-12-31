# Layer: the `decoy` CLI (DNS server and HTTP(S) proxy that answers
# third-party traffic with Rules) and its Handler SDK, built from this
# repository, so the layer is always the version it is read from.
{ pkgs, ... }:
let
  repo = ../../..;
  built = pkgs.callPackage (repo + "/nix/package.nix") { };
  # @slopkit/decoy for products that do not install it from npm: link it with
  # `ln -s "$DECOY_SDK" node_modules/@slopkit/decoy`.
  decoySdk = "${built.decoy-sdk}/lib/node_modules/@slopkit/decoy";

  # The decoy skill: SKILL.md from this layer plus Decoy's own README and docs.
  decoySkill = pkgs.runCommand "decoy-skill" { } ''
    mkdir -p "$out/docs"
    cp ${./SKILL.md} "$out/SKILL.md"
    cp ${repo + "/README.md"} "$out/README.md"
    cp ${repo + "/CONTEXT.md"} "$out/CONTEXT.md"
    cp ${repo + "/docs"}/*.md "$out/docs/"
  '';
in
{
  description = "SlopKit Decoy: the `decoy` CLI, a DNS server and HTTPS proxy that answers third-party traffic with Rules, and the @slopkit/decoy Handler SDK.";

  # What `rig publish` archives: the layer needs the rest of the repository,
  # whose flake has this layer as `layer`.
  source = repo;

  packages = [ built.decoy ];

  skills = [
    {
      name = "decoy";
      path = "${decoySkill}";
    }
  ];

  secrets = {
    DECOY_SDK = {
      description = "The @slopkit/decoy Handler SDK: link it into node_modules when the product does not install it";
      required = false;
      default = decoySdk;
    };
    DECOY_CONTROL = {
      description = "Decoy control API that \`decoy run\` talks to (default http://127.0.0.1:7411)";
      required = false;
    };
  };

  sandbox = {
    fs.writeAllow = [
      "/workspace"
      "/home/agent"
    ];
  };

  files."AGENTS.md" = {
    source = ./AGENTS.md;
    mergeable = true;
  };
}
