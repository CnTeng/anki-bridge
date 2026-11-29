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
      packages = forEachSystem (pkgs: {
        anki-bridge = pkgs.callPackage ./nix/package.nix { };
      });

      nixosModules.default = import ./nix/module.nix self;

      devShells = forEachSystem (pkgs: {
        default = pkgs.mkShell {
          packages = with pkgs; [
            rustc
            cargo
            cargo-edit
            cargo-sort
            clippy
            rust-analyzer
            (mkRustfmt pkgs)
            protobuf
            pkg-config
            git
            curl
            openssl
          ];
          PROTOC_BINARY = "${pkgs.protobuf}/bin/protoc";
        };
      });

      checks = forEachSystem (pkgs: {
        anki-bridge = self.packages.${pkgs.stdenv.hostPlatform.system}.anki-bridge;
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
