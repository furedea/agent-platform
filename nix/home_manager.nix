{ self }:
{
  config,
  lib,
  pkgs,
  ...
}:
let
  inherit (lib) mkEnableOption mkOption types;
  cfg = config.services.agent-platform;
  packages = self.packages.${pkgs.stdenv.hostPlatform.system};
  state = "${config.home.homeDirectory}/.local/state/agent-platform";
  strings =
    description:
    mkOption {
      inherit description;
      type = types.listOf types.str;
      default = [ ];
    };
  path =
    default: description:
    mkOption {
      inherit default description;
      type = types.str;
    };
  runtimePath = types.addCheck types.str (
    value:
    lib.hasPrefix "/" value
    && !lib.hasPrefix "/nix/store/" value
    && !builtins.hasContext value
    && !lib.hasInfix "\n" value
  );
  policy = {
    enabled = cfg.autoMerge.enable;
    allowed_pr_types = cfg.autoMerge.allowedPrTypes;
    required_labels = cfg.autoMerge.requiredLabels;
    blocked_labels = cfg.autoMerge.blockedLabels;
    blocked_repositories = cfg.autoMerge.blockedRepositories;
    blocked_paths = cfg.autoMerge.blockedPaths;
  };
  service = {
    socket_path = cfg.socketPath;
    gateway = {
      trusted_owners = cfg.trustedOwners;
      app_login = cfg.appLogin;
      token_path = cfg.tokenPath;
      state_dir = cfg.stateDir;
      mirrors_dir = cfg.mirrorsDir;
      audit_log_path = cfg.auditLogPath;
      github_api_url = cfg.githubApiUrl;
      git_remote_template = cfg.gitRemoteTemplate;
      auto_merge = policy;
    }
    // lib.optionalAttrs (cfg.stepUpMintCommand != [ ]) {
      step_up.mint_command = map (
        arg: if arg == "{private_key_path}" then cfg.privateKeyPath else arg
      ) cfg.stepUpMintCommand;
    };
  };
in
{
  options.services.agent-platform = {
    enable = mkEnableOption "agent-platform tools and Gateway configuration";
    trustedOwners = strings "GitHub accounts whose repositories the Gateway may access.";
    appLogin = mkOption {
      type = types.str;
      default = "";
      description = "GitHub App login used to identify Gateway-owned branches.";
    };
    socketPath = path "${state}/gateway.sock" "Gateway Unix socket.";
    tokenPath = mkOption {
      type = runtimePath;
      default = "${state}/token";
      description = "Absolute path to the rotating installation token outside the Nix store.";
    };
    privateKeyPath = mkOption {
      type = types.nullOr runtimePath;
      default = null;
      description = "Absolute runtime path substituted for {private_key_path} in stepUpMintCommand.";
    };
    stepUpMintCommand = strings "Optional issuer argv with {repository}, {token_dir} and optionally {private_key_path}.";
    stateDir = path state "Gateway state directory.";
    mirrorsDir = path "${state}/mirrors" "Bare repository mirrors.";
    auditLogPath = path "${state}/audit.jsonl" "Audit log file.";
    githubApiUrl = path "https://api.github.com" "GitHub API base URL without credentials.";
    gitRemoteTemplate = path "https://github.com/{repository}.git" "Git remote template without credentials.";
    workflows.enable = mkEnableOption "the packaged T3 issue workflow";
    autoMerge = {
      enable = mkEnableOption "policy-checked auto-merge";
      allowedPrTypes = mkOption {
        type = types.listOf (
          types.enum [
            "docs"
            "test"
            "refactor"
            "renovate"
          ]
        );
        default = [ ];
        description = "PR types permitted by local policy.";
      };
      requiredLabels = strings "Labels which must all be present.";
      blockedLabels = strings "Any matching label excludes a PR.";
      blockedRepositories = strings "Excluded owner/name pairs.";
      blockedPaths = strings "Additional repository-relative glob exclusions.";
      writePolicy = mkOption {
        type = types.bool;
        default = cfg.autoMerge.enable;
        description = "Also emit auto_merge.json for local standalone use.";
      };
    };
  };

  config = lib.mkIf cfg.enable {
    assertions = [
      {
        assertion = cfg.trustedOwners != [ ] && cfg.appLogin != "";
        message = "Set services.agent-platform.trustedOwners and appLogin.";
      }
      {
        assertion = !policy.enabled || policy.allowed_pr_types != [ ];
        message = "Enabling autoMerge requires allowedPrTypes.";
      }
      {
        assertion =
          !(builtins.elem "{private_key_path}" cfg.stepUpMintCommand) || cfg.privateKeyPath != null;
        message = "Supply privateKeyPath as a runtime file name for the step-up issuer.";
      }
    ];
    home.packages = [
      packages.github-gateway
      packages.gh-gw
      packages.pr-digest
      packages.gh-auto-merge
    ];
    home.sessionVariables = {
      GITHUB_GATEWAY_SOCKET = cfg.socketPath;
    }
    // lib.optionalAttrs cfg.workflows.enable {
      T3CODE_WORKFLOWS = "${packages.t3-workflows}";
    };
    xdg.configFile."agent-platform/github_gateway.json".text = builtins.toJSON service;
    xdg.configFile."agent-platform/auto_merge.json" = lib.mkIf cfg.autoMerge.writePolicy {
      text = builtins.toJSON policy;
    };
  };
}
