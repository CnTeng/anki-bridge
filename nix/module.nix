self:
{
  lib,
  config,
  pkgs,
  ...
}:
let
  cfg = config.services.anki-bridge;
  format = pkgs.formats.json { };
  settingsFile = format.generate "anki-bridge.json" cfg.settings;
in
{
  options.services.anki-bridge = {
    enable = lib.mkEnableOption "anki-bridge";

    package =
      let
        inherit (pkgs.stdenv.hostPlatform) system;
      in
      lib.mkPackageOption self.packages.${system} "anki-bridge" { };

    settings = lib.mkOption {
      type = format.type;
      default = { };
      example = {
        listen = "127.0.0.1:8766";
      };
      description = "Server JSON settings. Provision accounts in /var/lib/anki-bridge/users.json before starting the service.";
    };
  };

  config = lib.mkIf cfg.enable {
    environment.systemPackages = [ cfg.package ];

    systemd.services.anki-bridge = {
      description = "Anki sync service with REST API and OpenID Connect authentication";
      wantedBy = [ "multi-user.target" ];
      after = [ "network.target" ];
      serviceConfig = {
        ExecStart = lib.escapeShellArgs [
          (lib.getExe cfg.package)
          "--data-dir"
          "/var/lib/anki-bridge"
          "--config"
          settingsFile
        ];
        DynamicUser = true;
        StateDirectory = "anki-bridge";
        StateDirectoryMode = "0700";
        UMask = "0077";
        Restart = "on-failure";
        NoNewPrivileges = true;
        PrivateTmp = true;
        ProtectSystem = "strict";
        ProtectHome = true;
      };
    };
  };
}
