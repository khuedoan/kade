{
  pkgs,
  accountsModule,
  packages,
  nativeBuild,
  workspaceTest,
}:
let
  inherit (pkgs) lib;
  inherit (packages) cli desktop;

  vmTest =
    test:
    pkgs.testers.runNixOSTest (
      test
      // {
        requiredFeatures.kvm = false;
        nodeDefaults = {
          networking.useDHCP = false;
          systemd.targets.network-online = {
            wants = [ "network-addresses-eth1.service" ];
            after = [ "network-addresses-eth1.service" ];
          };
          virtualisation.cores = lib.mkDefault 2;
        };
      }
    );

  deskId = "af06a3e3291714e4f356c19c9b15cd1951ec6e6662aa77be07547f289383341d";
  laptopId = "2df04125f0015afb47ce853aef8772094ff9498c14cb1b9e12973c2927da0fa6";
  peerClient.environment.systemPackages = [ cli ];

  workspaceHost = { config, ... }: {
    imports = [ accountsModule ];
    environment.systemPackages = [
      cli
      pkgs.python3
    ];
    users.users.dev.isNormalUser = true;
    services.kade.accounts.dev = {
      directOnly = true;
      devices = [
        deskId
        laptopId
      ];
    };
    systemd.services.kade-workspace-dev.environment = {
      KADE_HOST_NAME = config.networking.hostName;
      SHELL = "${pkgs.bashInteractive}/bin/bash";
    };
    systemd.services.kade-peer-dev.serviceConfig.ExecStart = lib.mkForce (
      lib.concatStringsSep " " [
        "${cli}/bin/kade peer serve --direct-only --port 49153"
        "--allow ${deskId} --allow ${laptopId}"
        "--session-dir /run/kade-workspace-dev --forward 8080 --reverse-port 8081"
      ]
    );
    networking.firewall.allowedUDPPorts = [ 49153 ];
  };

  graphicalClient = {
    imports = [ peerClient ];
    virtualisation.memorySize = 2304;
    hardware.graphics.enable = true;
    users.users.dev.isNormalUser = true;
    environment.systemPackages = with pkgs; [
      desktop
      openssh
      sway
      wtype
      grim
      wl-clipboard
      jq
    ];
    environment.etc."sway-test.conf".text = ''
      xwayland disable
      output * mode 1280x720
      default_border pixel 0
      bindsym Alt+F4 kill
    '';
  };

  accountsHost = {
    imports = [ accountsModule ];
    networking.firewall.allowedUDPPortRanges = [
      {
        from = 32768;
        to = 60999;
      }
    ];
    users.users = lib.genAttrs [ "alice" "bob" "localonly" ] (_: {
      isNormalUser = true;
    });
    environment.systemPackages = [ cli ];
    services.kade.devicePolicy = {
      managedBy = "Operations";
      allowPairing = false;
      allowPublicDiscovery = false;
    };
    services.kade.accounts = {
      localonly = { };
      alice = {
        directOnly = true;
        devices = [ deskId ];
      };
      bob = {
        directOnly = true;
        devices = [ laptopId ];
      };
    };
  };
in
{
  checks = {
    workspace = vmTest {
      name = "kade-workspace";
      nodes.host = {
        imports = [ workspaceHost ];
        environment.systemPackages = [
          workspaceTest
          pkgs.openssh
        ];
        environment.etc."kade-test-feed".source = "${workspaceTest}/share";
        users.users = {
          kade-channel.isNormalUser = true;
          kade-install.isNormalUser = true;
          kade-ssh.isNormalUser = true;
        };
        security.polkit.enable = true;
        services.openssh = {
          enable = true;
          openFirewall = false;
          listenAddresses = [
            {
              addr = "127.0.0.1";
              port = 22;
            }
          ];
          settings = {
            AllowUsers = [
              "kade-channel"
              "kade-ssh"
            ];
            PasswordAuthentication = false;
            KbdInteractiveAuthentication = false;
          };
        };
      };
      testScript = builtins.readFile ./vm-tests/local.py;
    };

    distributed = vmTest {
      name = "kade-distributed";
      nodes = {
        studio = {
          imports = [ workspaceHost ];
          services.openssh = {
            enable = true;
            settings = {
              AllowUsers = [ "build" ];
              PasswordAuthentication = false;
              KbdInteractiveAuthentication = false;
            };
          };
          users.users.build = {
            isNormalUser = true;
            linger = true;
          };
          networking.firewall.allowedUDPPortRanges = [
            {
              from = 32768;
              to = 60999;
            }
          ];
        };
        forge = workspaceHost;
        desk = graphicalClient;
        laptop = {
          imports = [ graphicalClient ];
          boot.kernelModules = [ "loop" ];
          boot.supportedFilesystems = [
            "nfs"
            "vfat"
            "exfat"
            "cifs"
          ];
          environment.systemPackages = with pkgs; [
            dosfstools
            exfatprogs
            cifs-utils
          ];
          systemd.tmpfiles.rules = [
            "d /srv/projects 0700 dev users - -"
            "d /srv/share 0700 dev users - -"
          ];
          services.samba = {
            enable = true;
            nmbd.enable = false;
            winbindd.enable = false;
            settings = {
              global = {
                "map to guest" = "Bad User";
                interfaces = "lo";
                "bind interfaces only" = "yes";
              };
              projects = {
                path = "/srv/share";
                "read only" = "no";
                "guest ok" = "yes";
                "force user" = "dev";
              };
            };
          };
          services.nfs.server = {
            enable = true;
            exports = "/srv/projects 127.0.0.1(rw,sync,fsid=0,no_subtree_check,root_squash)";
          };
        };
      };
      testScript = builtins.replaceStrings [ "@controlTrace@" ] [ "${./vm-tests/control.txt}" ] (
        builtins.readFile ./vm-tests/distributed.py
      );
    };

    accounts = vmTest {
      name = "kade-accounts";
      nodes = {
        desk = peerClient;
        laptop = peerClient;
        host = accountsHost;
      };
      testScript = builtins.readFile ./vm-tests/accounts.py;
    };
  };

  network-driver =
    (vmTest {
      name = "kade-network";
      nodes.machine = {
        environment.systemPackages = [ nativeBuild ];
        users.users.dev.isNormalUser = true;
        boot.kernelModules = [
          "sch_netem"
          "veth"
          "nf_tables"
        ];
        virtualisation = {
          cores = 4;
          memorySize = 4096;
          sharedDirectories.kade = {
            source = "$KADE_VM_BIN";
            target = "/mnt/kade";
            cache = "always";
          };
        };
      };
      testScript = builtins.readFile ./vm-tests/network.py;
    }).driver;
}
