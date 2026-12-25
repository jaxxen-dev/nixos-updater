/* SPDX-License-Identifier: MIT
 * Copyright (C) 2026 Jaxxen
 */

mod apply;
mod check;
mod github;
mod recover;

use std::fs::File;
use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Parser, Subcommand};
use nixos_updater_common::paths::{DEFAULT_STATE_DIR, StateDir};

/// The system side of nixos-updater, run by its systemd services.
#[derive(Parser)]
#[command(version)]
struct Cli {
    /// The state directory the desktop app reads.
    #[arg(long, default_value = DEFAULT_STATE_DIR, global = true)]
    state: PathBuf,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Lock newer inputs into a candidate lock file, without touching the flake.
    Check {
        /// The directory of the system flake.
        #[arg(long)]
        flake: PathBuf,
        #[arg(long, default_value = "nix")]
        nix: PathBuf,
        /// The curl that asks GitHub whether a revision is still on its branch.
        #[arg(long, default_value = "curl")]
        curl: PathBuf,
        /// How long newer inputs wait after the check first sees them, like `3d`, or `0`.
        #[arg(long, default_value = "0", value_parser = duration)]
        cooldown: i64,
    },
    /// Install the candidate lock file and switch to the system it builds.
    Apply {
        #[arg(long)]
        flake: PathBuf,
        /// The `nixosConfigurations` attribute to build.
        #[arg(long)]
        hostname: String,
        #[arg(long, default_value = "nh")]
        nh: PathBuf,
    },
    /// Undo an update that was cut off before it finished.
    Recover {
        #[arg(long)]
        flake: PathBuf,
    },
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let state = StateDir::new(cli.state);
    let result = match cli.command {
        Command::Check {
            flake,
            nix,
            curl,
            cooldown,
        } => check::run(
            &state,
            &check::Options {
                flake: &flake,
                nix: &nix,
                curl: &curl,
                cooldown,
            },
        ),
        Command::Apply {
            flake,
            hostname,
            nh,
        } => apply::run(&state, &flake, &hostname, &nh),
        Command::Recover { flake } => recover::run(&state, &flake),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("nixos-updater-helper: {e}");
            ExitCode::FAILURE
        }
    }
}

/// Seconds, from `0` or a number followed by `s`, `m`, `h`, `d` or `w`.
fn duration(text: &str) -> Result<i64, String> {
    if text == "0" {
        return Ok(0);
    }
    let (number, unit) = text.split_at(text.len().saturating_sub(1));
    let scale = match unit {
        "s" => 1,
        "m" => 60,
        "h" => 3600,
        "d" => 86_400,
        "w" => 604_800,
        _ => 0,
    };
    number
        .parse::<i64>()
        .ok()
        .filter(|n| *n > 0 && scale > 0)
        .and_then(|n| n.checked_mul(scale))
        .ok_or_else(|| format!("not a duration like 3d: {text}"))
}

/// The lock both services take, so that a check never runs during an update.
fn busy(state: &StateDir) -> std::io::Result<File> {
    File::open(state.busy())
}

fn lock_path(flake: &std::path::Path) -> PathBuf {
    flake.join("flake.lock")
}

fn flake_ref(flake: &std::path::Path) -> String {
    format!("path:{}", flake.display())
}

#[cfg(test)]
mod tests {
    use super::duration;

    #[test]
    fn reads_durations() {
        assert_eq!(duration("0"), Ok(0));
        assert_eq!(duration("90s"), Ok(90));
        assert_eq!(duration("3d"), Ok(259_200));
        assert_eq!(duration("1w"), Ok(604_800));
        for bad in [
            "",
            "d",
            "3",
            "-1d",
            "0d",
            "3y",
            "1.5h",
            "99999999999999999w",
        ] {
            assert!(duration(bad).is_err(), "{bad}");
        }
    }
}
