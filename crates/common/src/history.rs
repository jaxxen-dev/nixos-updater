/* SPDX-License-Identifier: MIT
 * Copyright (C) 2026 Jaxxen
 */

//! The locks the check has seen, and when it first saw each, for the cooldown.

use std::io;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::status;

/// The most locks kept. With a weekly check, that's far more than a cooldown needs.
const KEEP: usize = 32;

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
#[serde(default)]
pub struct History {
    /// Oldest first.
    pub entries: Vec<Entry>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    /// When the check first saw this lock.
    pub seen_at: i64,
    /// The `flake.nix` it was locked for. A lock is only good for the same one.
    pub flake: String,
    pub lock: String,
}

impl History {
    /// The history in `path`, or none when it's missing or unreadable.
    pub fn load(path: &Path) -> Self {
        status::read(path).unwrap_or_else(|e| {
            eprintln!("starting the history over: {}: {e}", path.display());
            Self::default()
        })
    }

    pub fn save(&self, path: &Path) -> io::Result<()> {
        status::write(path, self)
    }

    /// Adds a lock first seen at `now`, keeping at most `KEEP`.
    pub fn push(&mut self, entry: Entry) {
        self.entries.push(entry);
        let extra = self.entries.len().saturating_sub(KEEP);
        self.entries.drain(..extra);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(seen_at: i64) -> Entry {
        Entry {
            seen_at,
            flake: "{ }".into(),
            lock: "{}".into(),
        }
    }

    #[test]
    fn keeps_the_newest() {
        let mut history = History::default();
        for seen_at in 0..40 {
            history.push(entry(seen_at));
        }
        assert_eq!(history.entries.len(), KEEP);
        assert_eq!(history.entries[0].seen_at, 8);
        assert_eq!(history.entries[KEEP - 1].seen_at, 39);
    }

    #[test]
    fn round_trips_and_survives_garbage() {
        let dir = std::env::temp_dir().join(format!("nu-history-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("history.json");
        assert_eq!(History::load(&path), History::default());
        let mut history = History::default();
        history.push(entry(5));
        history.save(&path).unwrap();
        assert_eq!(History::load(&path), history);
        std::fs::write(&path, "nope").unwrap();
        assert_eq!(History::load(&path), History::default());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
