/*
  SPDX-License-Identifier: MIT
  Copyright (C) 2026 Jaxxen
*/

{
  pkgs,
  nixpkgs,
  nixos-updater,
  home-manager,
  ...
}:
let
  inherit (nixpkgs) lib;

  host =
    modules:
    (nixpkgs.lib.nixosSystem {
      modules = [
        nixos-updater.nixosModules.default
        {
          nixpkgs.pkgs = pkgs;
          system.stateVersion = "26.05";
          fileSystems."/" = {
            device = "/dev/vda";
            fsType = "ext4";
          };
          boot.loader.grub.enable = false;
          networking.hostName = "machine";
          services.nixos-updater.enable = true;
        }
      ]
      ++ modules;
    }).config;

  failed = config: map (a: a.message) (lib.filter (a: !a.assertion) config.assertions);

  home =
    settings:
    (home-manager.lib.homeManagerConfiguration {
      inherit pkgs;
      modules = [
        nixos-updater.homeModules.default
        {
          home = {
            username = "alice";
            homeDirectory = "/home/alice";
            stateVersion = "26.05";
          };
          services.nixos-updater = settings;
        }
      ];
    }).config;

  defaults = host [ ];
  restricted = host [ { nix.settings.allowed-users = [ "alice" ]; } ];
  allowed = host [
    {
      nix.settings.allowed-users = [
        "alice"
        "nixos-updater"
      ];
      services.nixos-updater.users = [ "alice" ];
    }
  ];
  homeConfig = home {
    font.family = "Literata";
    dark.accent = "#ff8800";
  };
  trayService = allowed.systemd.user.services.nixos-updater;

  checks = [
    (lib.assertMsg (failed defaults == [ ]) "the defaults should pass: ${toString (failed defaults)}")
    (lib.assertMsg (lib.any (lib.hasInfix "allowed-users") (failed restricted)) "a restricted allowed-users without nixos-updater should fail")
    (lib.assertMsg (failed allowed == [ ]) "allowed-users with nixos-updater should pass")
    (lib.assertMsg (
      defaults.systemd.timers.nixos-updater-check.timerConfig.OnCalendar == "Mon *-*-* 15:00:00"
    ) "the default schedule is Monday at 3 PM")
    (lib.assertMsg (
      defaults.systemd.services.nixos-updater-check.serviceConfig.User == "nixos-updater"
    ) "the check runs as its own user")
    (lib.assertMsg (
      !defaults.systemd.services.nixos-updater-apply.restartIfChanged
    ) "a switch must never restart the service running it")
    (lib.assertMsg (lib.hasInfix "apply --flake /etc/nixos --hostname machine" defaults.systemd.services.nixos-updater-apply.serviceConfig.ExecStart) "apply builds this host from /etc/nixos")
    (lib.assertMsg (lib.hasInfix "--cooldown 3d" defaults.systemd.services.nixos-updater-check.serviceConfig.ExecStart) "newer inputs wait three days by default")
    (lib.assertMsg (lib.hasInfix "/bin/curl --cooldown" defaults.systemd.services.nixos-updater-check.serviceConfig.ExecStart) "and the check can ask GitHub about them")
    (lib.assertMsg (
      !(lib.hasInfix "nixos-updater" defaults.security.polkit.extraConfig)
    ) "without users, polkit grants nothing")
    (lib.assertMsg (lib.hasInfix ''["alice"]'' allowed.security.polkit.extraConfig) "the polkit rule names the listed users")
    (lib.assertMsg (lib.hasInfix "subject.local && subject.active" allowed.security.polkit.extraConfig) "the polkit rule requires presence")
    (lib.assertMsg (
      !((home { }).xdg.configFile ? "nixos-updater/config.toml")
    ) "with nothing set, home-manager writes no file")
    (lib.assertMsg (
      trayService.wantedBy == [ "graphical-session.target" ]
    ) "the NixOS module runs the tray in graphical sessions")
    (lib.assertMsg (
      trayService.unitConfig.ConditionUser == [ "|alice" ]
    ) "the tray only runs for the listed users")
    (lib.assertMsg (lib.elem allowed.services.nixos-updater.tray.package allowed.environment.systemPackages) "the app is installed, for its desktop entry")
    (lib.assertMsg (
      !(defaults.systemd.user.services ? nixos-updater)
    ) "without users, there's no tray unless asked for")
  ];
in
# The files the modules write are read when the check builds, so evaluating it builds nothing
pkgs.runCommand "nixos-updater-policy"
  {
    nativeBuildInputs = [ pkgs.python3 ];
    homeFile = homeConfig.xdg.configFile."nixos-updater/config.toml".source;
    systemFile = allowed.environment.etc."nixos-updater/config.toml".source;
  }
  ''
    python3 -I - <<'EOF'
    import os
    import tomllib

    home = tomllib.load(open(os.environ["homeFile"], "rb"))
    system = tomllib.load(open(os.environ["systemFile"], "rb"))
    checks = {
        "home-manager passes the font through": home["style"]["font"] == "Literata",
        "home-manager writes only the colors that are set": home["style"]["dark"] == {"accent": "#ff8800"},
        "home-manager leaves out what isn't set, so the desktop's fonts apply": not (
            "font_size" in home["style"] or "tray" in home or "light" in home["style"]
        ),
        "the NixOS module writes the snooze choices": system["snooze"] == ["1h", "4h", "1d", "3d", "1w"],
        "and where the status is": system["state_dir"] == "/var/lib/nixos-updater",
        "and the timer that says when the next check is": system["check_timer"] == "nixos-updater-check.timer",
    }
    for name, passed in checks.items():
        if not passed:
            raise SystemExit(f"✗ {name}")
    print(len(checks), "checks of the written files passed")
    EOF
    echo ${toString (builtins.length (builtins.filter (x: x) checks))} evaluated checks passed
    touch $out
  ''
