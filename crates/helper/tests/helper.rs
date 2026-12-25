/* SPDX-License-Identifier: MIT
 * Copyright (C) 2026 Jaxxen
 */

use std::fs::{self, File};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU32, Ordering};

use nixos_updater_common::history::{Entry, History};
use nixos_updater_common::paths::StateDir;
use nixos_updater_common::status::{
    self, ApplyState, ApplyStatus, Change, CheckState, CheckStatus, Phase, now,
};

const FAKE_NIX: &str = r#"#!/bin/sh
out=""
while [ $# -gt 0 ]; do
  if [ "$1" = "--output-lock-file" ]; then out="$2"; shift; fi
  shift
done
if [ -n "$FAKE_NIX_FAIL" ]; then echo "error: unable to download 'https://github.com'" >&2; exit 1; fi
cp "$FAKE_NIX_LOCK" "$out"
"#;

const FAKE_NH: &str = r#"#!/bin/sh
printf '%s\n' "$@" > "$FAKE_NH_ARGS"
cp "$FAKE_NH_FLAKE/flake.lock" "$FAKE_NH_SAW"
echo '> Building NixOS configuration' >&2
echo '@nix {"action":"start","id":1,"level":0,"parent":0,"text":"","type":103}' >&2
echo '@nix {"action":"result","fields":[3,3,0,0],"id":1,"type":105}' >&2
echo '@nix {"action":"start","id":2,"level":0,"parent":0,"text":"","type":104}' >&2
echo '@nix {"action":"result","fields":[2,2,0,0],"id":2,"type":105}' >&2
if [ -n "$FAKE_NH_FAIL" ]; then
  echo '@nix {"action":"msg","level":0,"msg":"error: builder for foo.drv failed"}' >&2
  exit 1
fi
echo '> Activating configuration' >&2
echo 'restarting the following units: polkit.service'
"#;

const FAKE_CURL: &str = r#"#!/bin/sh
for url; do :; done
echo "$url" >> "$FAKE_CURL_LOG"
case "$FAKE_CURL" in
  ahead) printf '{"status":"ahead"}\n200' ;;
  diverged) printf '{"status":"diverged"}\n200' ;;
  missing) printf '{"message":"Not Found"}\n404' ;;
  limited) printf '{"message":"API rate limit exceeded"}\n403' ;;
  *) echo "curl: (6) Could not resolve host: api.github.com" >&2; exit 6 ;;
esac
"#;

const FLAKE: &str =
    "{ inputs.nixpkgs.url = \"github:nixos/nixpkgs/nixos-26.11\"; outputs = _: { }; }\n";

const DAY: i64 = 86_400;

static COUNTER: AtomicU32 = AtomicU32::new(0);

struct Fixture {
    dir: PathBuf,
    state: StateDir,
    flake: PathBuf,
    bin: PathBuf,
}

fn lock_json(owner: &str, rev: &str, modified: i64) -> String {
    serde_json::json!({
        "nodes": {
            "nixpkgs": {
                "locked": {
                    "lastModified": modified,
                    "narHash": format!("sha256-{rev}"),
                    "owner": owner,
                    "repo": "nixpkgs",
                    "rev": rev,
                    "type": "github",
                },
                "original": { "owner": "nixos", "ref": "nixos-26.11", "repo": "nixpkgs", "type": "github" },
            },
            "root": { "inputs": { "nixpkgs": "nixpkgs" } },
        },
        "root": "root",
        "version": 7,
    })
    .to_string()
}

