{
  description = "Anki sync service with a REST API and OpenID Connect authentication.";

  inputs.nixpkgs.url = "github:nixos/nixpkgs/nixos-unstable";

  outputs =
    { self, nixpkgs, ... }:
    let
      forEachSystem =
        f:
        nixpkgs.lib.genAttrs [
          "x86_64-linux"
          "aarch64-linux"
        ] (system: f nixpkgs.legacyPackages.${system});

      mkRustfmt = pkgs: pkgs.rustfmt.override { asNightly = true; };
    in
    {
      packages = forEachSystem (
        pkgs:
        let
          anki-bridge = pkgs.callPackage ./nix/package.nix { };
        in
        {
          inherit anki-bridge;
          default = anki-bridge;
        }
      );

      nixosModules.default = import ./nix/module.nix self;

      devShells = forEachSystem (pkgs: {
        default = pkgs.mkShell {
          inputsFrom = [ self.packages.${pkgs.stdenv.hostPlatform.system}.anki-bridge ];
          packages = with pkgs; [
            cargo-edit
            cargo-sort
            clippy
            rust-analyzer
            (mkRustfmt pkgs)
            mold
            git
            curl
          ];
          RUSTFLAGS = "-C link-arg=-fuse-ld=mold";
        };
      });

      formatter = forEachSystem (
        pkgs:
        pkgs.nixfmt-tree.override {
          settings.formatter.rustfmt = {
            command = "rustfmt";
            options = [
              "--config"
              "skip_children=true"
            ];
            includes = [ "*.rs" ];
          };
          runtimeInputs = [ (mkRustfmt pkgs) ];
        }
      );
    };
}
