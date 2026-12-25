/* SPDX-License-Identifier: MIT
 * Copyright (C) 2026 Jaxxen
 */

//! Which fonts the window uses: the configured ones, else the desktop's own, else fontconfig's.
//!
//! Fonts are found with fontconfig and loaded by file. fontconfig answering with its stock `DejaVu`
//! means nobody chose a font, so the bundled fallback wins over it. A bold file is used only when
//! it belongs to the same family: cosmic-text picks another family's bold over a variable font's.

use std::fmt;
use std::path::{Path, PathBuf};
use std::process::Command;

use iced::Font;
use iced::font::Weight;

const FC_MATCH: &str = match option_env!("NIXOS_UPDATER_FC_MATCH") {
    Some(path) => path,
    None => "fc-match",
};

const FALLBACK: Option<(&str, &str)> = match (
    option_env!("NIXOS_UPDATER_FALLBACK_FONT"),
    option_env!("NIXOS_UPDATER_FALLBACK_FAMILY"),
) {
    (Some(file), Some(family)) => Some((file, family)),
    _ => None,
};

const STOCK_SANS: &str = "DejaVu Sans";
const STOCK_MONOSPACE: &str = "DejaVu Sans Mono";
const DEFAULT_SIZE: f32 = 15.0;

/// A font a desktop names, with its size.
#[derive(Debug, Clone, PartialEq)]
pub struct Spec {
    pub family: String,
    pub points: Option<f32>,
    pub pixels: Option<f32>,
}

