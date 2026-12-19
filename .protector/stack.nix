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
    rev = "540841b1c31f9de49eaa2fc2df5af5ff42e7235b";
  };

  backends.clippy = {
    url = "gitlab:gitlab.techtailors.net/slopkit/protector-backends/protector-adapter-clippy";
    rev = "ea93ea2a91be7f8ba1826a25330e57ad4edce8b7";
  };
  backends.rustfmt = {
    url = "gitlab:gitlab.techtailors.net/slopkit/protector-backends/protector-adapter-rustfmt";
    rev = "d78414658cc8bc535ce62e1dc7997b0f117e0cd4";
  };
  backends.cargo-deny = {
    url = "gitlab:gitlab.techtailors.net/slopkit/protector-backends/protector-adapter-cargo-deny";
    rev = "4481ecf9da1c81b092c43f0245583da283a789f9";
  };
  backends.cargo-machete = {
    url = "gitlab:gitlab.techtailors.net/slopkit/protector-backends/protector-adapter-cargo-machete";
    rev = "59f571b990254b3e734bac13c5e75f97ca52ef85";
  };
  backends.nixfmt = {
    url = "gitlab:gitlab.techtailors.net/slopkit/protector-backends/protector-adapter-nixfmt";
    rev = "90aebd14233f59c663b7f9f420bbd84afe7fe090";
  };
  backends.statix = {
    url = "gitlab:gitlab.techtailors.net/slopkit/protector-backends/protector-adapter-statix";
    rev = "fe226b6f2926e4c3f3dbb9409afae02412a25bd9";
  };
  backends.deadnix = {
    url = "gitlab:gitlab.techtailors.net/slopkit/protector-backends/protector-adapter-deadnix";
    rev = "a62a580cd71a6670da3a0b989eccdc7531b550f1";
  };
  backends.shellcheck = {
    url = "gitlab:gitlab.techtailors.net/slopkit/protector-backends/protector-adapter-shellcheck";
    rev = "590ac89bb295d4fa9e6905bd069ba20bd3b2191e";
  };
  backends.gitlab-ci = {
    url = "gitlab:gitlab.techtailors.net/slopkit/protector-backends/protector-adapter-gitlab-ci";
    rev = "4d3e83db41f6501fe2cc45186f521085ee6c40e4";
    dependsOn = [ "shellcheck" ];
  };
}
