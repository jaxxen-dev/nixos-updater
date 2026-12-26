<!-- SPDX-License-Identifier: MIT
  -- Copyright (C) 2026 Jaxxen
  -->

# AGENTS.md

Rules for any agent working in this repository, assuming no prior context. Read this file and
`README.md` completely before taking any action.

## What this repository is

nixos-updater keeps a NixOS system up to date from the desktop: a sandboxed service stages newer
flake inputs on a schedule, and a tray icon and window install them with
`nh os switch` when asked. `README.md` is the user documentation: keep it true whenever behavior
changes, in the same commit.

## Layout

- `crates/common` (`nixos-updater-common`): the state directory's layout (`paths.rs`), the status
  files both sides read (`status.rs`), comparing and validating `flake.lock` files (`lock.rs`),
  the locks the check has seen (`history.rs`) and reading nh's `--log-format internal-json`
  output (`progress.rs`).
- `crates/helper` (`nixos-updater-helper`): what the system services run. `check` records the
  newest lock and stages the newest one that waited out the cooldown, as the unprivileged
  `nixos-updater` user; `github.rs` asks GitHub whether its revisions are still on their branches.
  `apply` installs it as root and runs nh, `recover` undoes an update that was cut off.
  `tests/helper.rs` drives the binary against fake `nix`, `nh` and `curl` scripts.
- `crates/app` (`nixos-updater`): the desktop side. `bus.rs` is everything over D-Bus on a thread
  of its own: the single instance and its `dev.jaxxen.NixosUpdater` interface, the tray icon
  (ksni), notifications, the portal's color scheme, starting units and restarting. `model.rs`
  turns the status files into one screen, `reminders.rs` decides when to bring things up,
  `text.rs` holds every word the app says, `config.rs` reads the system file the NixOS module
  writes and the user file the home-manager module writes, `fonts.rs` finds the desktop's fonts
  and resolves them through fontconfig, and `ui/` is the iced window and its animated canvas
  widgets.
- `nix/`: the packages, `nixos-module.nix` and `home-module.nix`. The NixOS module is the product:
  the services, the polkit rule, the tray icon's user service and the reminders. The home-manager
  module only writes how the window looks, and only what's set. The modules build the packages
  with the consumer's `pkgs`. `run.sh` is what `nix run` runs: the app does nothing useful
  without the module, so it says so instead of building anything.
- `tests/`: a flake of its own, with home-manager, holding the policy check and the VM tests.
  `fixture.nix` is a system flake whose system is a small closure, so real nh builds and switches
  offline. `workflow.py` runs the update workflow's scripts against stand-ins for GitHub and
  crates.io, as the root flake's `workflow` check, and `update.sh` runs `update.sh` against the
  real ones.
- `update.sh`: writes `Cargo.lock` for `latest` or `cargo` (main), or both `flake.lock` files for
  `nixpkgs`, and prints a pull request title and body, which it also writes to `$GITHUB_OUTPUT`.
  `due` says whether nixpkgs is due, and `verify` checks crates against crates.io's index for the
  guard; neither needs Nix.
- `.github/`: `check.yml` is every check; `update.yml` updates the repository through the scripts
  next to `workflows/`.
- `ci.sh` runs the steps of every job in `.github/workflows/check.yml` on this machine, and ends
  with a summary for pull requests. GitHub runs every job too, since updates land without a
  person; the VM tests need KVM.

## Rules

- The check never writes the flake, never builds, and never runs as root. Only `apply` writes
  `flake.lock`, and only `recover` and a failed `apply` put the previous one back.
- Root doesn't trust the check's output: `apply` refuses a candidate others could write, or one
  `Lock::validate_successor` rejects. That walks every input path: each keeps the source the
  current lock has there, a new root input is locked where its `original` says, and a new node
  below a root input is refused, since Nix takes those on trust from the lock. A change that
  loosens either needs a test that shows what it still stops.
- The check stages nothing younger than the cooldown, and passes over a lock whose GitHub
  revisions are no longer on their branches. It fails rather than stage anything when it can't
  ask GitHub.
- The polkit rule grants `start` on the two units, to the listed users, in an active local
  session, and nothing else. `tests/apply.nix` checks each of those limits; keep them in step.
- The apply service must never be restarted or stopped by a switch (`restartIfChanged` and
  `stopIfChanged` are off), and nh must keep running `switch-to-configuration` through
  `systemd-run`, which the service's sandbox relies on.
