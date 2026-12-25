<!-- SPDX-License-Identifier: MIT
  -- Copyright (C) 2026 Jaxxen
  -->

# nixos-updater

**A desktop updater for NixOS flakes.** A sandboxed service looks for newer flake inputs on a
schedule and stages them without touching the system. A tray icon and a small window offer them,
and install them with `nh os switch` when **Update now** is pressed. Afterward, the window asks
for a restart.

---

## How it works

1. **On a schedule** (Monday at 3 PM by default), `nixos-updater-check.service` runs
   `nix flake update --output-lock-file` on the system flake. It runs as its own unprivileged user,
   sandboxed the way `systemd-analyze security` rates **1.2 (OK)**, and writes only a candidate
   lock file, its history and a status file. Nothing is downloaded beyond the flake inputs, and
   nothing is built, so the computer doesn't slow down. A time missed while the computer was off or
   asleep is caught up at the next boot or resume.

   **What it finds waits** three days by default: the check stages the newest lock it found at least
   that long ago, once GitHub confirms that each of its revisions is still on the branch it came
   from. With the weekly schedule, that's what the previous check found.
2. **The tray icon**, which the NixOS module runs in the listed users' sessions, stays tucked away
   while there's nothing to do. When the check stages an update, it asks for attention, and a
   notification offers **Update now** or **Remind me later**. The window offers the same, with
   snoozes of 1 hour, 4 hours, tomorrow, 3 days or a week. A waiting update is brought up again
   daily, and at login.
3. **When a listed user presses Update now**, `nixos-updater-apply.service` checks that every input
   in the candidate keeps its source, installs it as `flake.lock` and runs `nh os switch`. A polkit
   rule lets the listed users start it, and the check, without a password, but only from an active
   session at the computer, and nothing else. The window shows a progress bar and says the computer
   can still be used, though it may be slower.
4. **If the build fails**, the previous `flake.lock` goes back and the window says nothing changed.
   **If the update is cut off** by a shutdown or by stopping the service, the previous lock goes
   back too, at once or at the next boot, so the update is offered again.
5. **Once it's installed**, the window and a notification ask for a restart: **Restart now**
   asks Plasma for a normal restart, so open apps can save. Until the computer restarts, the
   reminder comes back daily.

In the flake, only `flake.lock` is ever written. The rest is yours: edit it as root as usual.

---

## Usage

Add the flake and enable the NixOS module. It runs the services, and the tray icon in the
graphical sessions of `users`:

```nix
{
  inputs = {
    nixpkgs.url = "github:nixos/nixpkgs/nixos-26.11";
    nixos-updater = {
      url = "github:jaxxen-dev/nixos-updater";
      inputs.nixpkgs.follows = "nixpkgs";
    };
  };

  outputs = { nixpkgs, nixos-updater, ... }: {
    nixosConfigurations.machine = nixpkgs.lib.nixosSystem {
      modules = [
        ./configuration.nix
        nixos-updater.nixosModules.default
        {
          services.nixos-updater = {
            enable = true;
            users = [ "alice" ];
          };
        }
      ];
    };
  };
}
```

### Which branch

| Branch | Gets new Rust crates | URL |
| --- | --- | --- |
| `main` | 72 hours after crates.io published them | `github:jaxxen-dev/nixos-updater` |
| `latest` | as soon as they pass the checks | `github:jaxxen-dev/nixos-updater/latest` |

Both pass the same checks. The wait is for what those can't see: most attacks on open source
packages are found by others within days, and crates.io yanks what it learns is malicious. Since
root runs the helper, follow `main` unless you need a crate's fix the day it comes out.

### The system flake

The system flake lives in `/etc/nixos` by default, owned by root, so nothing running as a user can
change what root builds. It needs `nh`, which the module takes from `programs.nh.package`, and
flakes enabled for root. If `nix.settings.allowed-users` is restricted, add `nixos-updater` to it;
the module refuses to build otherwise.

### The NixOS module

