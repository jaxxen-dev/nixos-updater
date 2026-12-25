/* SPDX-License-Identifier: MIT
 * Copyright (C) 2026 Jaxxen
 */

use std::collections::VecDeque;
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use nixos_updater_common::lock::Lock;
use nixos_updater_common::paths::StateDir;
use nixos_updater_common::progress::{Line, Progress};
use nixos_updater_common::status::{
    self, ApplyState, ApplyStatus, CheckState, CheckStatus, Phase, boot_id, now,
};

const ERROR_LINES: usize = 40;
const WRITE_INTERVAL: Duration = Duration::from_millis(300);

pub fn run(state: &StateDir, flake: &Path, hostname: &str, nh: &Path) -> Result<(), String> {
    let busy = super::busy(state).map_err(|e| format!("{}: {e}", state.busy().display()))?;
    busy.lock()
        .map_err(|e| format!("{}: {e}", state.busy().display()))?;

    let check_path = state.check_status();
    let mut check: CheckStatus = status::read(&check_path).unwrap_or_default();
    let candidate_path = state.candidate();
    if check.state != CheckState::Available || !candidate_path.exists() {
        println!("there is no update to apply");
        return Ok(());
    }

    if let Err(e) = fs::remove_file(state.previous_lock())
        && e.kind() != io::ErrorKind::NotFound
    {
        return Err(format!("{}: {e}", state.previous_lock().display()));
    }
    let mut apply = ApplyStatus {
        state: ApplyState::Running,
        started_at: Some(now()),
        boot_id: boot_id(),
        ..ApplyStatus::default()
    };
    write(&state.apply_status(), &apply)?;

    let lock_path = super::lock_path(flake);
    let prepared = prepare(&candidate_path, &lock_path);
    let (current_text, candidate_text) = match prepared {
        Ok(texts) => texts,
        Err(error) => return fail(state, &mut apply, error),
    };

    if let Err(e) = status::write_file(&state.previous_lock(), current_text.as_bytes()) {
        return fail(
            state,
            &mut apply,
            format!("could not back up flake.lock: {e}"),
        );
    }
    if let Err(e) = status::write_file(&lock_path, candidate_text.as_bytes()) {
        return fail(
            state,
            &mut apply,
            format!("could not write flake.lock: {e}"),
        );
    }

    match switch(state, flake, hostname, nh, &mut apply) {
        Ok(()) => {
            apply.state = ApplyState::Succeeded;
            apply.phase = Phase::Installing;
            apply.done = apply.expected;
            apply.finished_at = Some(now());
            apply.boot_id = boot_id();
            apply.error = None;
            write(&state.apply_status(), &apply)?;
            check.state = CheckState::UpToDate;
            check.changes.clear();
            check.error = None;
            write_check(&check_path, &check)?;
            if let Err(e) = fs::remove_file(&candidate_path) {
                eprintln!("could not remove {}: {e}", candidate_path.display());
            }
            println!("updated");
            Ok(())
        }
        Err(error) => {
            if let Err(e) = status::write_file(&lock_path, current_text.as_bytes()) {
                eprintln!("could not restore flake.lock: {e}");
            }
            fail(state, &mut apply, error)
        }
    }
}

/// Reads both locks, refusing a candidate anyone but its owner could have changed, or one that
/// changes where an input comes from.
fn prepare(candidate_path: &Path, lock_path: &Path) -> Result<(String, String), String> {
    let meta =
        fs::metadata(candidate_path).map_err(|e| format!("{}: {e}", candidate_path.display()))?;
    if meta.mode() & 0o022 != 0 {
        return Err(format!(
            "{} is writable by others; not installing it",
            candidate_path.display()
        ));
    }
    let current_text =
        fs::read_to_string(lock_path).map_err(|e| format!("{}: {e}", lock_path.display()))?;
    let candidate_text = fs::read_to_string(candidate_path)
        .map_err(|e| format!("{}: {e}", candidate_path.display()))?;
    let current = Lock::parse(&current_text).map_err(|e| e.to_string())?;
    let candidate = Lock::parse(&candidate_text).map_err(|e| e.to_string())?;
    current
        .validate_successor(&candidate)
        .map_err(|e| format!("{e}; not installing it"))?;
    Ok((current_text, candidate_text))
}