/// The fonts a desktop is set to.
#[derive(Debug, Clone, PartialEq)]
pub struct Desktop {
    pub name: &'static str,
    pub ui: Option<Spec>,
    pub mono: Option<Spec>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Face {
    pub family: String,
    pub file: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Origin {
    Config,
    Desktop(&'static str),
    Fontconfig,
    Fallback,
    Stock,
}

impl fmt::Display for Origin {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Config => f.write_str("configured"),
            Self::Desktop(name) => f.write_str(name),
            Self::Fontconfig => f.write_str("fontconfig"),
            Self::Fallback => f.write_str("fallback"),
            Self::Stock => f.write_str("fontconfig's default"),
        }
    }
}

/// What the window draws text with, and the font files to give iced.
#[derive(Debug, Clone)]
pub struct Fonts {
    pub regular: Font,
    pub bold: Font,
    pub mono: Font,
    pub size: f32,
    pub data: Vec<Vec<u8>>,
    pub summary: String,
}

/// Looking fonts up, so tests can stand in for fontconfig.
pub trait Lookup {
    fn find(&self, pattern: &str) -> Option<Face>;
}

pub struct Fontconfig;

impl Lookup for Fontconfig {
    fn find(&self, pattern: &str) -> Option<Face> {
        let output = Command::new(FC_MATCH)
            .args(["--format", "%{family[0]}\n%{file}", pattern])
            .output()
            .ok()
            .filter(|o| o.status.success())?;
        let text = String::from_utf8(output.stdout).ok()?;
        let (family, file) = text.split_once('\n')?;
        (!family.is_empty() && !file.is_empty()).then(|| Face {
            family: family.to_owned(),
            file: file.to_owned(),
        })
    }
}

/// `family`, if it's installed: fontconfig answers any name with its closest font.
fn installed(family: &str, lookup: &impl Lookup) -> Option<Face> {
    lookup
        .find(family)
        .filter(|face| face.family.eq_ignore_ascii_case(family.trim()))
}

fn fallback() -> Option<Face> {
    let (file, family) = FALLBACK?;
    Path::new(file).exists().then(|| Face {
        family: family.to_owned(),
        file: file.to_owned(),
    })
}

/// The first of: the configured family, the desktop's, fontconfig's unless it's the stock
/// default, the fallback, fontconfig's stock default.
pub fn pick(
    configured: Option<&str>,
    desktop: Option<(&Spec, &'static str)>,
    generic: &str,
    stock: &str,
    fallback: Option<&Face>,
    lookup: &impl Lookup,
) -> Option<(Face, Origin)> {
    if let Some(face) = configured.and_then(|f| installed(f, lookup)) {
        return Some((face, Origin::Config));
    }
    if let Some((spec, name)) = desktop
        && let Some(face) = installed(&spec.family, lookup)
    {
        return Some((face, Origin::Desktop(name)));
    }
    let generic = lookup.find(generic);
    match (generic, fallback) {
        (Some(face), _) if !face.family.eq_ignore_ascii_case(stock) => {
            Some((face, Origin::Fontconfig))
        }
        (_, Some(face)) => Some((face.clone(), Origin::Fallback)),
        (Some(face), None) => Some((face, Origin::Stock)),
        (None, None) => None,
    }
}

/// The text size: the configured one, else the desktop's (points are 4/3 of a logical pixel).
pub fn size(configured: Option<f32>, desktop: Option<&Spec>) -> f32 {
    configured
        .or_else(|| desktop.and_then(|s| s.pixels.or(s.points.map(|p| p * 4.0 / 3.0))))
        .filter(|s| s.is_finite() && *s > 0.0)
        .unwrap_or(DEFAULT_SIZE)
}

pub fn load(
    configured: Option<&str>,
    configured_mono: Option<&str>,
    configured_size: Option<f32>,
    desktop: Option<&Desktop>,
    lookup: &impl Lookup,
) -> Fonts {
    let fallback = fallback();
    let mut data = Vec::new();
    let mut register = |face: &Face| -> Option<Font> {
        let bytes = std::fs::read(&face.file).ok()?;
        data.push(bytes);
        Some(Font::with_name(leak(face.family.clone())))
    };
    let ui_spec = desktop.and_then(|d| d.ui.as_ref().map(|s| (s, d.name)));
    let mono_spec = desktop.and_then(|d| d.mono.as_ref().map(|s| (s, d.name)));

    let ui = pick(
        configured,
        ui_spec,
        "sans-serif",
        STOCK_SANS,
        fallback.as_ref(),
        lookup,
    );
    let regular = ui
        .as_ref()
        .and_then(|(face, _)| register(face))
        .unwrap_or(Font::DEFAULT);

    let bold_face = ui
        .as_ref()
        .and_then(|(face, _)| {
            lookup
                .find(&format!("{}:bold", face.family))
                .map(|b| (face, b))
        })
        .filter(|(face, bold)| bold.family == face.family && bold.file != face.file)
        .map(|(_, bold)| bold);
    let bold = match bold_face.as_ref().and_then(&mut register) {
        Some(font) => Font {
            weight: Weight::Bold,
            ..font
        },
        None => regular,
    };

    let mono_pick = pick(
        configured_mono,
        mono_spec,
        "monospace",
        STOCK_MONOSPACE,
        fallback.as_ref(),
        lookup,
    );
    let mono = mono_pick
        .as_ref()
        .and_then(|(face, _)| register(face))
        .unwrap_or(Font::MONOSPACE);

    let size = size(configured_size, ui_spec.map(|(s, _)| s));
    let describe = |p: &Option<(Face, Origin)>| {
        p.as_ref().map_or_else(
            || "iced's default".to_owned(),
            |(face, origin)| format!("{} ({origin})", face.family),
        )
    };
    let summary = format!(
        "{} at {size:.1}px{}, monospace {}",
        describe(&ui),
        if bold_face.is_some() {
            ", with bold"
        } else {
            ""
        },
        describe(&mono_pick),
    );
    Fonts {
        regular,
        bold,
        mono,
        size,
        data,
        summary,
    }
}

/// iced names fonts with `&'static str`; the app names a few, and again only if the desktop's
/// fonts change.
fn leak(name: String) -> &'static str {
    Box::leak(name.into_boxed_str())
}

/// Where a desktop keeps its settings, and how to ask the ones that only answer to a command.
pub struct Env {
    pub desktops: Vec<String>,
    pub config_home: PathBuf,
    pub config_dirs: Vec<PathBuf>,
    pub run: fn(&str, &[&str]) -> Option<String>,
}

impl Env {
    pub fn current() -> Self {
        let var = |name: &str| std::env::var(name).unwrap_or_default();
        let home = std::env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_default();
        let config_home = std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .unwrap_or_else(|| home.join(".config"));
        let dirs = var("XDG_CONFIG_DIRS");
        let config_dirs = if dirs.is_empty() {
            vec![PathBuf::from("/etc/xdg")]
        } else {
            dirs.split(':')
                .filter(|d| !d.is_empty())
                .map(PathBuf::from)
                .collect()
        };
        Self {
            desktops: var("XDG_CURRENT_DESKTOP")
                .split(':')
                .map(str::to_uppercase)
                .filter(|d| !d.is_empty())
                .collect(),
            config_home,
            config_dirs,
            run,
        }
    }