| Option | Default | Meaning |
|---|---|---|
| `enable` | `false` | The check, apply and recovery services, the timer and the polkit rule. |
| `users` | `[ ]` | Users who may check for and install updates without a password, and whose sessions get the tray icon. |
| `flake` | `"/etc/nixos"` | The directory of the system flake. |
| `hostname` | `networking.hostName` | The `nixosConfigurations` attribute to build. |
| `schedule` | `"Mon *-*-* 15:00:00"` | When to look, as a systemd calendar event. |
| `cooldown` | `"3d"` | How long what the check finds waits before it's offered, or `"0"`. |
| `nh` | `programs.nh.package` | The nh that builds and switches. |
| `tray.enable` | `users != [ ]` | The tray icon, in the graphical sessions of `users`, or of everyone if it's empty. |
| `tray.package` | this flake's | The tray icon and window. |
| `reminders.snooze` | `1h 4h 1d 3d 1w` | The choices "Remind me later" offers. |
| `reminders.defaultSnooze` | `"1d"` | What the notification's "Remind me later" waits. |
| `reminders.interval` | `"1d"` | How often a waiting update or restart is brought up again. |

All of them are under `services.nixos-updater`.

### How the window looks

The home-manager module only changes how the window looks, and only what it's told to: anything
left unset keeps the built-in look and follows the desktop.

```nix
{
  imports = [ nixos-updater.homeModules.default ];
  services.nixos-updater = {
    font = { family = "Inter"; size = 16; };
    radius = 12;
    dark = { accent = "#ff8800"; background = "#101014e6"; };
  };
}
```

| Option | Default | Meaning |
|---|---|---|
| `colorScheme` | `"auto"` | `auto` follows the desktop's light or dark setting. |
| `light`, `dark` | Breeze-like | `background`, `foreground`, `muted`, `border`, `surface`, `accent`, `accentForeground`, `success`, `danger`, as `#rgb`, `#rrggbb` or `#rrggbbaa`. |
| `font.family`, `.monospace`, `.size` | the desktop's | See below. Sizes are in logical pixels. |
| `width`, `height`, `radius`, `borderWidth`, `padding` | `480`, `300`, `18`, `1`, `22` | In logical pixels. |
| `blur` | `true` | Blur what shows through a translucent background, where the compositor can. |
| `decorations` | `false` | Use the desktop's title bar instead of a borderless, rounded window. |
| `animations.enable`, `.duration` | `true`, `280` | Screen transitions, in milliseconds; the progress bar and emblem loop. |
| `tray.icon`, `.iconAvailable`, `.iconUpdating`, `.iconRestart`, `.iconFailed` | Breeze names | Icon theme names for each state. |

The app follows changes to this file, and to the desktop's fonts and light or dark setting, while it
runs. It renders with the GPU through wgpu, and falls back to the CPU on machines without one.

### Fonts

The window uses the first of these that's installed, for its text and, separately, for the update
log's monospace text:

1. the family set in the home-manager module;
2. the desktop's own setting: Plasma's (in `kdeglobals`, or Noto Sans and Hack at 10 points when
   unset), GNOME's, Cinnamon's or MATE's (through `gsettings`), XFCE's (through `xfconf-query`),
   LXQt's, or else GTK's `settings.ini`;
3. fontconfig's `sans-serif` or `monospace`, unless that's fontconfig's stock DejaVu, which means
   nobody chose a font;
4. Maple Mono NL, which the app brings along;
5. fontconfig's stock DejaVu.

The size follows the same way: the configured one, else the desktop's, else 15 pixels. Plasma and
GNOME announce changes to their fonts, and the window follows them at once; for the others, it
looks again whenever it opens.

Bold text needs a bold file in the same family. Without one, as with a variable font like Plasma's
Noto Sans, titles keep the regular weight rather than switch family.

### From the command line

```console
$ sudo systemctl start nixos-updater-check.service   # look now
$ cat /var/lib/nixos-updater/check/status.json        # what it found, and what still waits
$ sudo systemctl start nixos-updater-apply.service   # install it
$ cat /var/lib/nixos-updater/apply/apply.log          # how it went
$ nixos-updater --show                                # open the window
```

