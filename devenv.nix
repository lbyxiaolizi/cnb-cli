{pkgs, ...}: {
  languages = {
    nix.enable = true;
    shell.enable = true;

    rust = {
      enable = true;
      channel = "nightly";
      components = [
        "rustc"
        "cargo"
        "clippy"
        "rustfmt"
        "rust-analyzer"
        "rust-src"
      ];
      cranelift.enable = pkgs.stdenv.hostPlatform.isLinux;
      wild.enable = pkgs.stdenv.hostPlatform.isLinux;
    };
  };

  git-hooks.hooks = {
    alejandra = {
      enable = true;
      excludes = ["^Cargo\\.nix$"];
    };
    statix.enable = true;
    deadnix.enable = true;
    rustfmt.enable = true;
    clippy.enable = true;
  };

  packages = [
    pkgs.actionlint
    pkgs.alejandra
    pkgs.cargo-pretty
    pkgs.crate2nix
    pkgs.deadnix
    pkgs.statix
  ];

  files = let
    mcpServers.devenv = {
      command = "devenv";
      args = ["mcp"];
    };
  in {
    ".mcp.json".json = {inherit mcpServers;};
    ".agents/plugins/devenv/plugin.json".json.name = "devenv";
    ".agents/plugins/devenv/mcp_config.json".json = {inherit mcpServers;};
  };

  enterTest = ''
    rustc --version
    cargo --version
    which cargo-pretty
    crate2nix --version
    rustfmt --version
    clippy-driver --version
    rust-analyzer --version
    nixd --version
    alejandra --version
    statix list > /dev/null
    deadnix --version
    bash-language-server --version
    shellcheck --version
    shfmt --version
    actionlint -version
  '';
}
