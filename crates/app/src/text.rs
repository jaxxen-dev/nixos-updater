/* SPDX-License-Identifier: MIT
 * Copyright (C) 2026 Jaxxen
 */

//! Everything the app says, in plain words.

use jiff::civil::Date;
use jiff::tz::TimeZone;
use jiff::{Timestamp, ToSpan};

use nixos_updater_common::status::Phase;

use crate::model::Screen;
use crate::reminders::Notice;

pub const KEEP_USING: &str =
    "You can keep using your computer while it updates. It may be slower until it's done.";

pub fn title(screen: &Screen) -> &'static str {
    match screen {
        Screen::NotChecked => "Hasn't checked for updates yet",
        Screen::UpToDate { .. } => "Your computer is up to date",
        Screen::Checking => "Checking for updates…",
        Screen::Available { .. } => "Updates are ready",
        Screen::Applying { phase, .. } => match phase {
            Phase::Preparing => "Getting ready to update…",
            Phase::Downloading => "Downloading updates…",
            Phase::Building => "Preparing updates…",
            Phase::Installing => "Installing updates…",
        },
        Screen::Restart => "Restart to finish updating",
        Screen::Failed => "The update didn't finish",
        Screen::CheckFailed => "Couldn't check for updates",
    }
}

pub fn subtitle(screen: &Screen, next_check: Option<i64>, now: i64, tz: &TimeZone) -> String {
    match screen {
        Screen::NotChecked => match next_check {
            Some(t) if t > now => format!(
                "Updates will be checked automatically {}, or you can check now.",
                on(t, now, tz)
            ),
            Some(_) => "Updates will be checked automatically soon, or you can check now.".into(),
            None => "Updates will be checked automatically, or you can check now.".into(),
        },
        Screen::UpToDate { checked_at } => format!("Last checked {}.", when(*checked_at, now, tz)),
        Screen::Checking => "This usually takes less than a minute.".into(),
        Screen::Available { .. } => "Install them now, or choose when to be reminded.".into(),
        Screen::Applying { .. } => KEEP_USING.into(),
        Screen::Restart => {
            "The updates are installed. Some of them only take effect after a restart.".into()
        }
        Screen::Failed => {
            "Nothing was changed, and your computer is fine to use. You can try again later.".into()
        }
        Screen::CheckFailed => "Make sure you're connected to the internet, then try again.".into(),
    }
}

/// Shown under the progress bar.
pub fn progress(done: u64, expected: u64) -> Option<String> {
    (expected > 0).then(|| format!("{}%", done.min(expected) * 100 / expected))
}

pub fn notification(notice: Notice) -> (&'static str, &'static str) {
    match notice {
        Notice::Ready => (
            "Updates are ready",
            "Install them now? You can keep using your computer while it updates.",
        ),
        Notice::Restart => (
            "Restart to finish updating",
            "Your updates are installed. Restart whenever you're ready.",
        ),
        Notice::Failed => (
            "The update didn't finish",
            "Nothing was changed, and your computer is fine to use.",
        ),
    }
}

/// The tray's tooltip: a title and a line under it.
pub fn tooltip(
    screen: &Screen,
    snoozed_until: Option<i64>,
    now: i64,
    tz: &TimeZone,
) -> (String, String) {
    let title = match screen {
        Screen::NotChecked => "Not checked yet".to_owned(),
        Screen::UpToDate { .. } => "Up to date".to_owned(),
        Screen::Applying { done, expected, .. } => match progress(*done, *expected) {
            Some(p) => format!("Updating… {p}"),
            None => "Updating…".to_owned(),
        },
        other => title(other).to_owned(),
    };
    let body = match (screen, snoozed_until.filter(|t| *t > now)) {
        (Screen::Available { .. } | Screen::Restart, Some(t)) => {
            format!("I'll remind you {}.", when(t, now, tz))
        }
        (Screen::Available { .. }, None) => "Click to install them.".to_owned(),
        (Screen::Applying { .. }, _) => "You can keep using your computer.".to_owned(),
        (Screen::UpToDate { checked_at }, _) => {
            format!("Last checked {}.", when(*checked_at, now, tz))
        }
        _ => String::new(),
    };
    (title, body)
}

