/* SPDX-License-Identifier: MIT
 * Copyright (C) 2026 Jaxxen
 */

use std::collections::BTreeMap;
use std::fs::{self, TryLockError};
use std::io;
use std::path::Path;
use std::process::{Command, Stdio};

use nixos_updater_common::history::{Entry, History};
use nixos_updater_common::lock::{Lock, Pin};
use nixos_updater_common::paths::StateDir;
use nixos_updater_common::status::{self, Change, CheckState, CheckStatus, now, tail};

use crate::github;

pub struct Options<'a> {
    pub flake: &'a Path,
    pub nix: &'a Path,
    pub curl: &'a Path,
    /// How long, in seconds, a lock waits after the check first sees it.
    pub cooldown: i64,
}

pub fn run(state: &StateDir, options: &Options) -> Result<(), String> {
    let busy = super::busy(state).map_err(|e| format!("{}: {e}", state.busy().display()))?;
    match busy.try_lock() {
        Ok(()) => {}
        Err(TryLockError::WouldBlock) => {
            println!("an update is being applied; not checking now");
            return Ok(());
        }
        Err(TryLockError::Error(e)) => return Err(format!("{}: {e}", state.busy().display())),
    }

    let path = state.check_status();
    let previous: CheckStatus = status::read(&path).unwrap_or_default();
    let mut current = previous.clone();
    current.state = CheckState::Checking;
    current.attempted_at = Some(now());
    write(&path, &current)?;

    match find_changes(state, options) {
        Ok(found) => {
            if let Some(until) = found.waiting_until {
                let hours = ((until - now()).max(0) + 3599) / 3600;
                println!("newer inputs wait for the cooldown, about {hours} more hours");
            }
            if found.changes.is_empty() {
                println!("up to date");
            }
            for change in &found.changes {
                println!("{} moved", change.input);
            }
            current = CheckStatus {
                state: if found.changes.is_empty() {
                    CheckState::UpToDate
                } else {
                    CheckState::Available
                },
                checked_at: Some(now()),
                attempted_at: current.attempted_at,
                changes: found.changes,
                error: None,
                waiting_until: found.waiting_until,
            };
            write(&path, &current)
        }
        Err(error) => {
            let still_available =
                previous.state == CheckState::Available && state.candidate().exists();
            current.state = if still_available {
                CheckState::Available
            } else {
                CheckState::Failed
            };
            current.changes = if still_available {
                previous.changes
            } else {
                Vec::new()
            };
            current.error = Some(error.clone());
            write(&path, &current)?;
            Err(error)
        }
    }
}

struct Found {
    changes: Vec<Change>,
    waiting_until: Option<i64>,
}

/// Records the newest lock, and stages the newest one that has waited out the cooldown.
fn find_changes(state: &StateDir, options: &Options) -> Result<Found, String> {
    let lock_path = super::lock_path(options.flake);
    let current_text =
        fs::read_to_string(&lock_path).map_err(|e| format!("{}: {e}", lock_path.display()))?;
    let current = Lock::parse(&current_text).map_err(|e| e.to_string())?;
    let flake_path = options.flake.join("flake.nix");
    let flake_text =
        fs::read_to_string(&flake_path).map_err(|e| format!("{}: {e}", flake_path.display()))?;

    let fresh_text = update(state, options, &current_text)?;
    let fresh = Lock::parse(&fresh_text).map_err(|e| e.to_string())?;
    current
        .validate_successor(&fresh)
        .map_err(|e| e.to_string())?;

    let now = now();
    let cutoff = now - options.cooldown;
    let mut history = History::load(&state.history());
    history
        .entries
        .retain(|entry| entry.flake == flake_text && entry.seen_at <= now);
    let seen = history
        .entries
        .last()
        .and_then(|entry| Lock::parse(&entry.lock).ok())
        .is_some_and(|last| last.changes(&fresh).is_empty());
    if !seen && !current.changes(&fresh).is_empty() {
        history.push(Entry {
            seen_at: now,
            flake: flake_text,
            lock: fresh_text,
        });
    }

    let chosen = choose(&mut history, &current, &fresh, cutoff, options.curl)?;
    history
        .save(&state.history())
        .map_err(|e| format!("{}: {e}", state.history().display()))?;

    let target = match &chosen {
        Some(text) => Lock::parse(text).map_err(|e| e.to_string())?,
        None => current.clone(),
    };
    let waiting_until = history
        .entries
        .iter()
        .filter(|entry| entry.seen_at > cutoff)
        .filter(|entry| Lock::parse(&entry.lock).is_ok_and(|l| !target.changes(&l).is_empty()))
        .map(|entry| entry.seen_at + options.cooldown)
        .min();

    match chosen {
        Some(text) => status::write_file(&state.candidate(), text.as_bytes())
            .map_err(|e| format!("{}: {e}", state.candidate().display()))?,
        None => remove(&state.candidate()),
    }
    Ok(Found {
        changes: current.changes(&target),
        waiting_until,
    })
}

