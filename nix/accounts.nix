flake:
{
  config,
  lib,
  pkgs,
  ...
}:
let
  inherit (config.services.kade) accounts accountDirectory devicePolicy;
  publish =
    account: account.devices != [ ] && (devicePolicy == null || devicePolicy.allowRemoteAccess);
  directoryEnabled =
    accountDirectory != null && (devicePolicy == null || devicePolicy.allowRemoteAccess);
  inherit (flake.packages.${pkgs.stdenv.hostPlatform.system}) cli;

  accountServices =
    name: account:
    let
      workspace = "kade-workspace-${name}";
      publisher = "kade-peer-${name}";
      runtime = "/run/${workspace}";
      state = "/var/lib/${workspace}";
      service = {
        Type = "exec";
        User = name;
        WorkingDirectory = "~";
        PAMName = "kade-account";
        Restart = "on-failure";
        RestartPreventExitStatus = 224; # EXIT_PAM
      };
    in
    [
      (lib.nameValuePair workspace {
        description = "Kade workspace for ${name}";
        wantedBy = [ "kade-accounts.target" ];
        environment = {
          KADE_SOCKET = "${runtime}/tty.sock";
          XDG_STATE_HOME = state;
        };
        serviceConfig = service // {
          RuntimeDirectory = workspace;
          RuntimeDirectoryMode = "0700";
          StateDirectory = workspace;
          StateDirectoryMode = "0700";
          ExecStart = "${cli}/bin/kade host";
        };
      })
    ]
    ++ lib.optional (publish account) (
      lib.nameValuePair publisher {
        description = "Kade Iroh publisher for ${name}";
        after = [
          "${workspace}.service"
          "network-online.target"
        ];
        requires = [ "${workspace}.service" ];
        wants = [ "network-online.target" ];
        wantedBy = [ "kade-accounts.target" ];
        partOf = [ "${workspace}.service" ];
        restartTriggers = lib.optional (
          devicePolicy != null
        ) config.environment.etc."kade/device-policy.json".source;
        environment.KADE_IDENTITY_FILE = "${state}/peer.key";
        serviceConfig = service // {
          ExecStart = lib.escapeShellArgs (
            [
              "${cli}/bin/kade"
              "peer"
              "serve"
              "--session-dir"
              runtime
            ]
            ++ lib.concatMap (id: [
              "--allow"
              id
            ]) account.devices
            ++ lib.optionals (account.relay != null) [
              "--relay-url"
              account.relay
            ]
            ++ lib.optional account.directOnly "--direct-only"
            ++ lib.optionals (account.port != null) [
              "--port"
              (toString account.port)
            ]
          );
          RestartSec = 1;
        };
      }
    );
