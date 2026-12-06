self:
{
  lib,
  config,
  pkgs,
  ...
}:
let
  cfg = config.services.onedict-server;
  format = pkgs.formats.json { };

  oidc = cfg.settings.oidc or { };
  clientIdFile = oidc.client_id_file or null;
  clientSecretFile = oidc.client_secret_file or null;

  effectiveSettings =
    {
      listen = "@onedict-server";
    }
    // cfg.settings
    // {
      oidc =
        oidc
        // lib.optionalAttrs (clientIdFile != null) {
          client_id_file = "/run/credentials/onedict-server.service/oidc_client_id";
        }
        // lib.optionalAttrs (clientSecretFile != null) {
          client_secret_file = "/run/credentials/onedict-server.service/oidc_client_secret";
        };
    };

  settingsFile = format.generate "onedict-server.json" effectiveSettings;
in
{
  options.services.onedict-server = {
    enable = lib.mkEnableOption "onedict-server";

    package = lib.mkPackageOption self.packages.${pkgs.stdenv.hostPlatform.system} "onedict-server" { };

    settings = lib.mkOption {
      type = format.type;
      default = { };
      example = {
        oidc = {
          issuer = "https://id.example.com";
          public_url = "https://anki.example.com";
          client_id_file = "/run/secrets/onedict-server/oidc_client_id";
          client_secret_file = "/run/secrets/onedict-server/oidc_client_secret";
        };
      };
      description = "Server JSON settings. Defaults to listening on Linux abstract socket `@onedict-server`; any `oidc.client_id_file` / `oidc.client_secret_file` paths are automatically mounted via systemd LoadCredential.";
    };
  };

  config = lib.mkIf cfg.enable {
    environment.systemPackages = [ cfg.package ];

    systemd.services.onedict-server = {
      description = "Anki sync service with REST API and OpenID Connect authentication";
      wantedBy = [ "multi-user.target" ];
      after = [ "network-online.target" ];
      wants = [ "network-online.target" ];
      serviceConfig = {
        ExecStart = lib.escapeShellArgs [
          (lib.getExe cfg.package)
          "--data-dir"
          "/var/lib/onedict-server"
          "--config"
          settingsFile
        ];
        LoadCredential =
          lib.optional (clientIdFile != null) "oidc_client_id:${clientIdFile}"
          ++ lib.optional (clientSecretFile != null) "oidc_client_secret:${clientSecretFile}";
        DynamicUser = true;
        StateDirectory = "onedict-server";
        StateDirectoryMode = "0700";
        UMask = "0077";
        Restart = "on-failure";
        RestartSec = "5s";
        NoNewPrivileges = true;
        PrivateTmp = true;
        ProtectSystem = "strict";
        ProtectHome = true;
      };
    };
  };
}
