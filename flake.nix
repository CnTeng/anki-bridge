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
          onedict-server = pkgs.callPackage ./nix/package.nix { };
        in
        {
          inherit onedict-server;
          default = onedict-server;
        }
      );

      nixosModules.default = import ./nix/module.nix self;

      devShells = forEachSystem (pkgs: {
        default = pkgs.mkShell {
          packages = with pkgs; [
            cargo
            rustc
            clippy
            rust-analyzer
            (mkRustfmt pkgs)
            protobuf
            pkg-config
            zstd
            sqlite
            nodejs
          ];
          PROTOC_BINARY = "${pkgs.protobuf}/bin/protoc";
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
