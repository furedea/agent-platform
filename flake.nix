{
  description = "";

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixpkgs-26.05-darwin";
    nixpkgs-unstable.url = "github:NixOS/nixpkgs/nixpkgs-unstable";
  };

  outputs =
    { nixpkgs, nixpkgs-unstable, ... }:
    let
      systems = [
        "aarch64-darwin"
        "x86_64-linux"
      ];
      forAllSystems = nixpkgs.lib.genAttrs systems;
    in
    {
      packages = forAllSystems (
        system:
        let
          pkgs = import nixpkgs { inherit system; };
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
          github-gateway = workspaceBinary "github-gateway" "The GitHub Gateway: the resident process that alone holds the GitHub write credential";
          gh-gw = workspaceBinary "gh-gw" "The thin client agents use to ask the GitHub Gateway for GitHub operations";
        }
      );

      devShells = forAllSystems (
        system:
        let
          pkgs = import nixpkgs { inherit system; };
        in
        {
          default = pkgs.mkShell {
            packages = with pkgs; [
              cargo
              cargo-deny
              cargo-machete
              cargo-mutants
              clippy
              commitlint
              deadnix
              # lefthook before 2.1.6 runs hooks under a pty, which agent sandboxes deny.
              nixpkgs-unstable.legacyPackages.${system}.lefthook
              ls-lint
              nixfmt
              rustc
              rustfmt
              statix
            ];
          };
        }
      );
    };
}