in
{
  options.services.kade = {
    devicePolicy = lib.mkOption {
      default = null;
      description = "Device restrictions for all Kade processes on this computer.";
      type = lib.types.nullOr (
        lib.types.submodule {
          options = {
            managedBy = lib.mkOption {
              type = lib.types.addCheck lib.types.str (
                name: builtins.stringLength name <= 128 && builtins.match "[^[:cntrl:]]*" name != null
              );
              default = "";
              description = "Administrator name shown when a rule blocks a request.";
            };
            allowRemoteAccess = lib.mkOption {
              type = lib.types.bool;
              default = true;
              description = "Allow remote Kade connections and publication.";
            };
            allowPairing = lib.mkOption {
              type = lib.types.bool;
              default = true;
              description = "Allow invitations and SSH grants.";
            };
            allowPublicDiscovery = lib.mkOption {
              type = lib.types.bool;
              default = true;
              description = "Allow public address publication and lookup.";
            };
          };
        }
      );
    };

    accounts = lib.mkOption {
      default = { };
      description = "Kade workspaces and Iroh device access by Linux user.";
      type = lib.types.attrsOf (
        lib.types.submodule {
          options = {
            devices = lib.mkOption {
              type = lib.types.listOf (lib.types.strMatching "[a-zA-Z0-9]+");
              default = [ ];
              description = "Public Iroh device IDs. An empty list keeps the workspace local.";
            };
            relay = lib.mkOption {
              type = lib.types.nullOr (lib.types.strMatching "https?://[^[:space:]]+");
              default = null;
              description = "Relay URL for this publisher. The default uses Iroh's public relays.";
            };
            directOnly = lib.mkEnableOption "Iroh connections without a relay";
            port = lib.mkOption {
              type = lib.types.nullOr (lib.types.ints.between 1 65535);
              default = null;
              description = "Fixed UDP port for this account publisher.";
            };
          };
        }
      );
    };

    accountDirectory = lib.mkOption {
      default = null;
      description = "Authenticated Iroh directory for the configured account publishers.";
      type = lib.types.nullOr (
        lib.types.submodule {
          options = {
            routes = lib.mkOption {
              type = lib.types.attrsOf (lib.types.strMatching "kade1[.][a-zA-Z0-9_-]+");
              description = "Explicit Kade addresses by account name. The directory uses the devices of each listed account.";
            };
            port = lib.mkOption {
              type = lib.types.nullOr (lib.types.ints.between 1 65535);
              default = null;
              description = "Fixed UDP port for the account directory.";
            };
          };
        }
      );
    };
  };

  config = lib.mkMerge [
    (lib.mkIf (devicePolicy != null) {
      environment.etc."kade/device-policy.json" = {
        mode = "0644";
        text = builtins.toJSON {
          managed_by = devicePolicy.managedBy;
          allow_remote_access = devicePolicy.allowRemoteAccess;
          allow_pairing = devicePolicy.allowPairing;
          allow_public_discovery = devicePolicy.allowPublicDiscovery;
        };
      };
    })
    (lib.mkIf (accounts != { }) {
      assertions = lib.mapAttrsToList (name: account: {
        assertion =
          builtins.match "[a-z_][a-z0-9_-]*" name != null
          && name != "root"
          && builtins.hasAttr name config.users.users
          && config.users.users.${name}.uid != 0
          && !(account.directOnly && account.relay != null)
          && (
            !publish account
            || devicePolicy == null
            || devicePolicy.allowPublicDiscovery
            || account.directOnly
            || account.relay != null
          );
        message = "Kade account ${name} requires a non-root Linux user and an Iroh relay mode allowed by device policy.";
      }) accounts;

      security.pam.services.kade-account = {
        startSession = false;
        setEnvironment = false;
      };

      systemd.targets.kade-accounts = {
        description = "Kade account workspaces and publishers";
        wantedBy = [ "multi-user.target" ];
      };
      systemd.services = lib.listToAttrs (lib.concatLists (lib.mapAttrsToList accountServices accounts));
    })
    (lib.mkIf (accountDirectory != null) {
      assertions = [
        {
          assertion =
            accountDirectory.routes != { }
            && lib.all (name: builtins.hasAttr name accounts && builtins.stringLength name <= 64) (
              builtins.attrNames accountDirectory.routes
            );
          message = "The Kade account directory requires routes to configured accounts.";
        }
      ];
      environment.etc."kade/accounts.json".text = builtins.toJSON {
        accounts = lib.mapAttrsToList (name: address: {
          inherit name address;
          devices = accounts.${name}.devices or [ ];
        }) accountDirectory.routes;
      };
      systemd.services.kade-login-server = lib.mkIf directoryEnabled {
        description = "Kade account directory";
        after = [ "network-online.target" ];
        wants = [ "network-online.target" ];
        wantedBy = [ "kade-accounts.target" ];
        partOf = [ "kade-accounts.target" ];
        environment.KADE_IDENTITY_FILE = "/var/lib/kade-login-server/device.key";
        serviceConfig = {
          Type = "exec";
          DynamicUser = true;
          StateDirectory = "kade-login-server";
          StateDirectoryMode = "0700";
          Restart = "on-failure";
          RestartSec = 1;
          ExecStart = lib.escapeShellArgs (
            [
              "${cli}/bin/kade"
              "login-server"
              "--accounts"
              "/etc/kade/accounts.json"
            ]
            ++ lib.optionals (accountDirectory.port != null) [
              "--port"
              (toString accountDirectory.port)
            ]
          );
        };
      };
    })
  ];
}
