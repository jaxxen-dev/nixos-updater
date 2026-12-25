/*
  SPDX-License-Identifier: MIT
  Copyright (C) 2026 Jaxxen
*/

{ pkgs, nixos-updater, ... }:
let
  fixture = import ./fixture.nix { inherit pkgs nixos-updater; };
in
pkgs.testers.runNixOSTest {
  name = "nixos-updater-check";
  globalTimeout = 10 * 60;

  nodes.machine = fixture.module;

  testScript =
    { nodes, ... }:
    let
      helper = "${nodes.machine.services.nixos-updater.package}/bin/nixos-updater-helper";
      nix = "${nodes.machine.nix.package}/bin/nix";
    in
    ''
      import json

      machine.wait_for_unit("multi-user.target")
      ${fixture.setup}

      with subtest("the check is scheduled for Monday at 3 PM and catches up after downtime"):
          timer = machine.succeed("systemctl show nixos-updater-check.timer -p TimersCalendar -p Persistent")
          t.assertIn("Mon *-*-* 15:00:00", timer)
          t.assertIn("Persistent=yes", timer)

      with subtest("nothing upstream moved"):
          machine.succeed("systemctl start nixos-updater-check.service")
          status = check_status()
          t.assertEqual(status["state"], "up-to-date")
          t.assertIsNotNone(status["checked_at"])
          machine.fail("test -e /var/lib/nixos-updater/check/candidate.lock")

      with subtest("a newer input is staged without touching the flake"):
          before = lock()
          bump(2)
          machine.succeed("systemctl start nixos-updater-check.service")
          status = check_status()
          t.assertEqual(status["state"], "available")
          t.assertEqual([c["input"] for c in status["changes"]], ["dep"])
          t.assertEqual(lock(), before)
          owner = machine.succeed("stat -c '%U %a' /var/lib/nixos-updater/check/candidate.lock").strip()
          t.assertEqual(owner, "nixos-updater 644")

      with subtest("the check runs unprivileged and can't write the flake"):
          props = machine.succeed(
              "systemctl show nixos-updater-check.service"
              " -p User -p ProtectSystem -p ProtectHome -p NoNewPrivileges -p CapabilityBoundingSet"
          )
          t.assertIn("User=nixos-updater", props)
          t.assertIn("ProtectSystem=strict", props)
          t.assertIn("ProtectHome=yes", props)
          t.assertIn("NoNewPrivileges=yes", props)
          t.assertIn("CapabilityBoundingSet=\n", props + "\n")
          machine.fail("runuser -u nixos-updater -- touch /etc/nixos/flake.lock")
          machine.fail("runuser -u nixos-updater -- touch /var/lib/nixos-updater/apply/status.json")
          print(machine.succeed("systemd-analyze security nixos-updater-check.service | tail -n 1"))

      with subtest("a failed check keeps the staged update"):
          machine.succeed("mv /srv/dep /srv/dep.away")
          machine.fail("systemctl start nixos-updater-check.service")
          status = check_status()
          t.assertEqual(status["state"], "available")
          t.assertIsNotNone(status["error"])
          machine.succeed("mv /srv/dep.away /srv/dep")

      with subtest("users see the status, but only the services write it"):
          machine.succeed("runuser -u alice -- cat /var/lib/nixos-updater/check/status.json")
          machine.fail("runuser -u alice -- touch /var/lib/nixos-updater/check/status.json")

      with subtest("newer inputs wait out the cooldown, and then the ones that waited are staged"):
          state = "/var/lib/nixos-updater/check"
          check = (
              "runuser -u nixos-updater -- env HOME=/var/cache/nixos-updater NIX_REMOTE=daemon"
              " ${helper} --state /var/lib/nixos-updater check --flake /etc/nixos --nix ${nix} --cooldown 3d"
          )
          machine.succeed(f"rm -f {state}/candidate.lock {state}/history.json")
          bump(3)
          machine.succeed(check)
          status = check_status()
          t.assertEqual(status["state"], "up-to-date")
          t.assertIsNotNone(status["waiting_until"])
          machine.fail(f"test -e {state}/candidate.lock")
          waited = machine.succeed(f"jq -j '.entries[0].lock' {state}/history.json")

          machine.succeed(
              f"jq '.entries[].seen_at -= 4 * 86400' {state}/history.json > /tmp/history.json",
              f"install -o nixos-updater -g nixos-updater -m 0644 /tmp/history.json {state}/history.json",
          )
          bump(4)
          machine.succeed(check)
          status = check_status()
          t.assertEqual(status["state"], "available")
          t.assertEqual([c["input"] for c in status["changes"]], ["dep"])
          t.assertIsNotNone(status["waiting_until"])
          t.assertEqual(machine.succeed(f"cat {state}/candidate.lock"), waited)
    '';
}