impl Fixture {
    fn new() -> Self {
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!("nu-helper-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let state = StateDir::new(dir.join("state"));
        fs::create_dir_all(state.check_dir()).unwrap();
        fs::create_dir_all(state.apply_dir()).unwrap();
        File::create(state.busy()).unwrap();
        let flake = dir.join("flake");
        fs::create_dir_all(&flake).unwrap();
        fs::write(flake.join("flake.lock"), lock_json("nixos", "old", 1)).unwrap();
        fs::write(flake.join("flake.nix"), FLAKE).unwrap();
        let bin = dir.join("bin");
        fs::create_dir_all(&bin).unwrap();
        for (name, script) in [("nix", FAKE_NIX), ("nh", FAKE_NH), ("curl", FAKE_CURL)] {
            let path = bin.join(name);
            fs::write(&path, script).unwrap();
            fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        }
        Self {
            dir,
            state,
            flake,
            bin,
        }
    }

    fn upstream(&self, lock: &str) -> PathBuf {
        let path = self.dir.join("upstream.lock");
        fs::write(&path, lock).unwrap();
        path
    }

    fn check(&self, upstream: &str, fail: bool) -> Output {
        self.check_with(upstream, fail, "0", "unreachable")
    }

    /// A check with a cooldown, where GitHub answers as `github` says.
    fn check_with(&self, upstream: &str, fail: bool, cooldown: &str, github: &str) -> Output {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_nixos-updater-helper"));
        cmd.arg("--state")
            .arg(self.state.root())
            .arg("check")
            .arg("--flake")
            .arg(&self.flake)
            .arg("--nix")
            .arg(self.bin.join("nix"))
            .arg("--curl")
            .arg(self.bin.join("curl"))
            .arg("--cooldown")
            .arg(cooldown)
            .env("FAKE_NIX_LOCK", self.upstream(upstream))
            .env("FAKE_CURL", github)
            .env("FAKE_CURL_LOG", self.dir.join("curl.log"));
        if fail {
            cmd.env("FAKE_NIX_FAIL", "1");
        }
        cmd.output().unwrap()
    }

    /// The GitHub URLs the check asked about.
    fn asked(&self) -> Vec<String> {
        fs::read_to_string(self.dir.join("curl.log"))
            .unwrap_or_default()
            .lines()
            .map(str::to_owned)
            .collect()
    }

    fn history(&self) -> History {
        History::load(&self.state.history())
    }

    /// Pretends the check saw `lock` `days` ago.
    fn saw(&self, lock: &str, days: i64) {
        let mut history = self.history();
        history.push(Entry {
            seen_at: now() - days * DAY,
            flake: FLAKE.into(),
            lock: lock.into(),
        });
        history.save(&self.state.history()).unwrap();
    }

    fn start_from(&self, lock: &str) {
        fs::write(self.flake.join("flake.lock"), lock).unwrap();
    }

    fn apply(&self, fail: bool) -> Output {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_nixos-updater-helper"));
        cmd.arg("--state")
            .arg(self.state.root())
            .arg("apply")
            .arg("--flake")
            .arg(&self.flake)
            .arg("--hostname")
            .arg("machine")
            .arg("--nh")
            .arg(self.bin.join("nh"))
            .env("FAKE_NH_ARGS", self.dir.join("nh-args"))
            .env("FAKE_NH_FLAKE", &self.flake)
            .env("FAKE_NH_SAW", self.dir.join("nh-saw.lock"));
        if fail {
            cmd.env("FAKE_NH_FAIL", "1");
        }
        cmd.output().unwrap()
    }

    fn check_status(&self) -> CheckStatus {
        status::read(&self.state.check_status()).unwrap()
    }

    fn apply_status(&self) -> ApplyStatus {
        status::read(&self.state.apply_status()).unwrap()
    }

    fn lock(&self) -> String {
        fs::read_to_string(self.flake.join("flake.lock")).unwrap()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn read(path: &Path) -> String {
    fs::read_to_string(path).unwrap()
}

#[test]
fn check_finds_nothing_when_upstream_has_not_moved() {
    let f = Fixture::new();
    let out = f.check(&lock_json("nixos", "old", 1), false);
    assert!(out.status.success(), "{out:?}");
    let status = f.check_status();
    assert_eq!(status.state, CheckState::UpToDate);
    assert!(status.checked_at.is_some());
    assert!(!f.state.candidate().exists());
    assert_eq!(f.lock(), lock_json("nixos", "old", 1));
}

#[test]
fn check_stages_a_candidate_without_touching_the_flake() {
    let f = Fixture::new();
    let out = f.check(&lock_json("nixos", "new", 2), false);
    assert!(out.status.success(), "{out:?}");
    let status = f.check_status();
    assert_eq!(status.state, CheckState::Available);
    assert_eq!(status.changes.len(), 1);
    assert_eq!(status.changes[0].input, "nixpkgs");
    assert_eq!(
        status.changes[0].to.as_ref().unwrap().rev.as_deref(),
        Some("new")
    );
    assert_eq!(read(&f.state.candidate()), lock_json("nixos", "new", 2));
    assert_eq!(f.lock(), lock_json("nixos", "old", 1));
}

#[test]
fn a_failed_check_keeps_an_update_that_is_already_staged() {
    let f = Fixture::new();
    assert!(
        f.check(&lock_json("nixos", "new", 2), false)
            .status
            .success()
    );
    let out = f.check(&lock_json("nixos", "new", 2), true);
    assert!(!out.status.success());
    let status = f.check_status();
    assert_eq!(status.state, CheckState::Available);
    assert_eq!(status.changes.len(), 1);
    assert!(status.error.unwrap().contains("unable to download"));
    assert!(f.state.candidate().exists());
}

#[test]
fn a_failed_first_check_is_reported() {
    let f = Fixture::new();
    let out = f.check(&lock_json("nixos", "new", 2), true);
    assert!(!out.status.success());
    let status = f.check_status();
    assert_eq!(status.state, CheckState::Failed);
    assert!(status.checked_at.is_none());
    assert!(status.attempted_at.is_some());
}

#[test]
fn check_refuses_a_lock_that_moves_an_input_elsewhere() {
    let f = Fixture::new();
    let out = f.check(&lock_json("attacker", "evil", 2), false);
    assert!(!out.status.success());
    assert_eq!(f.check_status().state, CheckState::Failed);
    assert!(!f.state.candidate().exists());
}

#[test]
fn check_steps_aside_while_an_update_is_applied() {
    let f = Fixture::new();
    let held = File::open(f.state.busy()).unwrap();
    held.lock().unwrap();
    let out = f.check(&lock_json("nixos", "new", 2), false);
    assert!(out.status.success(), "{out:?}");
    assert_eq!(f.check_status(), CheckStatus::default());
    drop(held);
}

#[test]
fn apply_installs_the_candidate_and_switches() {
    let f = Fixture::new();
    assert!(
        f.check(&lock_json("nixos", "new", 2), false)
            .status
            .success()
    );
    let out = f.apply(false);
    assert!(out.status.success(), "{out:?}");

    assert_eq!(f.lock(), lock_json("nixos", "new", 2));
    assert_eq!(
        read(&f.dir.join("nh-saw.lock")),
        lock_json("nixos", "new", 2)
    );
    assert_eq!(read(&f.state.previous_lock()), lock_json("nixos", "old", 1));
    assert!(!f.state.candidate().exists());

    let args = read(&f.dir.join("nh-args"));
    let args: Vec<&str> = args.lines().collect();
    assert_eq!(&args[..2], ["os", "switch"]);
    for flag in [
        "--bypass-root-check",
        "--no-update-lock-file",
        "--no-write-lock-file",
        "internal-json",
    ] {
        assert!(args.contains(&flag), "{flag} missing from {args:?}");
    }
    let host = args.iter().position(|a| *a == "--hostname").unwrap();
    assert_eq!(args[host + 1], "machine");
    assert_eq!(*args.last().unwrap(), format!("path:{}", f.flake.display()));

    let apply = f.apply_status();
    assert_eq!(apply.state, ApplyState::Succeeded);
    assert_eq!(apply.phase, Phase::Installing);
    assert_eq!((apply.done, apply.expected), (5, 5));
    assert!(apply.boot_id.is_some());
    assert!(apply.finished_at >= apply.started_at);
    let check = f.check_status();
    assert_eq!(check.state, CheckState::UpToDate);
    assert_eq!(check.changes, Vec::<Change>::new());

    let log = read(&f.state.apply_log());
    assert!(log.contains("> Activating configuration"));
    assert!(log.contains("restarting the following units"));
    assert!(!log.contains("@nix"));
}

#[test]
fn a_failed_switch_puts_the_old_lock_back() {
    let f = Fixture::new();
    assert!(
        f.check(&lock_json("nixos", "new", 2), false)
            .status
            .success()
    );
    let out = f.apply(true);
    assert!(!out.status.success());

    assert_eq!(f.lock(), lock_json("nixos", "old", 1));
    let apply = f.apply_status();
    assert_eq!(apply.state, ApplyState::Failed);
    assert!(apply.error.unwrap().contains("builder for foo.drv failed"));
    let check = f.check_status();
    assert_eq!(check.state, CheckState::Available);
    assert!(f.state.candidate().exists());
}

#[test]
fn apply_without_an_update_does_nothing() {
    let f = Fixture::new();
    assert!(
        f.check(&lock_json("nixos", "old", 1), false)
            .status
            .success()
    );
    let out = f.apply(false);
    assert!(out.status.success(), "{out:?}");
    assert!(!f.dir.join("nh-args").exists());
    assert!(!f.state.apply_status().exists());
    assert_eq!(f.lock(), lock_json("nixos", "old", 1));
}

#[test]
fn apply_refuses_a_candidate_others_could_write() {
    let f = Fixture::new();
    assert!(
        f.check(&lock_json("nixos", "new", 2), false)
            .status
            .success()
    );
    fs::set_permissions(f.state.candidate(), fs::Permissions::from_mode(0o666)).unwrap();
    let out = f.apply(false);
    assert!(!out.status.success());
    assert!(!f.dir.join("nh-args").exists());
    assert_eq!(f.lock(), lock_json("nixos", "old", 1));
    assert_eq!(f.apply_status().state, ApplyState::Failed);
}

#[test]
fn apply_refuses_a_candidate_changed_after_the_check() {
    let f = Fixture::new();
    assert!(
        f.check(&lock_json("nixos", "new", 2), false)
            .status
            .success()
    );
    fs::write(f.state.candidate(), lock_json("attacker", "evil", 3)).unwrap();
    let out = f.apply(false);
    assert!(!out.status.success());
    assert!(!f.dir.join("nh-args").exists());
    assert_eq!(f.lock(), lock_json("nixos", "old", 1));
    let apply = f.apply_status();
    assert_eq!(apply.state, ApplyState::Failed);
    assert!(apply.error.unwrap().contains("nixpkgs"));
}

impl Fixture {
    fn recover(&self) -> Output {
        Command::new(env!("CARGO_BIN_EXE_nixos-updater-helper"))
            .arg("--state")
            .arg(self.state.root())
            .arg("recover")
            .arg("--flake")
            .arg(&self.flake)
            .output()
            .unwrap()
    }
}

#[test]
fn recover_undoes_an_update_cut_off_mid_switch() {
    let f = Fixture::new();
    fs::write(f.state.previous_lock(), lock_json("nixos", "old", 1)).unwrap();
    fs::write(f.flake.join("flake.lock"), lock_json("nixos", "new", 2)).unwrap();
    status::write(
        &f.state.apply_status(),
        &ApplyStatus {
            state: ApplyState::Running,
            started_at: Some(1),
            ..ApplyStatus::default()
        },
    )
    .unwrap();
    let out = f.recover();
    assert!(out.status.success(), "{out:?}");
    assert_eq!(f.lock(), lock_json("nixos", "old", 1));
    let apply = f.apply_status();
    assert_eq!(apply.state, ApplyState::Failed);
    assert!(apply.error.unwrap().contains("interrupted"));
}

#[test]
fn recover_leaves_a_finished_update_alone() {
    let f = Fixture::new();
    assert!(
        f.check(&lock_json("nixos", "new", 2), false)
            .status
            .success()
    );
    assert!(f.apply(false).status.success());
    let before = f.apply_status();
    let out = f.recover();
    assert!(out.status.success(), "{out:?}");
    assert_eq!(f.lock(), lock_json("nixos", "new", 2));
    assert_eq!(f.apply_status(), before);
}

#[test]
fn recover_never_restores_a_backup_from_an_earlier_update() {
    let f = Fixture::new();
    fs::write(f.state.previous_lock(), lock_json("nixos", "ancient", 0)).unwrap();
    assert!(
        f.check(&lock_json("nixos", "new", 2), false)
            .status
            .success()
    );
    assert!(!f.apply(true).status.success());
    assert!(f.state.previous_lock().exists());
    assert_eq!(read(&f.state.previous_lock()), lock_json("nixos", "old", 1));
}

#[test]
fn a_running_update_records_its_boot() {
    let f = Fixture::new();
    assert!(
        f.check(&lock_json("nixos", "new", 2), false)
            .status
            .success()
    );
    assert!(!f.apply(true).status.success());
    assert!(f.apply_status().boot_id.is_some());
}

fn rev(c: char) -> String {
    c.to_string().repeat(40)
}

#[test]
fn the_cooldown_holds_a_newer_lock_back() {
    let f = Fixture::new();
    let newer = lock_json("nixos", &rev('b'), 2);
    let out = f.check_with(&newer, false, "3d", "ahead");
    assert!(out.status.success(), "{out:?}");
    let status = f.check_status();
    assert_eq!(status.state, CheckState::UpToDate);
    assert_eq!(status.changes, Vec::<Change>::new());
    let until = status.waiting_until.unwrap();
    assert!((until - now() - 3 * DAY).abs() < 60, "{until}");
    assert!(!f.state.candidate().exists());
    assert_eq!(f.history().entries.len(), 1);
    assert_eq!(f.history().entries[0].lock, newer);
    assert_eq!(f.asked(), Vec::<String>::new());
}

#[test]
fn a_lock_keeps_the_time_it_was_first_seen() {
    let f = Fixture::new();
    let newer = lock_json("nixos", &rev('b'), 2);
    f.saw(&newer, 1);
    let first = f.history().entries[0].seen_at;
    assert!(f.check_with(&newer, false, "3d", "ahead").status.success());
    assert_eq!(f.history().entries.len(), 1);
    assert_eq!(f.history().entries[0].seen_at, first);
    assert_eq!(f.check_status().waiting_until, Some(first + 3 * DAY));
}

#[test]
fn a_lock_that_waited_is_staged_once_github_still_has_it() {
    let f = Fixture::new();
    f.start_from(&lock_json("nixos", &rev('a'), 1));
    let waited = lock_json("nixos", &rev('b'), 2);
    let newest = lock_json("nixos", &rev('c'), 3);
    f.saw(&waited, 4);
    let out = f.check_with(&newest, false, "3d", "ahead");
    assert!(out.status.success(), "{out:?}");
    assert_eq!(read(&f.state.candidate()), waited);
    let status = f.check_status();
    assert_eq!(status.state, CheckState::Available);
    assert_eq!(
        status.changes[0].to.as_ref().unwrap().rev.as_deref(),
        Some(rev('b').as_str())
    );
    assert!(status.waiting_until.is_some());
    assert_eq!(
        f.asked(),
        [format!(
            "https://api.github.com/repos/nixos/nixpkgs/compare/{}...{}?per_page=1",
            rev('b'),
            rev('c')
        )]
    );
    let kept: Vec<String> = f.history().entries.into_iter().map(|e| e.lock).collect();
    assert_eq!(kept, [waited, newest]);
}

#[test]
fn a_revision_upstream_took_back_is_passed_over() {
    for answer in ["diverged", "missing"] {
        let f = Fixture::new();
        f.start_from(&lock_json("nixos", &rev('a'), 1));
        let withdrawn = lock_json("nixos", &rev('b'), 2);
        let newest = lock_json("nixos", &rev('c'), 3);
        f.saw(&withdrawn, 4);
        let out = f.check_with(&newest, false, "3d", answer);
        assert!(out.status.success(), "{out:?}");
        assert!(String::from_utf8_lossy(&out.stdout).contains("no longer on the branch"));
        assert!(!f.state.candidate().exists());
        assert_eq!(f.check_status().state, CheckState::UpToDate);
        let kept: Vec<String> = f.history().entries.into_iter().map(|e| e.lock).collect();
        assert_eq!(kept, [newest]);
    }
}

#[test]
fn an_older_lock_that_still_has_it_is_staged_instead() {
    let f = Fixture::new();
    f.start_from(&lock_json("nixos", &rev('a'), 1));
    f.saw(&lock_json("nixos", &rev('b'), 2), 9);
    f.saw(&lock_json("nixos", &rev('d'), 3), 5);
    let fake = f.bin.join("curl");
    let script = FAKE_CURL.replace(
        "case \"$FAKE_CURL\" in",
        &format!(
            "case \"$url\" in *{}...*) FAKE_CURL=diverged ;; esac\ncase \"$FAKE_CURL\" in",
            rev('d')
        ),
    );
    fs::write(&fake, script).unwrap();
    let out = f.check_with(&lock_json("nixos", &rev('c'), 4), false, "3d", "ahead");
    assert!(out.status.success(), "{out:?}");
    assert_eq!(read(&f.state.candidate()), lock_json("nixos", &rev('b'), 2));
}

#[test]
fn github_trouble_fails_the_check_and_keeps_what_is_staged() {
    let f = Fixture::new();
    f.start_from(&lock_json("nixos", &rev('a'), 1));
    f.saw(&lock_json("nixos", &rev('b'), 2), 4);
    for answer in ["limited", "unreachable"] {
        let out = f.check_with(&lock_json("nixos", &rev('c'), 3), false, "3d", answer);
        assert!(!out.status.success());
        assert_eq!(f.check_status().state, CheckState::Failed);
        assert!(!f.state.candidate().exists());
    }
    assert!(
        f.check_with(&lock_json("nixos", &rev('c'), 3), false, "3d", "ahead")
            .status
            .success()
    );
    assert_eq!(f.check_status().state, CheckState::Available);
    let out = f.check_with(&lock_json("nixos", &rev('c'), 3), false, "3d", "limited");
    assert!(!out.status.success());
    let status = f.check_status();
    assert_eq!(status.state, CheckState::Available);
    assert!(status.error.unwrap().contains("403"));
    assert!(f.state.candidate().exists());
}

#[test]
fn locks_for_another_flake_nix_or_older_than_the_flake_are_dropped() {
    let f = Fixture::new();
    f.start_from(&lock_json("nixos", &rev('m'), 5));
    f.saw(&lock_json("nixos", &rev('b'), 2), 4);
    let out = f.check_with(&lock_json("nixos", &rev('m'), 5), false, "3d", "ahead");
    assert!(out.status.success(), "{out:?}");
    assert!(!f.state.candidate().exists());
    assert_eq!(f.history().entries, Vec::<Entry>::new());

    let f = Fixture::new();
    f.start_from(&lock_json("nixos", &rev('a'), 1));
    f.saw(&lock_json("nixos", &rev('b'), 2), 4);
    fs::write(f.flake.join("flake.nix"), "{ outputs = _: { }; }\n").unwrap();
    let out = f.check_with(&lock_json("nixos", &rev('a'), 1), false, "3d", "ahead");
    assert!(out.status.success(), "{out:?}");
    assert!(!f.state.candidate().exists());
    assert_eq!(f.history().entries, Vec::<Entry>::new());
}

#[test]
fn the_cooldown_never_stages_what_root_would_refuse() {
    let f = Fixture::new();
    f.start_from(&lock_json("nixos", &rev('a'), 1));
    f.saw(&lock_json("attacker", &rev('e'), 2), 4);
    let out = f.check_with(&lock_json("nixos", &rev('c'), 3), false, "3d", "ahead");
    assert!(out.status.success(), "{out:?}");
    assert!(!f.state.candidate().exists());
    assert!(String::from_utf8_lossy(&out.stdout).contains("changes where `nixpkgs` comes from"));
    assert_eq!(f.history().entries.len(), 1);
}
