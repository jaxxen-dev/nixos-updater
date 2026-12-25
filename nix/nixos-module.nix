/*
  SPDX-License-Identifier: MIT
  Copyright (C) 2026 Jaxxen
*/

{
  config,
  lib,
  pkgs,
  ...
}:
let
  cfg = config.services.nixos-updater;
  inherit (lib) mkOption types;
  toml = pkgs.formats.toml { };
  duration = types.strMatching "[1-9][0-9]*[smhdw]";
  checkCommand = lib.escapeShellArgs [
    "--curl"
    (lib.getExe pkgs.curl)
    "--cooldown"
    cfg.cooldown
  ];

  systemConfig = toml.generate "nixos-updater.toml" {
    state_dir = stateDir;
    check_unit = "nixos-updater-check.service";
    check_timer = "nixos-updater-check.timer";
    apply_unit = "nixos-updater-apply.service";
    inherit (cfg.reminders) snooze;
    default_snooze = cfg.reminders.defaultSnooze;
    reminder_interval = cfg.reminders.interval;
  };

  stateDir = "/var/lib/nixos-updater";
  helper = "${lib.getExe cfg.package} --state ${stateDir}";
  flake = lib.escapeShellArg cfg.flake;
  units = [
    "nixos-updater-check.service"
    "nixos-updater-apply.service"
  ];

  allowed = config.nix.settings.allowed-users or [ "*" ];
  daemonReachable = lib.any (u: lib.elem u allowed) [
    "*"
    "nixos-updater"
    "@nixos-updater"
  ];

  sandbox = {
    CapabilityBoundingSet = "";
    NoNewPrivileges = true;
    PrivateTmp = true;
    PrivateDevices = true;
    DevicePolicy = "closed";
    ProtectSystem = "strict";
    ProtectHome = true;
    ProtectProc = "invisible";
    ProcSubset = "pid";
    ProtectKernelTunables = true;
    ProtectKernelModules = true;
    ProtectKernelLogs = true;
    ProtectControlGroups = true;
    ProtectClock = true;
    ProtectHostname = true;
    LockPersonality = true;
    MemoryDenyWriteExecute = true;
    RestrictNamespaces = true;
    RestrictRealtime = true;
    RestrictSUIDSGID = true;
    RemoveIPC = true;
    SystemCallArchitectures = "native";
    SystemCallFilter = [
      "@system-service"
      "~@privileged"
      "~@resources"
    ];
    UMask = "0022";
  };
