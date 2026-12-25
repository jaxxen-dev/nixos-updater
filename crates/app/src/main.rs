/* SPDX-License-Identifier: MIT
 * Copyright (C) 2026 Jaxxen
 */

mod bus;
mod config;
mod fonts;
mod model;
mod reminders;
mod text;
mod ui;

use std::path::Path;

use config::Config;

const USAGE: &str = "usage: nixos-updater [--show]

Keeps a tray icon that offers system updates when there are some.
  --show     open the window, also in an instance that is already running
  --version  print the version";

fn main() -> iced::Result {
    let mut show = false;
    for arg in std::env::args().skip(1) {
        match arg.as_str() {
            "--show" => show = true,
            "--version" => {
                println!("nixos-updater {}", env!("CARGO_PKG_VERSION"));
                return Ok(());
            }
            _ => {
                eprintln!("{USAGE}");
                std::process::exit(if arg == "--help" { 0 } else { 2 });
            }
        }
    }

    let (system, system_warning) = config::load::<config::System>(Path::new(config::SYSTEM_PATH));
    let ui_path = config::ui_path();
    let (ui, ui_warning) = config::load::<config::Ui>(&ui_path);
    let warning = system_warning.or(ui_warning);
    if let Some(warning) = &warning {
        eprintln!("nixos-updater: using the defaults: {warning}");
    }
    let config = Config { system, ui };

    let bus = match bus::start(config.system.snooze.clone(), show) {
        bus::Start::Running(handle) => Some(handle),
        bus::Start::AlreadyRunning => return Ok(()),
        bus::Start::Offline(reason) => {
            eprintln!("nixos-updater: no tray icon or notifications: {reason}");
            None
        }
    };

    let desktop = fonts::desktop(&fonts::Env::current());
    let style = &config.ui.style;
    let found = fonts::load(
        style.font.as_deref(),
        style.monospace_font.as_deref(),
        style.font_size,
        desktop.as_ref(),
        &fonts::Fontconfig,
    );
    eprintln!("nixos-updater: fonts: {}", found.summary);
    let loaded = ui::Fonts {
        regular: found.regular,
        bold: found.bold,
        mono: found.mono,
        size: found.size,
    };
    let default_font = loaded.regular;
    let text_size = loaded.size;
    let data = found.data;

    let boot = move || {
        ui::App::new(
            config.clone(),
            ui_path.clone(),
            desktop.clone(),
            loaded,
            bus.clone(),
            show,
            warning.clone(),
        )
    };
    let mut daemon = iced::daemon(boot, ui::App::update, ui::App::view)
        .title(ui::title)
        .theme(ui::App::theme)
        .style(ui::App::style)
        .subscription(ui::App::subscription)
        .settings(iced::Settings {
            id: Some("nixos-updater".into()),
            default_font,
            default_text_size: text_size.into(),
            antialiasing: true,
            ..iced::Settings::default()
        });
    for font in data {
        daemon = daemon.font(font);
    }
    daemon.run()
}
