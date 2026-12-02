{ pkgs, lib, ... }:
{
  languages.rust.enable = true;
  languages.javascript = {
    enable = true;
    package = lib.mkDefault pkgs.nodejs_24;
    bun.enable = true;
  };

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
