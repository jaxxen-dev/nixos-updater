/* SPDX-License-Identifier: MIT
 * Copyright (C) 2026 Jaxxen
 */

//! The app's two configuration files: what the system does, which the NixOS module writes to
//! `/etc`, and how the window looks, which the home-manager module writes to the user's own
//! configuration. Anything a file leaves out takes its default.

use std::fmt;
use std::path::{Path, PathBuf};

use iced::Color;
use serde::Deserialize;
use serde::de::{self, DeserializeOwned, Deserializer};

use nixos_updater_common::paths::DEFAULT_STATE_DIR;

pub const SYSTEM_PATH: &str = "/etc/nixos-updater/config.toml";

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Config {
    pub system: System,
    pub ui: Ui,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct System {
    pub state_dir: PathBuf,
    pub check_unit: String,
    /// The timer that starts `check_unit`, which says when the next check is.
    pub check_timer: String,
    pub apply_unit: String,
    /// How long "Remind me later" can wait, in the order offered.
    pub snooze: Vec<Duration>,
    /// What the notification's "Remind me later" button picks.
    pub default_snooze: Duration,
    /// How often a waiting update or restart is brought up again.
    pub reminder_interval: Duration,
}

impl Default for System {
    fn default() -> Self {
        Self {
            state_dir: PathBuf::from(DEFAULT_STATE_DIR),
            check_unit: "nixos-updater-check.service".into(),
            check_timer: "nixos-updater-check.timer".into(),
            apply_unit: "nixos-updater-apply.service".into(),
            snooze: ["1h", "4h", "1d", "3d", "1w"]
                .iter()
                .map(|s| s.parse().expect("valid default"))
                .collect(),
            default_snooze: Duration(86_400),
            reminder_interval: Duration(86_400),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Ui {
    pub color_scheme: Scheme,
    pub style: Style,
    pub tray: Tray,
}

impl Default for Ui {
    fn default() -> Self {
        Self {
            color_scheme: Scheme::Auto,
            style: Style::default(),
            tray: Tray::default(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Scheme {
    Auto,
    Light,
    Dark,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Style {
    /// A font family. Unset follows the desktop, then fontconfig.
    pub font: Option<String>,
    /// The font for the update log. Unset follows the desktop, then fontconfig.
    pub monospace_font: Option<String>,
    /// In logical pixels. Unset follows the desktop's font size.
    pub font_size: Option<f32>,
    pub width: f32,
    pub height: f32,
    pub radius: f32,
    pub border_width: f32,
    pub padding: f32,
    /// Ask the compositor to blur what is behind a translucent background.
    pub blur: bool,
    /// Use the desktop's title bar instead of drawing a border.
    pub decorations: bool,
    pub animations: bool,
    pub animation_ms: u64,
    pub light: Palette,
    pub dark: Palette,
}

impl Default for Style {
    fn default() -> Self {
        Self {
            font: None,
            monospace_font: None,
            font_size: None,
            width: 480.0,
            height: 300.0,
            radius: 18.0,
            border_width: 1.0,
            padding: 22.0,
            blur: true,
            decorations: false,
            animations: true,
            animation_ms: 280,
            light: Palette::LIGHT,
            dark: Palette::DARK,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Palette {
    pub background: Hex,
    pub foreground: Hex,
    pub muted: Hex,
    pub border: Hex,
    /// Button backgrounds.
    pub surface: Hex,
    pub accent: Hex,
    /// Text on the accent color.
    pub accent_foreground: Hex,
    pub success: Hex,
    pub danger: Hex,
}

impl Palette {
    pub const LIGHT: Self = Self {
        background: Hex::rgba(0xfb, 0xfb, 0xfd, 0xf2),
        foreground: Hex::rgba(0x1d, 0x21, 0x29, 0xff),
        muted: Hex::rgba(0x5d, 0x64, 0x72, 0xff),
        border: Hex::rgba(0x00, 0x00, 0x00, 0x26),
        surface: Hex::rgba(0x00, 0x00, 0x00, 0x0f),
        accent: Hex::rgba(0x2f, 0x74, 0xf0, 0xff),
        accent_foreground: Hex::rgba(0xff, 0xff, 0xff, 0xff),
        success: Hex::rgba(0x24, 0x9a, 0x58, 0xff),
        danger: Hex::rgba(0xd6, 0x45, 0x45, 0xff),
    };
    pub const DARK: Self = Self {
        background: Hex::rgba(0x1b, 0x1d, 0x23, 0xf0),
        foreground: Hex::rgba(0xe9, 0xeb, 0xf0, 0xff),
        muted: Hex::rgba(0x9c, 0xa3, 0xaf, 0xff),
        border: Hex::rgba(0xff, 0xff, 0xff, 0x2b),
        surface: Hex::rgba(0xff, 0xff, 0xff, 0x14),
        accent: Hex::rgba(0x5c, 0x9c, 0xff, 0xff),
        accent_foreground: Hex::rgba(0x0b, 0x10, 0x20, 0xff),
        success: Hex::rgba(0x3d, 0xd6, 0x84, 0xff),
        danger: Hex::rgba(0xff, 0x6b, 0x6b, 0xff),
    };
}

impl Default for Palette {
    fn default() -> Self {
        Self::DARK
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Tray {
    pub icon: String,
    pub icon_available: String,
    pub icon_updating: String,
    pub icon_restart: String,
    pub icon_failed: String,
}

impl Default for Tray {
    fn default() -> Self {
        Self {
            icon: "update-none".into(),
            icon_available: "update-low".into(),
            icon_updating: "update-medium".into(),
            icon_restart: "system-reboot".into(),
            icon_failed: "update-high".into(),
        }
    }
}

/// A color written `#rgb`, `#rrggbb` or `#rrggbbaa`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Hex([u8; 4]);

impl Hex {
    pub const fn rgba(r: u8, g: u8, b: u8, a: u8) -> Self {
        Self([r, g, b, a])
    }

    pub fn color(self) -> Color {
        let [r, g, b, a] = self.0;
        Color::from_rgba8(r, g, b, f32::from(a) / 255.0)
    }
}

impl std::str::FromStr for Hex {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, String> {
        let hex = s
            .strip_prefix('#')
            .ok_or_else(|| format!("{s:?} should start with #"))?;
        let digits: Vec<u8> = hex
            .chars()
            .map(|c| c.to_digit(16).map(|d| d as u8))
            .collect::<Option<_>>()
            .ok_or_else(|| format!("{s:?} is not hexadecimal"))?;
        let pair = |i: usize| digits[i] * 16 + digits[i + 1];
        match digits.len() {
            3 => Ok(Self([digits[0] * 17, digits[1] * 17, digits[2] * 17, 255])),
            6 => Ok(Self([pair(0), pair(2), pair(4), 255])),
            8 => Ok(Self([pair(0), pair(2), pair(4), pair(6)])),
            _ => Err(format!("{s:?} should be #rgb, #rrggbb or #rrggbbaa")),
        }
    }
}

impl<'de> Deserialize<'de> for Hex {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        String::deserialize(d)?.parse().map_err(de::Error::custom)
    }
}

/// A duration written like `30m`, `4h`, `1d` or `1w`, in seconds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Duration(pub i64);

impl std::str::FromStr for Duration {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, String> {
        let s = s.trim();
        let split = s
            .find(|c: char| !c.is_ascii_digit())
            .ok_or_else(|| format!("{s:?} needs a unit: s, m, h, d or w"))?;
        let (number, unit) = s.split_at(split);
        let number: i64 = number
            .parse()
            .map_err(|_| format!("{s:?} should start with a number"))?;
        let unit = match unit {
            "s" => 1,
            "m" => 60,
            "h" => 3_600,
            "d" => 86_400,
            "w" => 604_800,
            _ => return Err(format!("{s:?} needs a unit: s, m, h, d or w")),
        };
        if number <= 0 {
            return Err(format!("{s:?} should be longer than nothing"));
        }
        Ok(Self(number * unit))
    }
}

impl<'de> Deserialize<'de> for Duration {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        String::deserialize(d)?.parse().map_err(de::Error::custom)
    }
}

impl fmt::Display for Duration {
    /// How the snooze menu says it: "1 hour", "Tomorrow", "3 days".
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let s = self.0;
        let plural = |n: i64, unit: &str| {
            if n == 1 {
                format!("1 {unit}")
            } else {
                format!("{n} {unit}s")
            }
        };
        let text = if s == 86_400 {
            "Tomorrow".to_owned()
        } else if s % 604_800 == 0 {
            plural(s / 604_800, "week")
        } else if s % 86_400 == 0 {
            plural(s / 86_400, "day")
        } else if s % 3_600 == 0 {
            plural(s / 3_600, "hour")
        } else if s % 60 == 0 {
            plural(s / 60, "minute")
        } else {
            plural(s, "second")
        };
        f.write_str(&text)
    }
}

/// The user's configuration file.
pub fn ui_path() -> PathBuf {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
        .unwrap_or_else(|| PathBuf::from("/nonexistent"));
    base.join("nixos-updater").join("config.toml")
}

/// A configuration file, or the defaults with the reason they were used.
pub fn load<T: DeserializeOwned + Default>(path: &Path) -> (T, Option<String>) {
    match std::fs::read_to_string(path) {
        Ok(text) => parse(path, &text),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => (T::default(), None),
        Err(e) => (T::default(), Some(format!("{}: {e}", path.display()))),
    }
}

pub fn parse<T: DeserializeOwned + Default>(path: &Path, text: &str) -> (T, Option<String>) {
    match toml::from_str(text) {
        Ok(value) => (value, None),
        Err(e) => (T::default(), Some(format!("{}: {e}", path.display()))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_colors() {
        assert_eq!("#fff".parse::<Hex>(), Ok(Hex::rgba(255, 255, 255, 255)));
        assert_eq!("#102030".parse::<Hex>(), Ok(Hex::rgba(16, 32, 48, 255)));
        assert_eq!("#10203040".parse::<Hex>(), Ok(Hex::rgba(16, 32, 48, 64)));
        assert!("102030".parse::<Hex>().is_err());
        assert!("#12345".parse::<Hex>().is_err());
        assert!("#gggggg".parse::<Hex>().is_err());
    }

    #[test]
    fn parses_durations() {
        assert_eq!("90s".parse(), Ok(Duration(90)));
        assert_eq!("30m".parse(), Ok(Duration(1_800)));
        assert_eq!("4h".parse(), Ok(Duration(14_400)));
        assert_eq!("3d".parse(), Ok(Duration(259_200)));
        assert_eq!("2w".parse(), Ok(Duration(1_209_600)));
        assert!("4".parse::<Duration>().is_err());
        assert!("h".parse::<Duration>().is_err());
        assert!("0h".parse::<Duration>().is_err());
        assert!("1y".parse::<Duration>().is_err());
    }

    #[test]
    fn says_durations_the_way_people_do() {
        let say = |s: &str| s.parse::<Duration>().unwrap().to_string();
        assert_eq!(say("1h"), "1 hour");
        assert_eq!(say("4h"), "4 hours");
        assert_eq!(say("1d"), "Tomorrow");
        assert_eq!(say("3d"), "3 days");
        assert_eq!(say("7d"), "1 week");
        assert_eq!(say("30m"), "30 minutes");
    }

    #[test]
    fn a_few_lines_override_only_what_they_name() {
        let (ui, error): (Ui, _) = parse(
            Path::new("ui.toml"),
            r##"
            [style]
            font = "Literata"
            radius = 8
            [style.dark]
            accent = "#ff8800"
            "##,
        );
        assert_eq!(error, None);
        assert_eq!(ui.style.font.as_deref(), Some("Literata"));
        assert_eq!(ui.style.font_size, None);
        assert!((ui.style.radius - 8.0).abs() < f32::EPSILON);
        assert_eq!(ui.style.dark.accent, Hex::rgba(0xff, 0x88, 0x00, 0xff));
        assert_eq!(ui.style.dark.background, Palette::DARK.background);
        assert_eq!(ui.style.light, Palette::LIGHT);
    }

    #[test]
    fn the_system_file_sets_reminders() {
        let (system, error): (System, _) = parse(
            Path::new("system.toml"),
            "snooze = [\"2h\", \"1d\"]\nreminder_interval = \"12h\"\n",
        );
        assert_eq!(error, None);
        assert_eq!(system.snooze, vec![Duration(7_200), Duration(86_400)]);
        assert_eq!(system.reminder_interval, Duration(43_200));
        assert_eq!(system.state_dir, PathBuf::from(DEFAULT_STATE_DIR));
    }

    #[test]
    fn each_file_keeps_to_its_own_settings() {
        let (_, error): (Ui, _) = parse(Path::new("ui.toml"), "snooze = [\"1h\"]");
        assert!(error.is_some());
        let (_, error): (System, _) = parse(Path::new("system.toml"), "[style]\nradius = 2");
        assert!(error.is_some());
    }

    #[test]
    fn a_typo_is_an_error_not_a_silent_default() {
        let (_, error): (Ui, _) = parse(Path::new("ui.toml"), "[style]\nforeground = \"#fff\"");
        assert!(error.is_some());
    }

    #[test]
    fn a_broken_file_falls_back_to_the_defaults() {
        let dir = std::env::temp_dir().join(format!("nu-config-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        std::fs::write(&path, "snooze = [").unwrap();
        let (system, error): (System, _) = load(&path);
        assert_eq!(system, System::default());
        assert!(error.is_some());
        let (ui, error): (Ui, _) = load(&dir.join("missing.toml"));
        assert_eq!(ui, Ui::default());
        assert!(error.is_none());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
