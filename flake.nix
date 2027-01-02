{
  description = "";

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixpkgs-26.05-darwin";
    treefmt-config = {
      url = "github:furedea/treefmt-config/v0.1.1";
      inputs.nixpkgs.follows = "nixpkgs";
    };
  };

  outputs =
    {
      self,
      nixpkgs,
      treefmt-config,
    }:
    let
      inherit (nixpkgs) lib;
      # x86_64-linux is where the reusable nix-check workflow builds the checks.
      systems = [
        "aarch64-darwin"
        "x86_64-linux"
      ];
      forAllSystems = f: lib.genAttrs systems (system: f nixpkgs.legacyPackages.${system});
      treefmtFor =
        pkgs:
        pkgs.treefmt.withConfig [
          treefmt-config.modules.base
          treefmt-config.modules.docs
          treefmt-config.modules.rust
          ./treefmt.nix
        ];
    in
    {
      formatter = forAllSystems treefmtFor;

      homeManagerModules.default = import ./nix/home_manager.nix { inherit self; };

      checks = forAllSystems (pkgs: {
        home-manager = import ./nix/check_home_manager.nix { inherit self pkgs; };
        formatting = (treefmtFor pkgs).check self;
      });

      packages = forAllSystems (
        pkgs:
        let
          inherit (pkgs) lib;
          workspace = (lib.importTOML ./Cargo.toml).workspace.package;
          # One binary of the Cargo workspace, built from the locked dependencies.
          workspaceBinary =
            pname: description:
            pkgs.rustPlatform.buildRustPackage {
              inherit pname;
              inherit (workspace) version;
              src = lib.fileset.toSource {
                root = ./.;
                fileset = lib.fileset.unions [
                  ./Cargo.toml
                  ./Cargo.lock
                  ./crates
                ];
              };
              cargoLock.lockFile = ./Cargo.lock;
              cargoBuildFlags = [
                "--package"
                pname
              ];
              # CI runs the tests with `cargo test`; they need git, local TCP, and Unix sockets,
              # which the Nix build sandbox does not provide everywhere.
              doCheck = false;
              meta = {
                inherit description;
                license = lib.licenses.mit;
                mainProgram = pname;
              };
            };
        in
        {
          gh-auto-merge = workspaceBinary "gh-auto-merge" "Inspect and squash-merge eligible pull requests with a GitHub token";
          pr-digest = workspaceBinary "pr-digest" "Read-only cross-repository pull request and weekly mutation digest";
          t3-workflows =
            let
              source = lib.fileset.toSource {
                root = ./packages/t3-workflows;
                fileset = lib.fileset.unions [
                  ./packages/t3-workflows/issue_to_pr.ts
                  ./packages/t3-workflows/src/brief.ts
                  ./packages/t3-workflows/src/ci_failure.ts
                  ./packages/t3-workflows/src/github.ts
                  ./packages/t3-workflows/src/github_api.ts
                  ./packages/t3-workflows/src/issue_guard.ts
                  ./packages/t3-workflows/src/workflow.ts
                ];
              };
            in
            pkgs.runCommand "t3-workflows" { } ''
              cp -R ${source} "$out"
            '';
          github-gateway = workspaceBinary "github-gateway" "The GitHub Gateway: the resident process that alone holds the GitHub write credential";
          gh-gw = workspaceBinary "gh-gw" "The thin client agents use to ask the GitHub Gateway for GitHub operations";
        }
      );

      devShells = forAllSystems (pkgs: {
        default = pkgs.mkShell {
          packages = [
            (treefmtFor pkgs)
            pkgs.cargo
            pkgs.cargo-deny
            pkgs.cargo-machete
            pkgs.cargo-mutants
            pkgs.cargo-nextest
            pkgs.clippy
            pkgs.commitlint
            pkgs.prek
            pkgs.rustc
            # treefmt formats Rust; cargo fmt and editors still call rustfmt directly.
            pkgs.rustfmt
          ];
          # --overwrite replaces earlier lefthook shims instead of keeping them as `.legacy` hooks.
          # An agent sandbox cannot write the prek cache or the hooks directory; the shell must
          # still start there, including under `set -e` loaders such as direnv.
          shellHook = ''
            prek install --overwrite --quiet || echo "prek install failed; run it outside the sandbox" >&2
          '';
        };
      });
    };
}
