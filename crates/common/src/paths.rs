/* SPDX-License-Identifier: MIT
 * Copyright (C) 2026 Jaxxen
 */

use std::path::{Path, PathBuf};

pub const DEFAULT_STATE_DIR: &str = "/var/lib/nixos-updater";

/// The layout of the state directory.
///
/// `check/` belongs to the unprivileged check service and `apply/` to root; the desktop app only
/// reads both.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StateDir {
    root: PathBuf,
}

impl StateDir {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn check_dir(&self) -> PathBuf {
        self.root.join("check")
    }

    pub fn apply_dir(&self) -> PathBuf {
        self.root.join("apply")
    }

    pub fn check_status(&self) -> PathBuf {
        self.check_dir().join("status.json")
    }

    pub fn candidate(&self) -> PathBuf {
        self.check_dir().join("candidate.lock")
    }

    pub fn history(&self) -> PathBuf {
        self.check_dir().join("history.json")
    }

    pub fn apply_status(&self) -> PathBuf {
        self.apply_dir().join("status.json")
    }

    pub fn apply_log(&self) -> PathBuf {
        self.apply_dir().join("apply.log")
    }

    pub fn previous_lock(&self) -> PathBuf {
        self.apply_dir().join("previous.lock")
    }

    pub fn busy(&self) -> PathBuf {
        self.root.join("busy.lock")
    }
}

impl Default for StateDir {
    fn default() -> Self {
        Self::new(DEFAULT_STATE_DIR)
    }
}
