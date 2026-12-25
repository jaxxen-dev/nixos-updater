/*
  SPDX-License-Identifier: MIT
  Copyright (C) 2026 Jaxxen
*/

{
  pkgs,
  nixos-updater,
  home-manager,
  ...
}:
let
  fixture = import ./fixture.nix { inherit pkgs nixos-updater; };
  bus = "runuser -u alice -- env XDG_RUNTIME_DIR=/run/user/1000 DBUS_SESSION_BUS_ADDRESS=unix:path=/run/user/1000/bus";
in
pkgs.testers.runNixOSTest {
  name = "nixos-updater-desktop";
  globalTimeout = 25 * 60;
  enableOCR = true;

  nodes.machine = {
    imports = [
      fixture.module
      home-manager.nixosModules.home-manager
    ];
    services = {
      xserver.enable = true;
      displayManager = {
        sddm = {
          enable = true;
          wayland.enable = true;
        };
        autoLogin = {
          enable = true;
          user = "alice";
        };
        defaultSession = "plasma";
      };
      desktopManager.plasma6.enable = true;
    };
    home-manager = {
      useGlobalPkgs = true;
      users.alice = {
        imports = [ nixos-updater.homeModules.default ];
        home.stateVersion = "26.05";
        services.nixos-updater.dark.accent = "#ff8800";
      };
    };
    virtualisation = {
      memorySize = 4096;
      cores = 2;
      resolution = {
        x = 1280;
        y = 800;
      };
    };
  };

  testScript = ''
    import json

    def session(command):
        return machine.succeed(f"${bus} {command}")

    def call(method):
        session(f"busctl --user call dev.jaxxen.NixosUpdater /dev/jaxxen/NixosUpdater dev.jaxxen.NixosUpdater {method}")

    machine.wait_for_unit("multi-user.target")
    ${fixture.setup}

    with subtest("the home-manager module writes only what's set"):
        config = machine.succeed("cat /home/alice/.config/nixos-updater/config.toml")
        t.assertIn('accent = "#ff8800"', config)
        t.assertNotIn("font", config)

    with subtest("the app starts with the Plasma session and shows in the tray"):
        machine.wait_until_succeeds("pgrep plasmashell", timeout=300)
        machine.wait_until_succeeds("${bus} systemctl --user is-active nixos-updater.service", timeout=120)
        machine.wait_until_succeeds(
            "${bus} busctl --user get-property org.kde.StatusNotifierWatcher /StatusNotifierWatcher"
            " org.kde.StatusNotifierWatcher RegisteredStatusNotifierItems | grep -q StatusNotifierItem",
            timeout=120,
        )
        journal = session("journalctl --user -u nixos-updater.service --no-pager")
        t.assertNotIn("using the defaults", journal)

    with subtest("the window takes Plasma's fonts"):
        machine.wait_until_succeeds(
            "${bus} journalctl --user -u nixos-updater.service --no-pager"
            " | grep -F 'fonts: Noto Sans (KDE) at 13.3px' | grep -F 'monospace Hack (KDE)'",
            timeout=60,
        )

    with subtest("launching it again, as the desktop entry does, shows the running one instead"):
        items = "busctl --user get-property org.kde.StatusNotifierWatcher /StatusNotifierWatcher org.kde.StatusNotifierWatcher RegisteredStatusNotifierItems"
        before = session(items)
        session("timeout 20 /run/current-system/sw/bin/nixos-updater --show")
        machine.wait_for_text("checked automatically", timeout=60)
        t.assertEqual(machine.succeed("pgrep -c -u alice -x nixos-updater").strip(), "1")
        t.assertEqual(session(items), before)

    with subtest("before the first check, the window says when it comes"):
        machine.screenshot("not-checked")
        machine.send_key("esc")
        retry(lambda _: "checked automatically" not in machine.get_screen_text(), timeout_seconds=120)

    with subtest("an update found by the check is offered"):
        machine.succeed(
            "${bus} sh -c 'dbus-monitor --session interface=org.freedesktop.Notifications,member=Notify > /tmp/notifications 2>&1 &'"
        )
        bump(2)
        machine.succeed("systemctl start nixos-updater-check.service")
        try:
            machine.wait_until_succeeds("grep -q 'Updates are ready' /tmp/notifications", timeout=120)
        finally:
            machine.screenshot("notification")
            print(session("journalctl --user -u nixos-updater.service --no-pager"))
            print(machine.succeed("cat /tmp/notifications; cat /var/lib/nixos-updater/check/status.json"))
        t.assertIn("Update now", machine.succeed("cat /tmp/notifications"))
        call("Show")
        machine.wait_for_text("Update now", timeout=60)
        machine.screenshot("available")

    with subtest("the window installs it, shows progress and asks for a restart"):
        machine.succeed("touch /srv/slow")
        call("Update")
        machine.wait_until_succeeds("test -e /var/lib/fake-switch.log", timeout=300)
        machine.wait_for_text("keep using", timeout=60)
        machine.screenshot("updating")
        machine.succeed("rm /srv/slow")
        machine.wait_until_succeeds("grep -q succeeded /var/lib/nixos-updater/apply/status.json", timeout=300)
        machine.wait_for_text("Restart to finish", timeout=60)
        machine.screenshot("restart")
        t.assertEqual(apply_status()["state"], "succeeded")

    with subtest("the window follows Plasma's font when it changes"):
        session("kwriteconfig6 --notify --file kdeglobals --group General --key font 'Hack,12,-1,5,400,0,0,0,0,0,0,0,0,0,0,1'")
        machine.wait_until_succeeds(
            "${bus} journalctl --user -u nixos-updater.service --no-pager | grep -F 'fonts: Hack (KDE) at 16.0px'",
            timeout=60,
        )
        machine.screenshot("plasma-font")

    with subtest("a configured font wins over Plasma's"):
        machine.succeed(
            "rm /home/alice/.config/nixos-updater/config.toml",
            "printf '[style]\\nfont = \"DejaVu Sans\"\\n' > /home/alice/.config/nixos-updater/config.toml",
            "chown alice: /home/alice/.config/nixos-updater/config.toml",
        )
        machine.wait_until_succeeds(
            "${bus} journalctl --user -u nixos-updater.service --no-pager | grep -F 'fonts: DejaVu Sans (configured) at 16.0px'",
            timeout=60,
        )

    with subtest("the window follows Plasma into dark mode"):
        session("env QT_QPA_PLATFORM=offscreen plasma-apply-colorscheme BreezeDark")
        machine.sleep(3)
        machine.wait_for_text("Restart to finish", timeout=60)
        machine.screenshot("dark")
  '';
}
