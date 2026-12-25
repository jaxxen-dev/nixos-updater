/* SPDX-License-Identifier: MIT
 * Copyright (C) 2026 Jaxxen
 */

use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum CheckState {
    #[default]
    Never,
    Checking,
    UpToDate,
    Available,
    Failed,
}

/// What the last check found. Written by the check service, and by the apply service once it
/// has installed the candidate.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
#[serde(default)]
pub struct CheckStatus {
    pub state: CheckState,
    /// When a check last finished, successfully.
    pub checked_at: Option<i64>,
    /// When a check last started.
    pub attempted_at: Option<i64>,
    pub changes: Vec<Change>,
    /// The end of the output of the last failed check. Kept next to an available update when a
    /// later check fails, which leaves the update in place.
    pub error: Option<String>,
    /// When newer inputs, which the check saw but holds back for the cooldown, are next due.
    pub waiting_until: Option<i64>,
}

/// One locked input that moved.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct Change {
    pub input: String,
    pub from: Option<Version>,
    pub to: Option<Version>,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
#[serde(default)]
pub struct Version {
    pub rev: Option<String>,
    pub last_modified: Option<i64>,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum ApplyState {
    #[default]
    Idle,
    Running,
    Succeeded,
    Failed,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum Phase {
    #[default]
    Preparing,
    Downloading,
    Building,
    Installing,
}

/// What the apply service is doing, or did last. Written only by the apply service.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
#[serde(default)]
pub struct ApplyStatus {
    pub state: ApplyState,
    pub phase: Phase,
    pub done: u64,
    pub expected: u64,
    pub started_at: Option<i64>,
    pub finished_at: Option<i64>,
    /// The boot an update succeeded in; a different boot means the computer restarted since.
    pub boot_id: Option<String>,
    pub error: Option<String>,
}

/// Reads a status file, or its default when there is none yet.
pub fn read<T: DeserializeOwned + Default>(path: &Path) -> io::Result<T> {
    match fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(io::Error::other),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(T::default()),
        Err(e) => Err(e),
    }
}

/// Replaces a file atomically, readable by everyone.
pub fn write_file(path: &Path, contents: &[u8]) -> io::Result<()> {
    let dir = path.parent().unwrap_or(Path::new("."));
    let name = path
        .file_name()
        .ok_or_else(|| io::Error::other("not a file path"))?;
    let tmp = dir.join(format!(".{}.tmp", name.to_string_lossy()));
    let mut file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o644)
        .open(&tmp)?;
    file.write_all(contents)?;
    file.sync_all()?;
    drop(file);
    fs::rename(&tmp, path)
}

pub fn write<T: Serialize>(path: &Path, value: &T) -> io::Result<()> {
    let mut json = serde_json::to_vec_pretty(value).map_err(io::Error::other)?;
    json.push(b'\n');
    write_file(path, &json)
}

pub fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

pub fn boot_id() -> Option<String> {
    fs::read_to_string("/proc/sys/kernel/random/boot_id")
        .ok()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
}

/// The last `lines` lines of `text`.
pub fn tail(text: &str, lines: usize) -> String {
    let all: Vec<&str> = text.lines().collect();
    all[all.len().saturating_sub(lines)..].join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_file_reads_as_default() {
        let dir = std::env::temp_dir().join(format!("nu-status-{}", std::process::id()));
        let status: CheckStatus = read(&dir.join("nothing.json")).unwrap();
        assert_eq!(status, CheckStatus::default());
    }

    #[test]
    fn round_trips_and_replaces() {
        let dir = std::env::temp_dir().join(format!("nu-status-rt-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("status.json");
        let status = CheckStatus {
            state: CheckState::Available,
            checked_at: Some(10),
            attempted_at: Some(9),
            changes: vec![Change {
                input: "nixpkgs".into(),
                from: Some(Version {
                    rev: Some("a".into()),
                    last_modified: Some(1),
                }),
                to: Some(Version {
                    rev: Some("b".into()),
                    last_modified: Some(2),
                }),
            }],
            error: None,
            waiting_until: Some(20),
        };
        write(&path, &status).unwrap();
        assert_eq!(read::<CheckStatus>(&path).unwrap(), status);
        write(&path, &CheckStatus::default()).unwrap();
        assert_eq!(read::<CheckStatus>(&path).unwrap(), CheckStatus::default());
        let mode = fs::metadata(&path).unwrap().permissions();
        assert_eq!(
            std::os::unix::fs::PermissionsExt::mode(&mode) & 0o777,
            0o644
        );
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn unknown_and_missing_fields_are_tolerated() {
        let status: ApplyStatus =
            serde_json::from_str(r#"{"state":"running","future":true}"#).unwrap();
        assert_eq!(status.state, ApplyState::Running);
        assert_eq!(status.phase, Phase::Preparing);
    }

    #[test]
    fn tail_keeps_the_last_lines() {
        assert_eq!(tail("a\nb\nc\nd", 2), "c\nd");
        assert_eq!(tail("a", 5), "a");
        assert_eq!(tail("", 5), "");
    }
}