    fn on(&self, names: &[&str]) -> bool {
        self.desktops.iter().any(|d| names.contains(&d.as_str()))
    }
}

fn read(path: &Path) -> Option<String> {
    std::fs::read_to_string(path).ok()
}

fn run(program: &str, args: &[&str]) -> Option<String> {
    let output = Command::new(program).args(args).output().ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).trim().to_owned())
        .filter(|s| !s.is_empty())
}

/// The fonts the running desktop is set to, if it says.
pub fn desktop(env: &Env) -> Option<Desktop> {
    if env.on(&["KDE"]) {
        return Some(kde(env));
    }
    for (names, label, schema) in [
        (
            &["GNOME", "UNITY", "BUDGIE", "BUDGIE-DESKTOP", "PANTHEON"][..],
            "GNOME",
            "org.gnome.desktop.interface",
        ),
        (
            &["X-CINNAMON", "CINNAMON"][..],
            "Cinnamon",
            "org.cinnamon.desktop.interface",
        ),
        (&["MATE"][..], "MATE", "org.mate.interface"),
    ] {
        if env.on(names) {
            let get = |key: &str| {
                (env.run)("gsettings", &["get", schema, key])
                    .map(|s| s.trim_matches('\'').to_owned())
                    .and_then(|s| pango(&s))
            };
            return Some(Desktop {
                name: label,
                ui: get("font-name"),
                mono: get("monospace-font-name"),
            })
            .filter(|d| d.ui.is_some() || d.mono.is_some())
            .or_else(|| gtk(env));
        }
    }
    if env.on(&["XFCE"]) {
        let get = |property: &str| {
            (env.run)("xfconf-query", &["-c", "xsettings", "-p", property]).and_then(|s| pango(&s))
        };
        let xfce = Desktop {
            name: "XFCE",
            ui: get("/Gtk/FontName"),
            mono: get("/Gtk/MonospaceFontName"),
        };
        if xfce.ui.is_some() || xfce.mono.is_some() {
            return Some(xfce);
        }
    }
    if env.on(&["LXQT"])
        && let Some(text) = read(&env.config_home.join("lxqt/lxqt.conf"))
        && let Some(spec) = ini(&text, "Qt", "font").and_then(|v| qfont(&v))
    {
        return Some(Desktop {
            name: "LXQt",
            ui: Some(spec),
            mono: None,
        });
    }
    gtk(env)
}

/// Plasma's settings, through the files `KConfig` cascades: the user's, the global theme's
/// defaults, then the system's. Without any, Plasma uses Noto Sans and Hack at 10 points.
fn kde(env: &Env) -> Desktop {
    let mut files = vec![
        env.config_home.join("kdeglobals"),
        env.config_home.join("kdedefaults/kdeglobals"),
    ];
    files.extend(env.config_dirs.iter().map(|d| d.join("kdeglobals")));
    let texts: Vec<String> = files.iter().filter_map(|f| read(f)).collect();
    let find = |key: &str| {
        texts
            .iter()
            .find_map(|t| ini(t, "General", key))
            .and_then(|v| qfont(&v))
    };
    let default = |family: &str| Spec {
        family: family.to_owned(),
        points: Some(10.0),
        pixels: None,
    };
    Desktop {
        name: "KDE",
        ui: Some(find("font").unwrap_or_else(|| default("Noto Sans"))),
        mono: Some(find("fixed").unwrap_or_else(|| default("Hack"))),
    }
}

/// GTK's own settings, which several desktops and setups write.
fn gtk(env: &Env) -> Option<Desktop> {
    ["gtk-4.0/settings.ini", "gtk-3.0/settings.ini"]
        .iter()
        .filter_map(|f| read(&env.config_home.join(f)))
        .find_map(|t| ini(&t, "Settings", "gtk-font-name").and_then(|v| pango(&v)))
        .map(|spec| Desktop {
            name: "GTK",
            ui: Some(spec),
            mono: None,
        })
}

