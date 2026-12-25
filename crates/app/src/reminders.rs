/* SPDX-License-Identifier: MIT
 * Copyright (C) 2026 Jaxxen
 */

//! When to bring up a waiting update or restart, and the snoozes that put it off.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::model::Screen;

/// Brought up again at login only if the last reminder is at least this old, so a restart of
/// the app itself doesn't repeat one.
const LOGIN_GRACE: i64 = 3_600;

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
#[serde(default)]
pub struct Reminder {
    pub snoozed_until: Option<i64>,
    pub notified_at: Option<i64>,
    /// Which update or restart the last reminder was about.
    pub notified_for: Option<i64>,
}

impl Reminder {
    pub fn snoozed(&self, now: i64) -> bool {
        self.snoozed_until.is_some_and(|t| now < t)
    }

    fn due(&self, key: Option<i64>, now: i64, interval: i64, login: bool) -> bool {
        if self.snoozed(now) {
            return false;
        }
        if self.notified_for != key {
            return true;
        }
        let wait = if login { LOGIN_GRACE } else { interval };
        self.notified_at.is_none_or(|t| now - t >= wait)
    }

    pub fn notified(&mut self, key: Option<i64>, now: i64) {
        self.notified_at = Some(now);
        self.notified_for = key;
    }

    pub fn snooze(&mut self, until: i64) {
        self.snoozed_until = Some(until);
        self.notified_at = None;
    }
}

/// The desktop user's own state, kept apart from what root writes.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
#[serde(default)]
pub struct UserState {
    pub update: Reminder,
    pub restart: Reminder,
    pub failure_notified_for: Option<i64>,
    pub failure_dismissed_for: Option<i64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Notice {
    Ready,
    Restart,
    Failed,
}

/// What `screen` asks to be brought up now, if anything. `key` identifies the update (when it
/// was found), the restart (when the update finished) or the failure (when it happened).
pub fn due(
    screen: &Screen,
    key: Option<i64>,
    user: &UserState,
    now: i64,
    interval: i64,
    login: bool,
) -> Option<Notice> {
    match screen {
        Screen::Available { .. } if user.update.due(key, now, interval, login) => {
            Some(Notice::Ready)
        }
        Screen::Restart if user.restart.due(key, now, interval, login) => Some(Notice::Restart),
        Screen::Failed if user.failure_notified_for != key => Some(Notice::Failed),
        _ => None,
    }
}

impl UserState {
    pub fn path() -> PathBuf {
        let base = std::env::var_os("XDG_STATE_HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .or_else(|| {
                std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local").join("state"))
            })
            .unwrap_or_else(|| PathBuf::from("/nonexistent"));
        base.join("nixos-updater").join("state.json")
    }

    pub fn load(path: &Path) -> Self {
        nixos_updater_common::status::read(path).unwrap_or_default()
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        nixos_updater_common::status::write(path, self)
    }

    /// Records a reminder as shown.
    pub fn notified(&mut self, notice: Notice, key: Option<i64>, now: i64) {
        match notice {
            Notice::Ready => self.update.notified(key, now),
            Notice::Restart => self.restart.notified(key, now),
            Notice::Failed => self.failure_notified_for = key,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DAY: i64 = 86_400;
    const AVAILABLE: Screen = Screen::Available { changes: 2 };

    #[test]
    fn a_new_update_is_brought_up_once_then_daily() {
        let mut user = UserState::default();
        assert_eq!(
            due(&AVAILABLE, Some(1), &user, 1_000, DAY, false),
            Some(Notice::Ready)
        );
        user.notified(Notice::Ready, Some(1), 1_000);
        assert_eq!(due(&AVAILABLE, Some(1), &user, 5_000, DAY, false), None);
        assert_eq!(
            due(&AVAILABLE, Some(1), &user, 1_000 + DAY, DAY, false),
            Some(Notice::Ready)
        );
    }

    #[test]
    fn a_newer_update_is_brought_up_at_once() {
        let mut user = UserState::default();
        user.notified(Notice::Ready, Some(1), 1_000);
        assert_eq!(
            due(&AVAILABLE, Some(2), &user, 1_001, DAY, false),
            Some(Notice::Ready)
        );
    }

    #[test]
    fn a_snooze_holds_then_reminds_as_soon_as_it_ends() {
        let mut user = UserState::default();
        user.notified(Notice::Ready, Some(1), 1_000);
        user.update.snooze(1_000 + 3_600);
        assert_eq!(
            due(&AVAILABLE, Some(1), &user, 1_000 + 3_599, DAY, false),
            None
        );
        assert_eq!(
            due(&AVAILABLE, Some(2), &user, 1_000 + 3_599, DAY, false),
            None
        );
        assert_eq!(
            due(&AVAILABLE, Some(1), &user, 1_000 + 3_600, DAY, false),
            Some(Notice::Ready)
        );
    }

    #[test]
    fn login_reminds_unless_it_just_did() {
        let mut user = UserState::default();
        user.notified(Notice::Ready, Some(1), 1_000);
        assert_eq!(due(&AVAILABLE, Some(1), &user, 1_600, DAY, true), None);
        assert_eq!(
            due(&AVAILABLE, Some(1), &user, 1_000 + LOGIN_GRACE, DAY, true),
            Some(Notice::Ready)
        );
    }

    #[test]
    fn restart_reminders_are_separate() {
        let mut user = UserState::default();
        user.update.snooze(10_000);
        assert_eq!(
            due(&Screen::Restart, Some(5), &user, 100, DAY, false),
            Some(Notice::Restart)
        );
        user.notified(Notice::Restart, Some(5), 100);
        assert_eq!(due(&Screen::Restart, Some(5), &user, 200, DAY, false), None);
    }

    #[test]
    fn a_failure_is_brought_up_once() {
        let mut user = UserState::default();
        assert_eq!(
            due(&Screen::Failed, Some(7), &user, 100, DAY, false),
            Some(Notice::Failed)
        );
        user.notified(Notice::Failed, Some(7), 100);
        assert_eq!(
            due(&Screen::Failed, Some(7), &user, 100 + 2 * DAY, DAY, true),
            None
        );
        assert_eq!(
            due(&Screen::Failed, Some(8), &user, 101, DAY, false),
            Some(Notice::Failed)
        );
    }

    #[test]
    fn quiet_screens_never_remind() {
        let user = UserState::default();
        for screen in [
            Screen::NotChecked,
            Screen::UpToDate { checked_at: 0 },
            Screen::Checking,
            Screen::CheckFailed,
            Screen::Applying {
                phase: nixos_updater_common::status::Phase::Downloading,
                done: 0,
                expected: 0,
            },
        ] {
            assert_eq!(due(&screen, Some(1), &user, 100, DAY, true), None);
        }
    }

    #[test]
    fn state_round_trips() {
        let dir = std::env::temp_dir().join(format!("nu-user-{}", std::process::id()));
        let path = dir.join("deeper").join("state.json");
        let mut user = UserState::default();
        user.update.snooze(99);
        user.failure_dismissed_for = Some(3);
        user.save(&path).unwrap();
        assert_eq!(UserState::load(&path), user);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
