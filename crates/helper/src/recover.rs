/* SPDX-License-Identifier: MIT
 * Copyright (C) 2026 Jaxxen
 */

use std::fs;
use std::io;
use std::path::Path;

use nixos_updater_common::paths::StateDir;
use nixos_updater_common::status::{self, ApplyState, ApplyStatus, now};

/// An update still marked running when nothing runs it was cut off: by a shutdown, or by its
/// service being stopped. The lock it installed goes back, so the next check offers it again.
pub fn run(state: &StateDir, flake: &Path) -> Result<(), String> {
    let busy = super::busy(state).map_err(|e| format!("{}: {e}", state.busy().display()))?;
    busy.lock()
        .map_err(|e| format!("{}: {e}", state.busy().display()))?;

    let path = state.apply_status();
    let mut apply: ApplyStatus = status::read(&path).unwrap_or_default();
    if apply.state != ApplyState::Running {
        return Ok(());
    }

    match fs::read(state.previous_lock()) {
        Ok(previous) => {
            status::write_file(&super::lock_path(flake), &previous)
                .map_err(|e| format!("could not put flake.lock back: {e}"))?;
            println!("put the previous flake.lock back");
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(format!("{}: {e}", state.previous_lock().display())),
    }

    apply.state = ApplyState::Failed;
    apply.finished_at = Some(now());
    apply.error = Some("The update was interrupted before it finished.".into());
    status::write(&path, &apply).map_err(|e| format!("{}: {e}", path.display()))?;
    println!("marked the interrupted update as failed");
    Ok(())
}
