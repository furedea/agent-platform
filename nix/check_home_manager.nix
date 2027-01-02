{ self, pkgs }:
let
  inherit (pkgs) lib;
  packages = self.packages.${pkgs.stdenv.hostPlatform.system};
  # Evaluate only the module's Home Manager interface, without a second nixpkgs input.
  evaluate =
    settings:
    (lib.evalModules {
      specialArgs = { inherit pkgs; };
      modules = [
        self.homeManagerModules.default
        {
          options = {
            assertions = lib.mkOption { type = lib.types.listOf lib.types.attrs; };
            home = {
              homeDirectory = lib.mkOption { default = "/home/example"; };
              packages = lib.mkOption { type = lib.types.listOf lib.types.package; };
              sessionVariables = lib.mkOption { type = lib.types.attrsOf lib.types.str; };
            };
            xdg.configFile = lib.mkOption { type = lib.types.attrsOf (lib.types.attrsOf lib.types.str); };
          };
          config.services.agent-platform = {
            enable = true;
            appLogin = "example-app";
            trustedOwners = [ "org" ];
          }
          // settings;
        }
      ];
    }).config;
  defaults = evaluate { };
  configured = evaluate {
    workflows.enable = true;
    privateKeyPath = "/run/keys/issuer.pem";
    stepUpMintCommand = [
      "/bin/mint"
      "{private_key_path}"
      "{repository}"
      "{token_dir}"
    ];
    autoMerge = {
      enable = true;
      allowedPrTypes = [
        "docs"
        "test"
      ];
      requiredLabels = [ "ready" ];
      blockedLabels = [ "hold" ];
      blockedRepositories = [ "org/private" ];
      blockedPaths = [ "docs/private/**" ];
    };
  };
  valid = cfg: lib.all (item: item.assertion) cfg.assertions;
  gateway = cfg: cfg.xdg.configFile."agent-platform/github_gateway.json".text;
  policy = configured.xdg.configFile."agent-platform/auto_merge.json".text;
  rendered = (builtins.fromJSON (gateway configured)).gateway;
in
assert valid defaults && valid configured;
assert builtins.elem packages.pr-digest defaults.home.packages;
assert
  !(valid (evaluate {
    autoMerge.enable = true;
  }));
assert !(builtins.fromJSON (gateway defaults)).gateway.auto_merge.enabled;
assert !(defaults.xdg.configFile ? "agent-platform/auto_merge.json");
assert rendered.auto_merge == builtins.fromJSON policy;
assert rendered.auto_merge.blocked_repositories == [ "org/private" ];
assert builtins.elem "/run/keys/issuer.pem" rendered.step_up.mint_command;
assert configured.home.sessionVariables.T3CODE_WORKFLOWS == "${packages.t3-workflows}";
pkgs.runCommand "agent-platform-config" { } ''
  ${lib.getExe packages.gh-gw} config validate --config ${pkgs.writeText "github_gateway.json" (gateway configured)}
  ${lib.getExe packages.gh-gw} config validate --config ${pkgs.writeText "defaults.json" (gateway defaults)}
  ${lib.getExe packages.gh-auto-merge} config validate --config ${pkgs.writeText "auto_merge.json" policy}
  ${lib.getExe packages.pr-digest} --help >/dev/null
  test -f ${packages.t3-workflows}/issue_to_pr.ts
  test "$(find ${packages.t3-workflows} -type f | wc -l)" -eq 7
  touch "$out"
''
