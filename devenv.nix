{ pkgs, lib, ... }:
{
  languages.rust.enable = true;
  languages.javascript = {
    enable = true;
    package = lib.mkDefault pkgs.nodejs_24;
    bun.enable = true;
  };

  # `cargo test` and local runs in the dev shell never send telemetry.
  env.DO_NOT_TRACK = "1";

  packages = with pkgs; [
    curl
    deno
    git
    jq
  ];

  enterShell = ''
    echo "slopkit/decoy dev shell"
  '';
}