/// A moment, said relative to now: "today at 3:00 PM", "Monday at 3:00 PM", "December 14".
pub fn when(t: i64, now: i64, tz: &TimeZone) -> String {
    let (Ok(then), Ok(now)) = (Timestamp::from_second(t), Timestamp::from_second(now)) else {
        return "at an unknown time".into();
    };
    let then = then.to_zoned(tz.clone());
    let today = now.to_zoned(tz.clone()).date();
    let day = then.date();
    let time = then.strftime("%-I:%M %p").to_string();
    let offset = |days: i64| today.checked_add(days.days()).unwrap_or(today);
    if day == today {
        format!("today at {time}")
    } else if day == offset(1) {
        format!("tomorrow at {time}")
    } else if day == offset(-1) {
        format!("yesterday at {time}")
    } else if within_week(day, today) {
        format!("{} at {time}", then.strftime("%A"))
    } else {
        then.strftime("%B %-d").to_string()
    }
}

/// `when`, worded to follow a verb: "today at 3:00 PM", but "on Monday at 3:00 PM".
fn on(t: i64, now: i64, tz: &TimeZone) -> String {
    let said = when(t, now, tz);
    if ["today", "tomorrow", "yesterday", "at "]
        .iter()
        .any(|start| said.starts_with(start))
    {
        said
    } else {
        format!("on {said}")
    }
}

fn within_week(day: Date, today: Date) -> bool {
    let distance = day.since(today).map_or(i32::MAX, |s| s.get_days().abs());
    distance < 7
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(s: &str) -> i64 {
        s.parse::<Timestamp>().unwrap().as_second()
    }

    #[test]
    fn says_when_relative_to_today() {
        let tz = TimeZone::UTC;
        let now = at("2026-12-24T12:00:00Z");
        assert_eq!(
            when(at("2026-12-24T15:00:00Z"), now, &tz),
            "today at 3:00 PM"
        );
        assert_eq!(
            when(at("2026-12-23T09:05:00Z"), now, &tz),
            "yesterday at 9:05 AM"
        );
        assert_eq!(
            when(at("2026-12-25T09:00:00Z"), now, &tz),
            "tomorrow at 9:00 AM"
        );
        assert_eq!(
            when(at("2026-12-21T15:00:00Z"), now, &tz),
            "Monday at 3:00 PM"
        );
        assert_eq!(when(at("2026-12-14T15:00:00Z"), now, &tz), "December 14");
    }

    #[test]
    fn follows_the_time_zone() {
        let tz = TimeZone::get("America/Chicago").unwrap();
        let now = at("2026-12-24T18:00:00Z");
        assert_eq!(
            when(at("2026-12-21T21:00:00Z"), now, &tz),
            "Monday at 3:00 PM"
        );
    }

    #[test]
    fn before_the_first_check_it_says_when_that_is() {
        let tz = TimeZone::UTC;
        let now = at("2026-12-24T12:00:00Z");
        let say = |next| subtitle(&Screen::NotChecked, next, now, &tz);
        assert_eq!(
            say(Some(at("2026-12-28T15:00:00Z"))),
            "Updates will be checked automatically on Monday at 3:00 PM, or you can check now."
        );
        assert_eq!(
            say(Some(at("2026-12-25T15:00:00Z"))),
            "Updates will be checked automatically tomorrow at 3:00 PM, or you can check now."
        );
        assert_eq!(
            say(Some(at("2027-01-11T15:00:00Z"))),
            "Updates will be checked automatically on January 11, or you can check now."
        );
        assert_eq!(
            say(Some(at("2026-12-24T11:00:00Z"))),
            "Updates will be checked automatically soon, or you can check now."
        );
        assert_eq!(
            say(None),
            "Updates will be checked automatically, or you can check now."
        );
    }

    #[test]
    fn progress_is_a_percentage() {
        assert_eq!(progress(0, 0), None);
        assert_eq!(progress(1, 3), Some("33%".into()));
        assert_eq!(progress(9, 3), Some("100%".into()));
    }

    #[test]
    fn the_tooltip_mentions_a_snooze() {
        let tz = TimeZone::UTC;
        let now = at("2026-12-24T12:00:00Z");
        let (title, body) = tooltip(
            &Screen::Available { changes: 1 },
            Some(at("2026-12-25T12:00:00Z")),
            now,
            &tz,
        );
        assert_eq!(title, "Updates are ready");
        assert_eq!(body, "I'll remind you tomorrow at 12:00 PM.");
        let (_, body) = tooltip(&Screen::Available { changes: 1 }, Some(now - 1), now, &tz);
        assert_eq!(body, "Click to install them.");
    }
}