in
{
  options.services.nixos-updater = {
    enable = lib.mkEnableOption ''
      nixos-updater. A sandboxed service locks newer flake inputs into a candidate lock file on a
      schedule, without touching the flake; a tray icon in the sessions of
      {option}`services.nixos-updater.users` offers the update, and a second service installs it
      and runs `nh os switch` when they ask'';

    package = mkOption {
      type = types.package;
      default = pkgs.callPackage ./helper.nix { };
      defaultText = lib.literalExpression "pkgs.callPackage ./nix/helper.nix { }";
      description = "The helper the services run.";
    };

    flake = mkOption {
      type = types.str;
      default = "/etc/nixos";
      description = ''
        The directory of the system flake. Only its {file}`flake.lock` is ever written, and only
        when an update is installed.
      '';
    };

    hostname = mkOption {
      type = types.str;
      default = config.networking.hostName;
      defaultText = lib.literalExpression "config.networking.hostName";
      description = "The `nixosConfigurations` attribute to build.";
    };

    schedule = mkOption {
      type = types.str;
      default = "Mon *-*-* 15:00:00";
      example = "daily";
      description = ''
        When to look for updates, as a {manpage}`systemd.time(7)` calendar event. A time missed
        while the computer was off or asleep is caught up at the next boot or resume.
      '';
    };

    cooldown = mkOption {
      type = types.either (types.enum [ "0" ]) duration;
      default = "3d";
      example = "1w";
      description = ''
        How long newer inputs wait after the check first sees them before they're offered, like
        `3d` or `1w`, so that a compromised upstream can be found and taken down first. When the
        wait is over, the check also confirms with GitHub that each revision is still on the
        branch it came from, and passes over one that isn't. With the weekly schedule, anything
        under a week offers what the previous check saw. `0` offers updates as soon as they're
        found.
      '';
    };

    users = mkOption {
      type = types.listOf types.str;
      default = [ ];
      example = [ "alice" ];
      description = ''
        Users who may check for and install updates without a password, from an active session at
        the computer itself. Others are asked to authenticate as an administrator.
      '';
    };

    tray = {
      enable = mkOption {
        type = types.bool;
        default = cfg.users != [ ];
        defaultText = lib.literalExpression "config.services.nixos-updater.users != [ ]";
        description = ''
          Whether to run the tray icon in the graphical sessions of
          {option}`services.nixos-updater.users`, or of everyone when the list is empty. How it
          looks is set with the home-manager module.
        '';
      };

      package = mkOption {
        type = types.package;
        default = pkgs.callPackage ./app.nix { };
        defaultText = lib.literalExpression "pkgs.callPackage ./nix/app.nix { }";
        description = "The tray icon and window.";
      };
    };

    reminders = {
      snooze = mkOption {
        type = types.nonEmptyListOf duration;
        default = [
          "1h"
          "4h"
          "1d"
          "3d"
          "1w"
        ];
        description = "The choices \"Remind me later\" offers, like `30m`, `4h`, `1d` or `1w`.";
      };

      defaultSnooze = mkOption {
        type = duration;
        default = "1d";
        description = "What the notification's \"Remind me later\" button waits.";
      };

      interval = mkOption {
        type = duration;
        default = "1d";
        description = "How often a waiting update or restart is brought up again.";
      };
    };

    nh = mkOption {
      type = types.package;
      default = config.programs.nh.package or pkgs.nh;
      defaultText = lib.literalExpression "config.programs.nh.package";
      description = "The nh that builds and switches to the updated system.";
    };
  };

  config = lib.mkIf cfg.enable {
    assertions = [
      {
        assertion = daemonReachable;
        message = ''
          services.nixos-updater: the check service runs as the user nixos-updater, which
          nix.settings.allowed-users doesn't let reach the Nix daemon. Add "nixos-updater" to it.
        '';
      }
      {
        assertion = lib.hasPrefix "/" cfg.flake;
        message = "services.nixos-updater.flake must be an absolute path.";
      }
    ];

    users = {
      users.nixos-updater = {
        isSystemUser = true;
        group = "nixos-updater";
        description = "nixos-updater's update checks";
      };
      groups.nixos-updater = { };
    };

    systemd = {
      tmpfiles.settings."10-nixos-updater" = {
        ${stateDir}.d = {
          user = "root";
          group = "root";
          mode = "0755";
        };
        "${stateDir}/check".d = {
          user = "nixos-updater";
          group = "nixos-updater";
          mode = "0755";
        };
        "${stateDir}/apply".d = {
          user = "root";
          group = "root";
          mode = "0755";
        };
        "${stateDir}/busy.lock".f = {
          user = "root";
          group = "root";
          mode = "0644";
        };
      };

      services = {
        nixos-updater-check = {
          description = "Look for newer inputs for the system flake";
          wants = [ "network-online.target" ];
          after = [
            "network-online.target"
            "nix-daemon.socket"
            "systemd-tmpfiles-setup.service"
          ];
          restartIfChanged = false;
          unitConfig.ConditionPathExists = "${cfg.flake}/flake.lock";
          environment = {
            HOME = "/var/cache/nixos-updater";
            XDG_CACHE_HOME = "/var/cache/nixos-updater";
            NIX_REMOTE = "daemon";
          };
          serviceConfig = sandbox // {
            Type = "oneshot";
            User = "nixos-updater";
            Group = "nixos-updater";
            ExecStart = "${helper} check --flake ${flake} --nix ${lib.getExe config.nix.package} ${checkCommand}";
            CacheDirectory = "nixos-updater";
            CacheDirectoryMode = "0700";
            ReadWritePaths = [ "${stateDir}/check" ];
            RestrictAddressFamilies = [
              "AF_UNIX"
              "AF_INET"
              "AF_INET6"
            ];
            TimeoutStartSec = "30min";
            Nice = 10;
            IOSchedulingClass = "idle";
          };
        };

        nixos-updater-apply = {
          description = "Install newer inputs for the system flake and switch to the system they build";
          wants = [ "network-online.target" ];
          after = [
            "network-online.target"
            "nix-daemon.socket"
            "systemd-tmpfiles-setup.service"
          ];
          restartIfChanged = false;
          stopIfChanged = false;
          path = [
            config.nix.package
            config.systemd.package
            cfg.nh
          ];
          environment = {
            HOME = "/var/cache/nixos-updater-apply";
            XDG_CACHE_HOME = "/var/cache/nixos-updater-apply";
            NIX_REMOTE = "daemon";
          };
          serviceConfig = {
            Type = "oneshot";
            ExecStart = "${helper} apply --flake ${flake} --hostname ${lib.escapeShellArg cfg.hostname} --nh ${lib.getExe cfg.nh}";
            ExecStopPost = "${helper} recover --flake ${flake}";
            CacheDirectory = "nixos-updater-apply";
            CacheDirectoryMode = "0700";
            TimeoutStartSec = "6h";
            Nice = 5;
            IOSchedulingClass = "best-effort";
            IOSchedulingPriority = 7;
            PrivateTmp = true;
            ProtectHome = true;
            ProtectClock = true;
            ProtectKernelLogs = true;
            ProtectHostname = true;
            LockPersonality = true;
            RestrictRealtime = true;
            KeyringMode = "private";
            UMask = "0022";
          };
        };

        nixos-updater-recover = {
          description = "Undo an update that a shutdown cut off";
          wantedBy = [ "multi-user.target" ];
          after = [ "systemd-tmpfiles-setup.service" ];
          unitConfig.ConditionPathExists = "${stateDir}/apply/status.json";
          serviceConfig = {
            Type = "oneshot";
            ExecStart = "${helper} recover --flake ${flake}";
          };
        };
      };

      timers.nixos-updater-check = {
        description = "Look for newer inputs for the system flake on a schedule";
        wantedBy = [ "timers.target" ];
        timerConfig = {
          OnCalendar = cfg.schedule;
          Persistent = true;
        };
      };

      user.services.nixos-updater = lib.mkIf cfg.tray.enable {
        description = "nixos-updater's tray icon";
        wantedBy = [ "graphical-session.target" ];
        partOf = [ "graphical-session.target" ];
        after = [ "graphical-session.target" ];
        restartTriggers = [ systemConfig ];
        unitConfig.ConditionUser = map (user: "|${user}") cfg.users;
        serviceConfig = {
          ExecStart = lib.getExe cfg.tray.package;
          Restart = "on-failure";
          RestartSec = 5;
        };
      };
    };

    environment = lib.mkIf cfg.tray.enable {
      systemPackages = [ cfg.tray.package ];
      etc."nixos-updater/config.toml".source = systemConfig;
    };

    security.polkit = {
      enable = true;
      extraConfig = lib.mkIf (cfg.users != [ ]) ''
        polkit.addRule(function (action, subject) {
          if (action.id == "org.freedesktop.systemd1.manage-units"
              && ${builtins.toJSON units}.indexOf(action.lookup("unit")) >= 0
              && action.lookup("verb") == "start"
              && ${builtins.toJSON cfg.users}.indexOf(subject.user) >= 0
              && subject.local && subject.active) {
            return polkit.Result.YES;
          }
        });
      '';
    };
  };
}
