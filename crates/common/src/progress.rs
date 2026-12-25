/* SPDX-License-Identifier: MIT
 * Copyright (C) 2026 Jaxxen
 */

//! Reading `nh os switch` output given `--log-format internal-json`.
//!
//! Nix's own lines start with `@nix ` and carry JSON; nh's are plain text, prefixed with `>`.
//! Activity and result type numbers are Nix's `ActivityType` and `ResultType`.

use std::collections::HashMap;

use serde_json::Value;

use crate::status::Phase;

const ACT_COPY_PATHS: u64 = 103;
const ACT_BUILDS: u64 = 104;
const RES_BUILD_LOG_LINE: u64 = 101;
const RES_PROGRESS: u64 = 105;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Copies,
    Builds,
}

#[derive(Debug, Default)]
pub struct Progress {
    activities: HashMap<u64, (Kind, u64, u64)>,
    installing: bool,
}

/// What a line of output means for the log a person reads.
#[derive(Debug, PartialEq, Eq)]
pub enum Line {
    /// Worth keeping: nh's own lines, Nix's messages and build logs.
    Log(String),
    /// Progress bookkeeping only.
    Quiet,
}

impl Progress {
    pub fn feed(&mut self, raw: &str) -> Line {
        let Some(json) = raw.strip_prefix("@nix ") else {
            let text = strip_ansi(raw);
            if is_activation(&text) {
                self.installing = true;
            }
            return if text.trim().is_empty() {
                Line::Quiet
            } else {
                Line::Log(text)
            };
        };
        let Ok(event) = serde_json::from_str::<Value>(json) else {
            return Line::Log(raw.to_owned());
        };
        let action = event.get("action").and_then(Value::as_str);
        let id = event.get("id").and_then(Value::as_u64);
        let kind = event.get("type").and_then(Value::as_u64);
        match (action, id, kind) {
            (Some("start"), Some(id), Some(ACT_COPY_PATHS)) => {
                self.activities.insert(id, (Kind::Copies, 0, 0));
                Line::Quiet
            }
            (Some("start"), Some(id), Some(ACT_BUILDS)) => {
                self.activities.insert(id, (Kind::Builds, 0, 0));
                Line::Quiet
            }
            (Some("result"), Some(id), Some(RES_PROGRESS)) => {
                if let Some(entry) = self.activities.get_mut(&id) {
                    let field = |i: usize| {
                        event
                            .get("fields")
                            .and_then(|f| f.get(i))
                            .and_then(Value::as_u64)
                            .unwrap_or(0)
                    };
                    entry.1 = field(0);
                    entry.2 = field(1).max(entry.1);
                }
                Line::Quiet
            }
            (Some("result"), _, Some(RES_BUILD_LOG_LINE)) => event
                .get("fields")
                .and_then(|f| f.get(0))
                .and_then(Value::as_str)
                .map_or(Line::Quiet, |l| Line::Log(strip_ansi(l))),
            (Some("msg"), _, _) => {
                let level = event.get("level").and_then(Value::as_u64).unwrap_or(0);
                match event.get("msg").and_then(Value::as_str) {
                    Some(msg) if level <= 3 => Line::Log(strip_ansi(msg)),
                    _ => Line::Quiet,
                }
            }
            _ => Line::Quiet,
        }
    }

    fn totals(&self, kind: Kind) -> (u64, u64) {
        self.activities
            .values()
            .filter(|(k, _, _)| *k == kind)
            .fold((0, 0), |(d, e), (_, done, expected)| {
                (d + done, e + expected)
            })
    }

    /// Paths downloaded and built, and how many there are to do.
    pub fn done_expected(&self) -> (u64, u64) {
        let (cd, ce) = self.totals(Kind::Copies);
        let (bd, be) = self.totals(Kind::Builds);
        (cd + bd, ce + be)
    }

    pub fn phase(&self) -> Phase {
        if self.installing {
            return Phase::Installing;
        }
        let (cd, ce) = self.totals(Kind::Copies);
        let (bd, be) = self.totals(Kind::Builds);
        if cd < ce {
            Phase::Downloading
        } else if bd < be {
            Phase::Building
        } else if ce + be > 0 {
            Phase::Downloading
        } else {
            Phase::Preparing
        }
    }
}

fn is_activation(line: &str) -> bool {
    let line = line.trim_start().trim_start_matches('>').trim_start();
    line.starts_with("Activating") || line.starts_with("Switching")
}

pub fn strip_ansi(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' {
            if chars.peek() == Some(&'[') {
                chars.next();
                for c in chars.by_ref() {
                    if ('@'..='~').contains(&c) {
                        break;
                    }
                }
            }
        } else {
            out.push(c);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_downloads_and_builds() {
        let mut p = Progress::default();
        assert_eq!(p.phase(), Phase::Preparing);
        p.feed(r#"@nix {"action":"start","id":1,"level":0,"parent":0,"text":"","type":104}"#);
        p.feed(r#"@nix {"action":"start","id":2,"level":0,"parent":0,"text":"","type":103}"#);
        p.feed(r#"@nix {"action":"result","fields":[0,10,0,0],"id":2,"type":105}"#);
        p.feed(r#"@nix {"action":"result","fields":[0,4,0,0],"id":1,"type":105}"#);
        assert_eq!(p.phase(), Phase::Downloading);
        assert_eq!(p.done_expected(), (0, 14));
        p.feed(r#"@nix {"action":"result","fields":[10,10,0,0],"id":2,"type":105}"#);
        p.feed(r#"@nix {"action":"result","fields":[1,4,1,0],"id":1,"type":105}"#);
        assert_eq!(p.phase(), Phase::Building);
        assert_eq!(p.done_expected(), (11, 14));
        p.feed(r#"@nix {"action":"result","fields":[4,4,0,0],"id":1,"type":105}"#);
        assert_eq!(p.done_expected(), (14, 14));
    }

    #[test]
    fn progress_for_unknown_activities_is_ignored() {
        let mut p = Progress::default();
        p.feed(r#"@nix {"action":"result","fields":[5,9,0,0],"id":7,"type":105}"#);
        assert_eq!(p.done_expected(), (0, 0));
    }

    #[test]
    fn nh_lines_are_logged_and_mark_activation() {
        let mut p = Progress::default();
        assert_eq!(
            p.feed("\u{1b}[32m>\u{1b}[0m Building NixOS configuration"),
            Line::Log("> Building NixOS configuration".into())
        );
        assert_ne!(p.phase(), Phase::Installing);
        p.feed("\u{1b}[32m>\u{1b}[0m Activating configuration");
        assert_eq!(p.phase(), Phase::Installing);
    }

    #[test]
    fn messages_and_build_logs_are_logged() {
        let mut p = Progress::default();
        assert_eq!(
            p.feed(r#"@nix {"action":"msg","level":0,"msg":"error: builder failed"}"#),
            Line::Log("error: builder failed".into())
        );
        assert_eq!(
            p.feed(r#"@nix {"action":"msg","level":5,"msg":"debug noise"}"#),
            Line::Quiet
        );
        assert_eq!(
            p.feed(r#"@nix {"action":"result","fields":["compiling foo"],"id":3,"type":101}"#),
            Line::Log("compiling foo".into())
        );
        assert_eq!(p.feed("@nix {broken"), Line::Log("@nix {broken".into()));
    }

    #[test]
    fn strips_colors() {
        assert_eq!(strip_ansi("\u{1b}[1;31merror:\u{1b}[0m x"), "error: x");
    }
}
