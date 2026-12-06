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
  settingsFile = format.generate "onedict-server.json" (
    lib.filterAttrsRecursive (_: v: v != null) cfg.settings
  );
  oidc = cfg.settings.oidc;
in
{
  options.services.onedict-server = {
    enable = lib.mkEnableOption "onedict-server";

    package = lib.mkPackageOption self.packages.${pkgs.stdenv.hostPlatform.system} "onedict-server" { };

    user = lib.mkOption {
      type = lib.types.str;
      default = "onedict";
      description = "User account under which onedict-server runs.";
    };

    group = lib.mkOption {
      type = lib.types.str;
      default = "onedict";
      description = "Group under which onedict-server runs.";
    };

    dataDir = lib.mkOption {
      type = lib.types.nullOr lib.types.path;
      default = null;
      description = "Custom data directory. When null, systemd stores state in `/var/lib/private/onedict-server` via `DynamicUser` and `StateDirectory`.";
    };

    settings = lib.mkOption {
      type = lib.types.submodule {
        freeformType = format.type;
        options = {
          listen = lib.mkOption {
            type = lib.types.str;
            default = "@onedict-server";
            description = "Listen address (TCP host:port, Unix socket path, or Linux abstract socket `@name`).";
          };

          oidc = lib.mkOption {
            description = "OpenID Connect configuration.";
            type = lib.types.submodule {
              freeformType = format.type;
              options = {
                issuer = lib.mkOption {
                  type = lib.types.str;
                  example = "https://id.example.com";
                  description = "OIDC issuer URL.";
                };

                public_url = lib.mkOption {
                  type = lib.types.str;
                  example = "https://anki.example.com";
                  description = "Public origin URL of onedict-server (without path prefix).";
                };

                client_id = lib.mkOption {
                  type = lib.types.nullOr lib.types.str;
                  default = null;
                  description = "OIDC client ID (mutually exclusive with `client_id_file`).";
                };

                client_id_file = lib.mkOption {
                  type = lib.types.nullOr lib.types.path;
                  default = null;
                  example = "/run/secrets/onedict-server/oidc_client_id";
                  description = "Path to a file containing the OIDC client ID (mutually exclusive with `client_id`).";
                };

                client_secret = lib.mkOption {
                  type = lib.types.nullOr lib.types.str;
                  default = null;
                  description = "OIDC client secret (mutually exclusive with `client_secret_file`).";
                };

                client_secret_file = lib.mkOption {
                  type = lib.types.nullOr lib.types.path;
                  default = null;
                  example = "/run/secrets/onedict-server/oidc_client_secret";
                  description = "Path to a file containing the OIDC client secret (mutually exclusive with `client_secret`).";
                };
              };
            };
          };
        };
      };
      description = "Server JSON settings passed via `--config`.";
    };
  };

  config = lib.mkIf cfg.enable {
    assertions = [
      {
        assertion = (oidc.client_id != null) != (oidc.client_id_file != null);
        message = "services.onedict-server.settings.oidc: specify exactly one of `client_id` or `client_id_file`.";
      }
      {
        assertion = (oidc.client_secret != null) != (oidc.client_secret_file != null);
        message = "services.onedict-server.settings.oidc: specify exactly one of `client_secret` or `client_secret_file`.";
      }
    ];

    users.users = lib.optionalAttrs (cfg.user == "onedict") {
      onedict = {
        isSystemUser = true;
        group = cfg.group;
        home = if cfg.dataDir != null then cfg.dataDir else "/var/lib/onedict-server";
      };
    };

    users.groups = lib.optionalAttrs (cfg.group == "onedict") {
      onedict = { };
    };

    systemd.tmpfiles.rules = lib.optional (
      cfg.dataDir != null
    ) "d '${cfg.dataDir}' 0700 ${cfg.user} ${cfg.group} - -";

    systemd.services.onedict-server = {
      description = "Anki sync service with REST API and OpenID Connect authentication";
      wantedBy = [ "multi-user.target" ];
      after = [ "network-online.target" ];
      wants = [ "network-online.target" ];
      serviceConfig = {
        User = cfg.user;
        Group = cfg.group;
        DynamicUser = cfg.dataDir == null;
        ExecStart = lib.escapeShellArgs [
          (lib.getExe cfg.package)
          "--data-dir"
          (if cfg.dataDir != null then cfg.dataDir else "/var/lib/onedict-server")
          "--config"
          settingsFile
        ];
        StateDirectory = lib.mkIf (cfg.dataDir == null) "onedict-server";
        StateDirectoryMode = "0700";
        ReadWritePaths = lib.optional (cfg.dataDir != null) cfg.dataDir;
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