/// A key's value in an INI-style file. `KConfig`'s flags, like `font[$i]`, are ignored.
pub fn ini(text: &str, section: &str, key: &str) -> Option<String> {
    let mut current = "";
    for line in text.lines().map(str::trim) {
        if let Some(name) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            current = name;
            continue;
        }
        if current != section {
            continue;
        }
        let Some((k, v)) = line.split_once('=') else {
            continue;
        };
        let k = k.trim();
        let k = k.split_once("[$").map_or(k, |(name, _)| name).trim();
        if k == key {
            return Some(v.trim().trim_matches('"').to_owned());
        }
    }
    None
}

/// Qt's font string: `family,points,pixels,…`, with -1 for whichever size is unset.
pub fn qfont(value: &str) -> Option<Spec> {
    let mut fields = value.split(',').map(str::trim);
    let family = fields.next().filter(|f| !f.is_empty())?.to_owned();
    let positive = |s: Option<&str>| s.and_then(|v| v.parse::<f32>().ok()).filter(|v| *v > 0.0);
    let points = positive(fields.next());
    let pixels = positive(fields.next());
    Some(Spec {
        family,
        points,
        pixels,
    })
}

/// Pango's font description, which GTK and GNOME use: `Family [Style…] [Size]`.
pub fn pango(value: &str) -> Option<Spec> {
    const STYLES: [&str; 28] = [
        "regular",
        "normal",
        "roman",
        "bold",
        "italic",
        "oblique",
        "thin",
        "hairline",
        "light",
        "medium",
        "book",
        "heavy",
        "black",
        "semi-bold",
        "semibold",
        "demi-bold",
        "demibold",
        "extra-bold",
        "extrabold",
        "ultra-bold",
        "ultrabold",
        "extra-light",
        "extralight",
        "ultra-light",
        "ultralight",
        "condensed",
        "semi-condensed",
        "expanded",
    ];
    let mut words: Vec<&str> = value
        .split(|c: char| c.is_whitespace() || c == ',')
        .filter(|w| !w.is_empty())
        .collect();
    let points = words.last().and_then(|w| {
        w.strip_suffix("px")
            .map_or_else(|| w.parse::<f32>().ok(), |_| None)
    });
    let pixels = words
        .last()
        .and_then(|w| w.strip_suffix("px"))
        .and_then(|w| w.parse::<f32>().ok());
    if points.is_some() || pixels.is_some() {
        words.pop();
    }
    while words
        .last()
        .is_some_and(|w| STYLES.contains(&w.to_lowercase().as_str()))
        && words.len() > 1
    {
        words.pop();
    }
    let family = words.join(" ");
    (!family.is_empty()).then_some(Spec {
        family,
        points,
        pixels,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    struct Fake(HashMap<&'static str, (&'static str, &'static str)>);

    impl Lookup for Fake {
        fn find(&self, pattern: &str) -> Option<Face> {
            self.0.get(pattern).map(|(family, file)| Face {
                family: (*family).to_owned(),
                file: (*file).to_owned(),
            })
        }
    }

    fn stock_only() -> Fake {
        Fake(HashMap::from([
            ("sans-serif", ("DejaVu Sans", "/f/DejaVuSans.ttf")),
            ("monospace", ("DejaVu Sans Mono", "/f/DejaVuSansMono.ttf")),
            ("Literata", ("DejaVu Sans", "/f/DejaVuSans.ttf")),
        ]))
    }

    fn spec(family: &str) -> Spec {
        Spec {
            family: family.to_owned(),
            points: Some(10.0),
            pixels: None,
        }
    }

    fn maple() -> Face {
        Face {
            family: "Maple Mono NL".into(),
            file: "/f/MapleMonoNL.ttf".into(),
        }
    }

    #[test]
    fn the_configured_family_wins_when_installed() {
        let lookup = Fake(HashMap::from([
            ("Inter", ("Inter", "/f/Inter.ttf")),
            ("sans-serif", ("Noto Sans", "/f/Noto.ttf")),
        ]));
        let noto = spec("Noto Sans");
        let (face, origin) = pick(
            Some("Inter"),
            Some((&noto, "KDE")),
            "sans-serif",
            STOCK_SANS,
            None,
            &lookup,
        )
        .unwrap();
        assert_eq!((face.family.as_str(), origin), ("Inter", Origin::Config));
    }

    #[test]
    fn a_family_that_isnt_installed_is_passed_over() {
        let lookup = Fake(HashMap::from([
            ("Inter", ("DejaVu Sans", "/f/DejaVuSans.ttf")),
            ("Noto Sans", ("Noto Sans", "/f/Noto.ttf")),
        ]));
        let noto = spec("Noto Sans");
        let (face, origin) = pick(
            Some("Inter"),
            Some((&noto, "KDE")),
            "sans-serif",
            STOCK_SANS,
            None,
            &lookup,
        )
        .unwrap();
        assert_eq!(
            (face.family.as_str(), origin),
            ("Noto Sans", Origin::Desktop("KDE"))
        );
    }

    #[test]
    fn fontconfig_comes_after_the_desktop() {
        let lookup = Fake(HashMap::from([(
            "sans-serif",
            ("Cantarell", "/f/Cantarell.ttf"),
        )]));
        let (face, origin) = pick(
            None,
            None,
            "sans-serif",
            STOCK_SANS,
            Some(&maple()),
            &lookup,
        )
        .unwrap();
        assert_eq!(
            (face.family.as_str(), origin),
            ("Cantarell", Origin::Fontconfig)
        );
    }

    #[test]
    fn stock_dejavu_loses_to_the_fallback() {
        let (face, origin) = pick(
            None,
            None,
            "monospace",
            STOCK_MONOSPACE,
            Some(&maple()),
            &stock_only(),
        )
        .unwrap();
        assert_eq!(
            (face.family.as_str(), origin),
            ("Maple Mono NL", Origin::Fallback)
        );
        let (face, origin) = pick(
            None,
            None,
            "sans-serif",
            STOCK_SANS,
            Some(&maple()),
            &stock_only(),
        )
        .unwrap();
        assert_eq!(
            (face.family.as_str(), origin),
            ("Maple Mono NL", Origin::Fallback)
        );
    }

    #[test]
    fn dejavu_chosen_on_purpose_is_kept() {
        let lookup = Fake(HashMap::from([(
            "DejaVu Sans",
            ("DejaVu Sans", "/f/DejaVuSans.ttf"),
        )]));
        let dejavu = spec("DejaVu Sans");
        let (face, origin) = pick(
            None,
            Some((&dejavu, "KDE")),
            "sans-serif",
            STOCK_SANS,
            Some(&maple()),
            &lookup,
        )
        .unwrap();
        assert_eq!(
            (face.family.as_str(), origin),
            ("DejaVu Sans", Origin::Desktop("KDE"))
        );
    }

    #[test]
    fn without_a_fallback_stock_dejavu_is_still_better_than_nothing() {
        let (face, origin) =
            pick(None, None, "sans-serif", STOCK_SANS, None, &stock_only()).unwrap();
        assert_eq!(
            (face.family.as_str(), origin),
            ("DejaVu Sans", Origin::Stock)
        );
    }

    #[test]
    fn sizes_follow_the_configuration_then_the_desktop() {
        assert!((size(Some(17.0), Some(&spec("x"))) - 17.0).abs() < 0.01);
        assert!((size(None, Some(&spec("x"))) - 13.333).abs() < 0.01);
        let pixels = Spec {
            family: "x".into(),
            points: None,
            pixels: Some(14.0),
        };
        assert!((size(None, Some(&pixels)) - 14.0).abs() < 0.01);
        assert!((size(None, None) - DEFAULT_SIZE).abs() < 0.01);
    }

    #[test]
    fn reads_qt_font_strings() {
        assert_eq!(
            qfont("Noto Sans,10,-1,5,400,0,0,0,0,0,0,0,0,0,0,1"),
            Some(Spec {
                family: "Noto Sans".into(),
                points: Some(10.0),
                pixels: None
            })
        );
        assert_eq!(
            qfont("Hack,-1,14,5,50,0,0,0,0,0").unwrap().pixels,
            Some(14.0)
        );
        assert_eq!(qfont(""), None);
    }

    #[test]
    fn reads_pango_descriptions() {
        let check = |text: &str, family: &str, points: Option<f32>| {
            let spec = pango(text).unwrap();
            assert_eq!(spec.family, family, "{text}");
            assert_eq!(spec.points, points, "{text}");
        };
        check("Cantarell 11", "Cantarell", Some(11.0));
        check("Noto Sans,  10", "Noto Sans", Some(10.0));
        check(
            "Source Code Pro Semi-Bold 10",
            "Source Code Pro",
            Some(10.0),
        );
        check("Inter Bold Italic", "Inter", None);
        check("Bold", "Bold", None);
        assert_eq!(pango("Ubuntu 12px").unwrap().pixels, Some(12.0));
    }

    #[test]
    fn reads_kconfig_style_ini() {
        let text = "[General]\nfont[$i]=Inter,11,-1,5,400,0,0,0,0,0\nfixed=\"Hack,10\"\n[KDE]\nfont=wrong\n";
        assert_eq!(
            ini(text, "General", "font").as_deref(),
            Some("Inter,11,-1,5,400,0,0,0,0,0")
        );
        assert_eq!(ini(text, "General", "fixed").as_deref(), Some("Hack,10"));
        assert_eq!(ini(text, "General", "missing"), None);
    }

    fn env_with(
        desktops: &[&str],
        files: &[(&str, &str)],
        run: fn(&str, &[&str]) -> Option<String>,
    ) -> (Env, PathBuf) {
        let dir = std::env::temp_dir().join(format!(
            "nu-fonts-{}-{}",
            std::process::id(),
            desktops.join("-")
        ));
        let _ = std::fs::remove_dir_all(&dir);
        for (path, text) in files {
            let path = dir.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        (
            Env {
                desktops: desktops.iter().map(|d| (*d).to_owned()).collect(),
                config_home: dir.join("home"),
                config_dirs: vec![dir.join("etc")],
                run,
            },
            dir,
        )
    }

    fn nothing(_: &str, _: &[&str]) -> Option<String> {
        None
    }

    #[test]
    fn kde_cascades_and_falls_back_to_plasmas_defaults() {
        let (env, dir) = env_with(
            &["KDE"],
            &[(
                "etc/kdeglobals",
                "[General]\nfont=Inter,11,-1,5,400,0,0,0,0,0\n",
            )],
            nothing,
        );
        let found = desktop(&env).unwrap();
        assert_eq!(found.name, "KDE");
        assert_eq!(found.ui.unwrap().family, "Inter");
        assert_eq!(found.mono.unwrap().family, "Hack");
        std::fs::create_dir_all(dir.join("home")).unwrap();
        std::fs::write(
            dir.join("home/kdeglobals"),
            "[General]\nfont=Literata,12,-1,5,400\n",
        )
        .unwrap();
        let ui = desktop(&env).unwrap().ui.unwrap();
        assert_eq!(ui.family, "Literata");
        assert_eq!(ui.points, Some(12.0));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    fn gsettings(program: &str, args: &[&str]) -> Option<String> {
        match (program, args) {
            ("gsettings", [_, "org.gnome.desktop.interface", "font-name"]) => {
                Some("'Cantarell 11'".into())
            }
            ("gsettings", [_, "org.gnome.desktop.interface", "monospace-font-name"]) => {
                Some("'Source Code Pro 10'".into())
            }
            _ => None,
        }
    }

    #[test]
    fn gnome_answers_through_gsettings() {
        let (env, dir) = env_with(&["GNOME"], &[], gsettings);
        let found = desktop(&env).unwrap();
        assert_eq!(found.name, "GNOME");
        assert_eq!(
            found.ui.unwrap(),
            Spec {
                family: "Cantarell".into(),
                points: Some(11.0),
                pixels: None
            }
        );
        assert_eq!(found.mono.unwrap().family, "Source Code Pro");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn other_desktops_fall_back_to_gtks_settings() {
        let (env, dir) = env_with(
            &["Hyprland"],
            &[(
                "home/gtk-3.0/settings.ini",
                "[Settings]\ngtk-font-name=Inter 10\n",
            )],
            nothing,
        );
        let found = desktop(&env).unwrap();
        assert_eq!(
            (found.name, found.ui.unwrap().family.as_str()),
            ("GTK", "Inter")
        );
        std::fs::remove_dir_all(&dir).unwrap();
        let (env, dir) = env_with(&["Hyprland"], &[], nothing);
        assert_eq!(desktop(&env), None);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