fn switch(
    state: &StateDir,
    flake: &Path,
    hostname: &str,
    nh: &Path,
    apply: &mut ApplyStatus,
) -> Result<(), String> {
    let mut log = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o644)
        .open(state.apply_log())
        .map_err(|e| format!("{}: {e}", state.apply_log().display()))?;

    let mut child = Command::new(nh)
        .args(["os", "switch", "--bypass-root-check", "--no-rom"])
        .args(["--diff", "never", "--log-format", "internal-json"])
        .args(["--no-update-lock-file", "--no-write-lock-file"])
        .args(["--hostname", hostname])
        .arg(super::flake_ref(flake))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("could not run {}: {e}", nh.display()))?;

    let (tx, rx) = mpsc::channel();
    let readers = [
        forward(
            child
                .stdout
                .take()
                .map(|s| Box::new(s) as Box<dyn Read + Send>),
            tx.clone(),
        ),
        forward(
            child
                .stderr
                .take()
                .map(|s| Box::new(s) as Box<dyn Read + Send>),
            tx,
        ),
    ];

    let mut progress = Progress::default();
    let mut recent: VecDeque<String> = VecDeque::with_capacity(ERROR_LINES);
    let mut last_write = Instant::now();
    for raw in rx {
        if let Line::Log(text) = progress.feed(&raw) {
            let _ = writeln!(log, "{text}");
            if recent.len() == ERROR_LINES {
                recent.pop_front();
            }
            recent.push_back(text);
        }
        let (done, expected) = progress.done_expected();
        let phase = progress.phase();
        let changed = phase != apply.phase || done != apply.done || expected != apply.expected;
        if changed && (phase != apply.phase || last_write.elapsed() >= WRITE_INTERVAL) {
            apply.phase = phase;
            apply.done = done;
            apply.expected = expected;
            let _ = status::write(&state.apply_status(), apply);
            last_write = Instant::now();
        }
    }
    for reader in readers.into_iter().flatten() {
        let _ = reader.join();
    }
    let exit = child
        .wait()
        .map_err(|e| format!("could not wait for nh: {e}"))?;
    let _ = log.flush();
    if exit.success() {
        Ok(())
    } else {
        let lines: Vec<String> = recent.into_iter().collect();
        Err(format!(
            "nh os switch failed ({exit}):\n{}",
            lines.join("\n")
        ))
    }
}

fn forward(
    stream: Option<Box<dyn Read + Send>>,
    tx: mpsc::Sender<String>,
) -> Option<thread::JoinHandle<()>> {
    let stream = stream?;
    Some(thread::spawn(move || {
        let mut reader = BufReader::new(stream);
        let mut buf = Vec::new();
        loop {
            buf.clear();
            match reader.read_until(b'\n', &mut buf) {
                Ok(0) | Err(_) => break,
                Ok(_) => {
                    let line = String::from_utf8_lossy(&buf);
                    if tx
                        .send(line.trim_end_matches(['\n', '\r']).to_owned())
                        .is_err()
                    {
                        break;
                    }
                }
            }
        }
    }))
}

fn fail(state: &StateDir, apply: &mut ApplyStatus, error: String) -> Result<(), String> {
    apply.state = ApplyState::Failed;
    apply.finished_at = Some(now());
    apply.error = Some(error.clone());
    write(&state.apply_status(), apply)?;
    if let Ok(mut log) = OpenOptions::new().append(true).open(state.apply_log()) {
        let _ = writeln!(log, "{error}");
    } else {
        let _ = File::create(state.apply_log()).and_then(|mut f| writeln!(f, "{error}"));
    }
    Err(error)
}

fn write(path: &Path, value: &ApplyStatus) -> Result<(), String> {
    status::write(path, value).map_err(|e| format!("{}: {e}", path.display()))
}

fn write_check(path: &Path, value: &CheckStatus) -> Result<(), String> {
    status::write(path, value).map_err(|e: io::Error| format!("{}: {e}", path.display()))
}