---

## Security

- **The check** runs as `nixos-updater`, with no capabilities, a read-only file system apart from
  its own directory, no home directories, no devices and only network and Unix sockets. It can't
  write the flake, and root doesn't trust what it writes: the apply service refuses a candidate
  that anyone but its owner could have changed, and checks every input path in it, not just the
  ones `flake.nix` names. Each has to keep the source the current lock has there, and a new root
  input has to be locked where `flake.nix` says. Nix itself takes the inputs of inputs on trust,
  so the candidate can't add one: when an upstream adds an input, or moves one to another source,
  the check fails until you run `sudo nix flake update` in `/etc/nixos`.
- **What that can't stop.** Within the same repository, any revision passes, so a compromised
  check could still pick one. On GitHub, that includes commits that only a fork has.
- **The cooldown** gives a compromised upstream time to be found and taken down before the
  computer installs it. When an upstream removes a bad commit, or GitHub takes a repository down,
  the check passes over the lock that had it. It can't help when the fix is a revert, since the
  bad commit stays on the branch. Only revisions on github.com are confirmed with GitHub.
- **The apply service** runs as root, because switching needs it. nh runs
  `switch-to-configuration` in a unit of its own, so the service itself keeps a private `/tmp`,
  no access to home directories and the other protections a switch allows. It is never restarted
  by a switch, since that would cut the switch off.
- **The polkit rule** only answers `start` for the two units, only for the listed users and only
  in an active session on the computer itself. Over SSH, or from a `su` shell, they're asked to
  authenticate like anyone else.
- The desktop app runs as the user and only reads the status. It can't do more than start the two
  units, which root decides how to run.

---

## Tests

`./ci.sh` runs every step of `.github/workflows/check.yml`; the VM tests need KVM.

- The Rust tests cover the lock comparison and its source checks, nix's progress output, the
  status files, reminders and snoozes, both configuration files, how fonts are chosen and read
  from each desktop, and the helper end to end against fake `nix`, `nh` and GitHub, the cooldown
  included.
- `tests/` is a flake of its own, with home-manager:
  - `policy`: the modules' options, assertions and polkit rule, and the files they write.
  - `check`: the scheduled check in a VM, its sandbox, that it never writes the flake, and the
    cooldown.
  - `apply`: real `nh os switch` in a VM, started by a listed user at the console; a failed
    build, an update stopped halfway, one cut off by a shutdown, and who polkit refuses, a unit
    of the user's own under the updater's names included.
  - `desktop`: Plasma 6 with SDDM and the home-manager module; the tray icon, the notification,
    the window through an update read back with OCR, Plasma's fonts at login and when they
    change, a configured font winning over them, and following Plasma into dark mode.
- `tests/workflow.py` runs the update workflow's scripts against stand-ins for GitHub and
  crates.io, with the attacks each of their checks has to notice, and `tests/update.sh` runs
  `update.sh` against the real ones.

---

## Updates

The [update workflow](.github/workflows/update.yml) runs every hour, though GitHub can start it
hours late:

- `latest` is always `main` with the newest crates that fit `Cargo.toml`.
- `main` takes the newest crates that came out at least 72 hours ago and that crates.io hasn't
  yanked. It also moves to a new nixos-unstable once the pinned one is a week old, with the
  tests' home-manager.

Every update goes the same way:

1. `update.sh` writes the new lock, and `github-actions[bot]` opens a pull request with it. A
   guard lets through nothing but versions and checksums of crates.io packages, or revisions of
   nixpkgs and home-manager, and checks each new crate against crates.io's index.
2. The [check workflow](.github/workflows/check.yml) tests that commit, VM tests included.
3. If everything passes, the branch moves forward to that same commit, after the guard and the
   index are asked once more. If anything fails, the pull request stays open, and the same update
   is tried again, at most twice a day.

No branch is ever rewritten, so the commit in your `flake.lock` stays available.

---

## License

MIT © 2026 Jaxxen. See [LICENSE](./LICENSE).