- Fonts follow `README.md`'s order: configured, the desktop's, fontconfig's unless it's stock
  DejaVu, the bundled Maple Mono NL. Never take a bold file from another family. `fonts.rs`'s tests
  and the desktop VM test hold this.
- Everything the person sees is in `text.rs`, in plain words, without Nix terms. The app says the
  computer can still be used during an update, and asks for a restart after every one.
- The app only reads the status files. It acts by starting the two units and by asking for a
  restart, nothing else.
- Comments are minimal. Keep one only where a fluent reader would not see what the code does.
- Nothing reads a file that a derivation builds while Nix is evaluating: `check.yml` evaluates
  with import-from-derivation turned off, so a test that needs a built file reads it in its own
  build, as `tests/policy.nix` does.
- Never run the app on the author's real display, even for `--help`: run binaries under `env -i`,
  and the window only inside the VM tests.

## Self-updating

The repository updates its own locks, and a person steps in only for a change the updater can't
follow, like a crate's new major version. There are two branches:

- `main` is where people work. It takes crates once crates.io published them 72 hours ago, and a
  new nixos-unstable once the pinned one is a week old.
- `latest` belongs to the updater, and is always `main` with the newest crates in `Cargo.lock`.
  Never work on it: its next update puts everything else back to what's on `main`. Each of its
  commits merges `main` into it, so it only ever moves forward, and a `flake.lock` that names an
  old commit keeps working.

`update.yml` runs every hour, and every job runs the scripts of the commit on `main` that
started it:

1. `look` picks a target: `latest` if it's missing or behind `main`, then `nixpkgs` if it's due,
   then a target whose pull request may still be open, and otherwise `latest` in even hours and
   `cargo` in odd ones, since only cargo can tell which new crates apply. It stops if an earlier
   run is still working, or skips a target that already failed twice in the last day on the same
   `main`. It finds earlier tries by the `update` job's name, so keep the two in step. Running the
   workflow by hand with a target skips the limit.
2. `update` runs `update.sh` on `main` and hands over the updated files. It reads what others
   publish, so it can't write anything, and nothing it says decides what the jobs after it run.
3. `propose` runs `guard.sh`, which lets only versions and checksums of crates.io packages
   through, or revisions of nixpkgs and home-manager, and asks crates.io's index about each new
   crate: that it has it, with that checksum, unyanked, and for `main`, for 72 hours. Then it puts
   the files in a commit and opens a pull request. It leaves the commit without an author, which
   makes it `github-actions[bot]`'s and has GitHub sign it. With nothing to update, it closes a
   pull request that's no longer needed, and gives `latest` the same files as `main` without
   testing them again.
4. `check` calls `check.yml` on that commit.
5. `land` checks the commit once more, runs the guard again, and fast-forwards the branch to it.
   Never replace that with a merge or a squash: they'd make a commit nothing tested, with other
   authorship. If `main` moved during the checks, the next run starts over.

A failed check leaves the pull request open and the run red. The second try is enough when the
failure was the network's.

The repository needs one setting for this, under Settings, Actions, General: "Allow GitHub Actions
to create and approve pull requests". forge-infra sets it, and protects `main` and `latest` from
being rewritten or deleted.

A change that makes updates need a person more often is a regression: prefer following upstream
in `update.sh` over a pin or a list kept by hand.

## Supply chain

**The checks are the only review an update gets,** and root runs the helper on every computer that
follows `main`. Weakening one needs the user's OK, and a word on what it gives up.

- `main`'s wait relies on cargo's `registry.global-min-publish-age`. `update.sh` stops when cargo
  warns about it, and the guard checks every new crate's publish time against crates.io's index
  itself, so if cargo changes the feature, updates fail instead of skipping the wait. A version
  older than the one on `main` is only let through when the one on `main` hasn't waited.
- If crates.io yanks a crate that `main` has, its updates fail on purpose, and so does
  `cargo deny`: somebody has to find out why, and whether anyone is affected, before `main`
  goes back to an older version.
- The wait only helps because `main` resolves and checks everything again when its turn comes.
  Never land what `latest` tested three days earlier without doing that.
- Every check has attacks in `tests/workflow.py` that it has to notice. A new check, or a new
  branch in one, comes with an attack.
