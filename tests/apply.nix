/*
  SPDX-License-Identifier: MIT
  Copyright (C) 2026 Jaxxen
*/

{ pkgs, nixos-updater, ... }:
let
  fixture = import ./fixture.nix { inherit pkgs nixos-updater; };
in
pkgs.testers.runNixOSTest {
  name = "nixos-updater-apply";
  globalTimeout = 15 * 60;

  nodes.machine = {
    imports = [ fixture.module ];
    services.getty.autologinUser = "alice";
  };

  testScript = ''
    import json

    machine.wait_for_unit("multi-user.target")
    ${fixture.setup}

    def as_alice_at_the_computer(command, name):
        """Runs a command in alice's active console session, where polkit sees them as present."""
        machine.succeed(f"rm -f /tmp/{name}")
        machine.send_chars(f"{command}; echo $? > /tmp/{name}\n")
        machine.wait_for_file(f"/tmp/{name}", timeout=600)
        return int(machine.succeed(f"cat /tmp/{name}").strip())

    def stage(value):
        bump(value)
        machine.succeed("systemctl start nixos-updater-check.service")
        t.assertEqual(check_status()["state"], "available")

    machine.wait_until_succeeds("loginctl show-user alice -p State | grep active")
    machine.wait_until_succeeds("pgrep -u alice bash")

    with subtest("alice installs an update without a password, through real nh"):
        stage(2)
        candidate = machine.succeed("sha256sum < /var/lib/nixos-updater/check/candidate.lock")
        rc = as_alice_at_the_computer("systemctl --no-ask-password start nixos-updater-apply.service", "apply1")
        print(machine.succeed("cat /var/lib/nixos-updater/apply/apply.log"))
        t.assertEqual(rc, 0)
        status = apply_status()
        t.assertEqual(status["state"], "succeeded")
        t.assertEqual(status["boot_id"], machine.succeed("cat /proc/sys/kernel/random/boot_id").strip())
        t.assertGreater(status["expected"], 0)
        t.assertEqual(status["done"], status["expected"])
        t.assertEqual(lock(), candidate)
        t.assertEqual(check_status()["state"], "up-to-date")
        machine.fail("test -e /var/lib/nixos-updater/check/candidate.lock")
        t.assertEqual(machine.succeed("cat /var/lib/fake-switch.log").split(), ["test", "boot"])
        system = machine.succeed("readlink -f /nix/var/nix/profiles/system").strip()
        t.assertEqual(machine.succeed(f"cat {system}/version").strip(), "2")

    with subtest("a failed build leaves the old lock and says so"):
        machine.succeed("touch /srv/dep/fail")
        stage(3)
        before = lock()
        rc = as_alice_at_the_computer("systemctl --no-ask-password start nixos-updater-apply.service", "apply2")
        t.assertNotEqual(rc, 0)
        t.assertEqual(lock(), before)
        status = apply_status()
        t.assertEqual(status["state"], "failed")
        t.assertIn("fails on purpose", status["error"])
        t.assertEqual(check_status()["state"], "available")
        machine.succeed("rm /srv/dep/fail")

    with subtest("an update stopped halfway puts the old lock back"):
        stage(4)
        before = lock()
        switches = int(machine.succeed("grep -c . /var/lib/fake-switch.log").strip())
        machine.succeed("touch /srv/slow", "systemctl start --no-block nixos-updater-apply.service")
        machine.wait_until_succeeds(
            f"test $(grep -c . /var/lib/fake-switch.log) -gt {switches}", timeout=300
        )
        t.assertEqual(apply_status()["state"], "running")
        machine.succeed("systemctl stop nixos-updater-apply.service")
        machine.succeed("rm /srv/slow")
        t.assertEqual(lock(), before)
        status = apply_status()
        t.assertEqual(status["state"], "failed")
        t.assertIn("interrupted", status["error"])

    with subtest("a shutdown halfway is undone at the next boot"):
        machine.succeed(
            "cp /etc/nixos/flake.lock /var/lib/nixos-updater/apply/previous.lock",
            "cp /var/lib/nixos-updater/check/candidate.lock /etc/nixos/flake.lock",
            """echo '{"state":"running","started_at":1,"boot_id":"gone"}' > /var/lib/nixos-updater/apply/status.json""",
        )
        machine.succeed("systemctl restart nixos-updater-recover.service")
        t.assertEqual(lock(), machine.succeed("sha256sum < /var/lib/nixos-updater/apply/previous.lock"))
        t.assertEqual(apply_status()["state"], "failed")

    with subtest("only listed users, at the computer, may start only these units"):
        machine.fail("runuser -u guest -- systemctl --no-ask-password start nixos-updater-check.service")
        machine.fail("runuser -u alice -- systemctl --no-ask-password start nixos-updater-check.service")
        t.assertNotEqual(
            as_alice_at_the_computer("systemctl --no-ask-password stop nixos-updater-check.timer", "deny1"), 0
        )
        t.assertNotEqual(
            as_alice_at_the_computer("systemctl --no-ask-password start nixos-updater-recover.service", "deny2"), 0
        )
        t.assertEqual(
            as_alice_at_the_computer("systemctl --no-ask-password start nixos-updater-check.service", "allow1"), 0
        )

    with subtest("alice can't run units of their own under the updater's names, nor restart its units"):
        for unit in ("nixos-updater-apply.service", "nixos-updater-check.service"):
            t.assertNotEqual(
                as_alice_at_the_computer(
                    f"systemd-run --no-ask-password --unit={unit} touch /root/owned", "transient"
                ),
                0,
            )
        t.assertNotEqual(
            as_alice_at_the_computer("systemctl --no-ask-password restart nixos-updater-apply.service", "restart"),
            0,
        )
        machine.fail("test -e /root/owned")
  '';
}
