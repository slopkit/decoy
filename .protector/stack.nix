# Consumer Policy Stack. Pins the SlopKit Rust, Nix and GitLab CI Policy Bundles, the
# backend adapters that drive them, and the Protector CLI itself. Self-hosted
# GitLab shorthands name the host: `gitlab:<host>/<path>`. A floating rev is
# rejected by design; bump a `rev` here (or run `protector upgrade`) to move.
{
  bundles.slopkit-rust = {
    repo = "gitlab:gitlab.techtailors.net/slopkit/protector-rules";
    subdir = "packs/rust";
    pin = "=0.1.6";
  };
  bundles.slopkit-nix = {
    repo = "gitlab:gitlab.techtailors.net/slopkit/protector-rules";
    subdir = "packs/nix";
    pin = "=0.1.1";
  };
  bundles.slopkit-gitlab = {
    repo = "gitlab:gitlab.techtailors.net/slopkit/protector-rules";
    subdir = "packs/gitlab";
    pin = "=0.1.4";
  };

  # The CLI the generated wrapper resolves. Published to Attic by Protector CI.
  protector = {
    url = "gitlab:gitlab.techtailors.net/slopkit/protector";
    rev = "12dbae73dbe090fe4e6b134999ba6b2d23e6e9fb";
  };

  backends.clippy = {
    url = "gitlab:gitlab.techtailors.net/slopkit/protector-backends/protector-adapter-clippy";
    rev = "51198f74540962531d0d21cf9c6a1dfb35d56da2";
  };
  backends.rustfmt = {
    url = "gitlab:gitlab.techtailors.net/slopkit/protector-backends/protector-adapter-rustfmt";
    rev = "ff72269c32e1282f5f2617fdcb081cdfa2ac6035";
  };
  backends.cargo-deny = {
    url = "gitlab:gitlab.techtailors.net/slopkit/protector-backends/protector-adapter-cargo-deny";
    rev = "ad5af7574a8c10ee7f345ea0da15f9ee6c132adf";
  };
  backends.cargo-machete = {
    url = "gitlab:gitlab.techtailors.net/slopkit/protector-backends/protector-adapter-cargo-machete";
    rev = "693768092f1e5f32863381759088b93e1ed4e880";
  };
  backends.nixfmt = {
    url = "gitlab:gitlab.techtailors.net/slopkit/protector-backends/protector-adapter-nixfmt";
    rev = "68b521bbef3de66b1c5b8a77cfd96c9258fce9b4";
  };
  backends.statix = {
    url = "gitlab:gitlab.techtailors.net/slopkit/protector-backends/protector-adapter-statix";
    rev = "6dc3a0065a2247774bb142f2c1c787c6b2836bb5";
  };
  backends.deadnix = {
    url = "gitlab:gitlab.techtailors.net/slopkit/protector-backends/protector-adapter-deadnix";
    rev = "15d3480a422df3fba126693766a2212697ee36a2";
  };
  backends.shellcheck = {
    url = "gitlab:gitlab.techtailors.net/slopkit/protector-backends/protector-adapter-shellcheck";
    rev = "6be2b352c1802b78865498d96e8fbbc8d1713f45";
  };
  backends.gitlab-ci = {
    url = "gitlab:gitlab.techtailors.net/slopkit/protector-backends/protector-adapter-gitlab-ci";
    rev = "10a61397892c45df2f69a79707cc52228e02c259";
    dependsOn = [ "shellcheck" ];
  };
}