- In the workflows, jobs that can write run only `propose.sh` or `land.sh`, and never Nix or
  somebody else's action. They check out the commit that started the run, never one that another
  job names, since that decides which scripts run with their token. There are no secrets and no
  caches, so nothing from an earlier run can affect a later one.
- Linux holds no single argument or environment variable over 128 KiB, and `Cargo.lock` alone is
  bigger in base64. So `update.sh` hands files over compressed, and the scripts give a file's
  content to jq through `--rawfile`, `--slurpfile` or stdin, never as an argument.
- `.shellcheckrc` turns on shellcheck's check for swallowed failures (SC2312): a command inside
  `"$(…)"` or `<(…)` that fails goes unnoticed, so assign its output to a variable first.

## Nix

Unstaged files are invisible to a git flake: stage first, or use `path:` references. The tests
flake reaches this one through `path:..`, so refer to it as `path:.?dir=tests`, as in
`nix build 'path:.?dir=tests#checks.x86_64-linux.apply'`. Run `nix run nixpkgs#…` and
`nix shell nixpkgs#…` with `--inputs-from .` to use the pinned nixpkgs.

Never make a test commit with the operator's git configuration: their commits are signed with a
security key. Set `GIT_CONFIG_GLOBAL=/dev/null` and `GIT_CONFIG_NOSYSTEM=1` for any repository a
test creates.

## Tests

`./ci.sh` runs every job of `check.yml` and ends with a summary for pull requests. When
`.github/`, `flake.lock`, `update.sh` or `tests/` differ from `origin/main`, it shows the diff and
asks before running anything, and without a terminal it refuses; run the steps by hand then. It
runs as the operator, so on someone else's pull request, read its changes to `ci.sh` first: a
changed `ci.sh` can skip that check. `tests/update.sh` reaches crates.io and GitHub. Run
it, or the steps a change touches, before proposing a commit. To see a VM test's screenshots
when it fails, build its `.driver` and run `result/bin/nixos-test-driver --output_dir DIR`.

## Commits

**Never commit, push, tag, or open a pull request without an explicit OK from the user. Never
infer permission from context, from a plan, or from a prior OK.**

**Never run `git commit` at all; the user runs it.** Commits are signed with the user's own keys,
so anything you create is unsigned. The same holds for anything that creates or rewrites a signed
object: `git commit --amend`, `git tag -s`, `git rebase`, `git cherry-pick`, `git merge`.

Propose a commit in a `txt` block the user can paste:

```txt
scope[(sub[, sub]...)][, scope...][!]: imperative lowercase summary

<description>

Co-authored-by: Claude <noreply@anthropic.com>
```

Scopes: `common`, `helper` and `app` for the crates, with a module as a sub-scope (`app(bus)`);
`nix` for `nix/`; `tests` for `tests/`; `flake` for `flake.nix` and `flake.lock`; `cargo` for the
workspace's `Cargo.toml`, `Cargo.lock` and `deny.toml`; `ci` for `.github/`, `ci.sh`, `update.sh`
and `.shellcheckrc`; `reuse`
for `REUSE.toml`, `LICENSE` and `LICENSES/`; `readme` and `agents` for the root documents; `all`
for a commit that touches the whole repository. A scope appears at most once in each form, and
`!` before the colon marks a breaking change. Before proposing, check that every staged file
starts with its SPDX block or is annotated in `REUSE.toml`.

AI-assisted commits end with exactly one trailer, and no session links.

## Licensing

MIT, `Copyright (C) 2026 Jaxxen`. Every file starts with an SPDX block in its language's comment
syntax, followed by one blank line; a shebang stays on line 1 with the block after it. In `.nix`
files the block takes nixfmt's layout, since nixfmt rewrites any other:

```nix
/*
  SPDX-License-Identifier: MIT
  Copyright (C) 2026 Jaxxen
*/
```

`LICENSE` and the lock files can't carry a block, so `REUSE.toml` annotates them. `LICENSE` holds
the license text, and `LICENSES/MIT.txt`, where REUSE looks for it, is a symlink to it. Keep that
direction: GitHub reads a symlinked `LICENSE` as its target path and stops detecting the license.
Confirm with the user before adding or changing any SPDX block or annotation.

## Hosting

`github.com/jaxxen-dev/nixos-updater` is canonical. Every hosting step, from pushing to pull
requests, their comments and the repository's secrets, is outward-facing and is confirmed with the
user first.
