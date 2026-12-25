/*
  SPDX-License-Identifier: MIT
  Copyright (C) 2026 Jaxxen
*/

# A system flake in /etc/nixos whose only input is /srv/dep, a local directory standing in for
# nixpkgs, and whose system is a small closure built from it. Real nh builds and "switches" to
# it offline: its switch-to-configuration logs its arguments to /var/lib/fake-switch.log, sleeps
# while /srv/slow exists, and the build fails while /srv/dep/fail exists.
{ pkgs, nixos-updater }:
let
  bin = "${pkgs.coreutils}/bin";
  flake = pkgs.writeText "flake.nix" ''
    {
      inputs.dep = {
        url = "path:/srv/dep";
        flake = false;
      };
      outputs = { dep, ... }: {
        nixosConfigurations.machine.config.system.build.toplevel = derivation {
          name = "nixos-system-machine-fake";
          system = "${pkgs.stdenv.hostPlatform.system}";
          builder = "/bin/sh";
          args = [ "-c" '''
            if [ -e ''${dep}/fail ]; then echo "the build fails on purpose" >&2; exit 1; fi
            ${bin}/mkdir -p $out/bin $out/sw/bin
            ${bin}/cp ''${dep}/switch $out/init
            ${bin}/cp ''${dep}/version $out/version
            ${bin}/cp ''${dep}/switch $out/bin/switch-to-configuration
            ${bin}/chmod +x $out/bin/switch-to-configuration
            echo 26.11 > $out/nixos-version
          ''' ];
        };
      };
    }
  '';
  switch = pkgs.writeText "switch" ''
    #!/bin/sh
    echo "$@" >> /var/lib/fake-switch.log
    while [ -e /srv/slow ]; do ${bin}/sleep 1; done
  '';
in
{
  module =
    { lib, ... }:
    {
      imports = [ nixos-updater.nixosModules.default ];
      services.nixos-updater = {
        enable = true;
        users = [ "alice" ];
        hostname = "machine";
        cooldown = "0";
      };
      users.users = {
        alice = {
          isNormalUser = true;
          uid = 1000;
          password = "alice";
        };
        guest = {
          isNormalUser = true;
          password = "guest";
        };
      };
      nix.settings = {
        experimental-features = [
          "nix-command"
          "flakes"
        ];
        sandbox = false;
        substituters = lib.mkForce [ ];
        allowed-users = [
          "alice"
          "nixos-updater"
        ];
      };
      system.extraDependencies = [ pkgs.coreutils ];
      environment.systemPackages = [ pkgs.jq ];
      virtualisation.memorySize = lib.mkDefault 2048;
    };

  setup = ''
    machine.succeed(
        "mkdir -p /srv/dep /etc/nixos",
        "echo 1 > /srv/dep/version",
        "install -m 0644 ${switch} /srv/dep/switch",
        "install -m 0644 ${flake} /etc/nixos/flake.nix",
        "nix flake lock path:/etc/nixos",
        "test -s /etc/nixos/flake.lock",
    )

    def check_status():
        return json.loads(machine.succeed("cat /var/lib/nixos-updater/check/status.json"))

    def apply_status():
        return json.loads(machine.succeed("cat /var/lib/nixos-updater/apply/status.json"))

    def lock():
        return machine.succeed("sha256sum < /etc/nixos/flake.lock")

    def bump(value):
        machine.succeed(f"echo {value} > /srv/dep/version")
  '';
}
