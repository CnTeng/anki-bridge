{
  lib,
  rustPlatform,
  buildNpmPackage,
  importNpmLock,
  protobuf,
  pkg-config,
  zstd,
  sqlite,
  fetchgit,
}:
let
  manifest = builtins.fromTOML (builtins.readFile ../Cargo.toml);
  upstream = fetchgit {
    url = manifest.workspace.dependencies.anki.git;
    inherit (manifest.workspace.dependencies.anki) tag;
    hash = "sha256-N55F8dDDRrCmA8GYP2QtfNs6QQrKhY7D2+yJO+4pqss=";
    fetchSubmodules = true;
  };
  web = buildNpmPackage {
    pname = "onedict-server-web";
    version = manifest.workspace.package.version;
    src = lib.fileset.toSource {
      root = ../web;
      fileset = lib.fileset.unions [
        ../web/index.html
        ../web/package.json
        ../web/package-lock.json
        ../web/tsconfig.json
        ../web/vite.config.ts
        ../web/src
      ];
    };
    npmDeps = importNpmLock { npmRoot = ../web; };
    npmConfigHook = importNpmLock.npmConfigHook;
    installPhase = ''
      runHook preInstall
      cp -r dist "$out"
      runHook postInstall
    '';
  };
in
rustPlatform.buildRustPackage {
  pname = "onedict-server";
  version = manifest.workspace.package.version;
  src = lib.fileset.toSource {
    root = ../.;
    fileset = lib.fileset.unions [
      ../crates
      ../Cargo.toml
      ../Cargo.lock
    ];
  };

  cargoLock = {
    lockFile = ../Cargo.lock;
    outputHashes = {
      "anki-0.0.0" = upstream.outputHash;
      "percent-encoding-iri-2.2.0" = "sha256-kCBeS1PNExyJd4jWfDfctxq6iTdAq69jtxFQgCCQ8kQ=";
    };
  };

  # Vendoring flattens SDK crates; their build scripts need repository resources.
  postPatch = ''
    ln -s ${upstream}/ftl "$NIX_BUILD_TOP/ftl"
    ln -s ${upstream}/proto "$NIX_BUILD_TOP/proto"
    cp ${upstream}/.version "$NIX_BUILD_TOP/cargo-vendor-dir/.version"
    mkdir -p web
    ln -s ${web} web/dist
  '';

  nativeBuildInputs = [
    protobuf
    pkg-config
  ];
  buildInputs = [
    zstd
    sqlite
  ];
  PROTOC_BINARY = "${protobuf}/bin/protoc";

  meta = {
    description = "Anki sync service with a REST API and OpenID Connect authentication";
    license = lib.licenses.agpl3Plus;
    mainProgram = "onedict-server";
    platforms = lib.platforms.linux;
  };
}