/// Runs `nix flake update` into a lock of its own, and returns it.
fn update(state: &StateDir, options: &Options, current_text: &str) -> Result<String, String> {
    let fresh = state.check_dir().join("fresh.lock");
    remove(&fresh);
    let output = Command::new(options.nix)
        .args(["--extra-experimental-features", "nix-command flakes"])
        .args([
            "flake",
            "update",
            "--flake",
            &super::flake_ref(options.flake),
        ])
        .arg("--output-lock-file")
        .arg(&fresh)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("could not run {}: {e}", options.nix.display()))?;
    if !output.status.success() {
        remove(&fresh);
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!("nix flake update failed:\n{}", tail(&stderr, 40)));
    }
    let text = match fs::read_to_string(&fresh) {
        Ok(text) => text,
        Err(e) if e.kind() == io::ErrorKind::NotFound => current_text.to_owned(),
        Err(e) => return Err(format!("{}: {e}", fresh.display())),
    };
    remove(&fresh);
    Ok(text)
}

enum Verdict {
    Install,
    Installed,
    Older,
    Skip(String),
}

/// The newest lock first seen by `cutoff` that can replace `current`. Drops the locks it passes
/// over: ones that `current` already has or is newer than, and ones that root would refuse or
/// whose revisions upstream took back.
fn choose(
    history: &mut History,
    current: &Lock,
    fresh: &Lock,
    cutoff: i64,
    curl: &Path,
) -> Result<Option<String>, String> {
    let pins = current.root_pins().map_err(|e| e.to_string())?;
    let heads = fresh.root_pins().map_err(|e| e.to_string())?;
    let mut index = history.entries.len();
    while index > 0 {
        index -= 1;
        let entry = &history.entries[index];
        if entry.seen_at > cutoff {
            continue;
        }
        let verdict = match Lock::parse(&entry.lock) {
            Ok(lock) => assess(current, &lock, &pins, &heads, curl)?,
            Err(e) => Verdict::Skip(e.to_string()),
        };
        match verdict {
            Verdict::Install => {
                println!("staging the lock first seen at {}", entry.seen_at);
                let text = entry.lock.clone();
                history.entries.drain(..index);
                return Ok(Some(text));
            }
            Verdict::Installed | Verdict::Older => {
                history.entries.drain(..=index);
                return Ok(None);
            }
            Verdict::Skip(reason) => {
                println!(
                    "passing over the lock first seen at {}: {reason}",
                    entry.seen_at
                );
                history.entries.remove(index);
            }
        }
    }
    Ok(None)
}

fn assess(
    current: &Lock,
    lock: &Lock,
    pins: &BTreeMap<String, Pin>,
    heads: &BTreeMap<String, Pin>,
    curl: &Path,
) -> Result<Verdict, String> {
    if current.changes(lock).is_empty() {
        return Ok(Verdict::Installed);
    }
    if let Err(e) = current.validate_successor(lock) {
        return Ok(Verdict::Skip(e.to_string()));
    }
    for (input, pin) in lock.root_pins().map_err(|e| e.to_string())? {
        let before = pins.get(&input);
        if before == Some(&pin) {
            continue;
        }
        let older = before
            .and_then(|b| b.last_modified)
            .zip(pin.last_modified)
            .is_some_and(|(before, after)| after < before);
        if older {
            return Ok(Verdict::Older);
        }
        let Some(head) = heads.get(&input) else {
            continue;
        };
        if head.rev == pin.rev || !on_github(&pin) {
            continue;
        }
        let (Some(owner), Some(repo), Some(rev), Some(head)) = (
            pin.owner.as_deref(),
            pin.repo.as_deref(),
            pin.rev.as_deref(),
            head.rev.as_deref(),
        ) else {
            return Err(format!("{input} is locked without a GitHub commit"));
        };
        if !github::still_on_branch(curl, owner, repo, rev, head)? {
            return Ok(Verdict::Skip(format!(
                "{input}'s {rev} is no longer on the branch it follows"
            )));
        }
    }
    Ok(Verdict::Install)
}

fn on_github(pin: &Pin) -> bool {
    pin.kind.as_deref() == Some("github")
        && pin
            .host
            .as_deref()
            .is_none_or(|host| host.eq_ignore_ascii_case("github.com"))
}

fn write(path: &Path, value: &CheckStatus) -> Result<(), String> {
    status::write(path, value).map_err(|e| format!("{}: {e}", path.display()))
}

fn remove(path: &Path) {
    if let Err(e) = fs::remove_file(path)
        && e.kind() != io::ErrorKind::NotFound
    {
        eprintln!("could not remove {}: {e}", path.display());
    }
}
