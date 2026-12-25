/* SPDX-License-Identifier: MIT
 * Copyright (C) 2026 Jaxxen
 */

//! What the system services last wrote, and the one screen that follows from it.

use nixos_updater_common::paths::StateDir;
use nixos_updater_common::status::{self, ApplyState, ApplyStatus, CheckState, CheckStatus, Phase};

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Snapshot {
    pub check: CheckStatus,
    pub apply: ApplyStatus,
}

impl Snapshot {
    pub fn read(state: &StateDir) -> Self {
        Self {
            check: status::read(&state.check_status()).unwrap_or_default(),
            apply: status::read(&state.apply_status()).unwrap_or_default(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Screen {
    /// Before the first check, so there's nothing to say about updates yet.
    NotChecked,
    UpToDate {
        checked_at: i64,
    },
    Checking,
    Available {
        changes: usize,
    },
    Applying {
        phase: Phase,
        done: u64,
        expected: u64,
    },
    Restart,
    Failed,
    CheckFailed,
}

impl Screen {
    /// Screens of the same kind share a transition; only a new kind animates in.
    pub fn kind(&self) -> u8 {
        match self {
            Self::UpToDate { .. } => 0,
            Self::Checking => 1,
            Self::Available { .. } => 2,
            Self::Applying { .. } => 3,
            Self::Restart => 4,
            Self::Failed => 5,
            Self::CheckFailed => 6,
            Self::NotChecked => 7,
        }
    }

    pub fn busy(&self) -> bool {
        matches!(self, Self::Checking | Self::Applying { .. })
    }
}

/// `boot` is this boot's id: an update that finished in an earlier boot needs no restart, and
/// one still running in an earlier boot was cut off by it.
pub fn screen(snapshot: &Snapshot, boot: Option<&str>, dismissed_failure: Option<i64>) -> Screen {
    let apply = &snapshot.apply;
    let this_boot = apply.boot_id.is_some() && apply.boot_id.as_deref() == boot;
    let available = snapshot.check.state == CheckState::Available;
    match apply.state {
        ApplyState::Running if this_boot || apply.boot_id.is_none() => {
            return Screen::Applying {
                phase: apply.phase,
                done: apply.done,
                expected: apply.expected,
            };
        }
        ApplyState::Running if available && dismissed_failure != apply.started_at => {
            return Screen::Failed;
        }
        ApplyState::Succeeded if this_boot => return Screen::Restart,
        ApplyState::Failed if available && dismissed_failure != apply.finished_at => {
            return Screen::Failed;
        }
        _ => {}
    }
    match snapshot.check.state {
        CheckState::Checking => Screen::Checking,
        CheckState::Available => Screen::Available {
            changes: snapshot.check.changes.len(),
        },
        CheckState::Failed => Screen::CheckFailed,
        CheckState::Never | CheckState::UpToDate => match snapshot.check.checked_at {
            Some(checked_at) => Screen::UpToDate { checked_at },
            None => Screen::NotChecked,
        },
    }
}

/// What dismissing the failure screen records, so the same failure isn't shown again.
pub fn failure_key(apply: &ApplyStatus) -> Option<i64> {
    match apply.state {
        ApplyState::Running => apply.started_at,
        _ => apply.finished_at,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nixos_updater_common::status::Change;

    fn available() -> CheckStatus {
        CheckStatus {
            state: CheckState::Available,
            checked_at: Some(100),
            changes: vec![Change {
                input: "nixpkgs".into(),
                from: None,
                to: None,
            }],
            ..CheckStatus::default()
        }
    }

    fn snap(check: CheckStatus, apply: ApplyStatus) -> Snapshot {
        Snapshot { check, apply }
    }

    #[test]
    fn before_the_first_check_it_says_so() {
        assert_eq!(
            screen(&Snapshot::default(), Some("b"), None),
            Screen::NotChecked
        );
    }

    #[test]
    fn an_available_update_is_offered() {
        assert_eq!(
            screen(&snap(available(), ApplyStatus::default()), Some("b"), None),
            Screen::Available { changes: 1 }
        );
    }

    #[test]
    fn a_running_update_wins() {
        let apply = ApplyStatus {
            state: ApplyState::Running,
            phase: Phase::Downloading,
            done: 3,
            expected: 9,
            boot_id: Some("b".into()),
            ..ApplyStatus::default()
        };
        assert_eq!(
            screen(&snap(available(), apply), Some("b"), None),
            Screen::Applying {
                phase: Phase::Downloading,
                done: 3,
                expected: 9
            }
        );
    }

    #[test]
    fn an_update_cut_off_by_a_restart_is_a_failure() {
        let apply = ApplyStatus {
            state: ApplyState::Running,
            started_at: Some(50),
            boot_id: Some("old".into()),
            ..ApplyStatus::default()
        };
        let s = snap(available(), apply);
        assert_eq!(screen(&s, Some("new"), None), Screen::Failed);
        assert_eq!(
            screen(&s, Some("new"), failure_key(&s.apply)),
            Screen::Available { changes: 1 }
        );
    }

    #[test]
    fn a_finished_update_asks_for_a_restart_until_the_next_boot() {
        let apply = ApplyStatus {
            state: ApplyState::Succeeded,
            boot_id: Some("b".into()),
            ..ApplyStatus::default()
        };
        let check = CheckStatus {
            state: CheckState::UpToDate,
            checked_at: Some(100),
            ..CheckStatus::default()
        };
        let s = snap(check, apply);
        assert_eq!(screen(&s, Some("b"), None), Screen::Restart);
        assert_eq!(
            screen(&s, Some("after"), None),
            Screen::UpToDate { checked_at: 100 }
        );
    }

    #[test]
    fn a_failure_shows_until_dismissed() {
        let apply = ApplyStatus {
            state: ApplyState::Failed,
            finished_at: Some(200),
            ..ApplyStatus::default()
        };
        let s = snap(available(), apply);
        assert_eq!(screen(&s, Some("b"), None), Screen::Failed);
        assert_eq!(
            screen(&s, Some("b"), Some(200)),
            Screen::Available { changes: 1 }
        );
    }

    #[test]
    fn an_old_failure_is_forgotten_once_a_check_finds_nothing() {
        let apply = ApplyStatus {
            state: ApplyState::Failed,
            finished_at: Some(200),
            ..ApplyStatus::default()
        };
        let check = CheckStatus {
            state: CheckState::UpToDate,
            checked_at: Some(300),
            ..CheckStatus::default()
        };
        assert_eq!(
            screen(&snap(check, apply), Some("b"), None),
            Screen::UpToDate { checked_at: 300 }
        );
    }

    #[test]
    fn a_failed_check_is_its_own_screen() {
        let check = CheckStatus {
            state: CheckState::Failed,
            ..CheckStatus::default()
        };
        assert_eq!(
            screen(&snap(check, ApplyStatus::default()), Some("b"), None),
            Screen::CheckFailed
        );
    }
}
