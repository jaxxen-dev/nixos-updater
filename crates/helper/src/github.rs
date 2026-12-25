/* SPDX-License-Identifier: MIT
 * Copyright (C) 2026 Jaxxen
 */

//! Asking GitHub whether a commit is still on the branch an input follows.

use std::path::Path;
use std::process::{Command, Stdio};

use nixos_updater_common::status::tail;

/// Whether `rev` is `head` or comes before it in `owner/repo`, so that the branch that now points
/// at `head` still has it. A commit that only a fork has, or that a force-push took away, isn't.
pub fn still_on_branch(
    curl: &Path,
    owner: &str,
    repo: &str,
    rev: &str,
    head: &str,
) -> Result<bool, String> {
    let name = |s: &str| {
        !s.is_empty()
            && s.len() <= 100
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
    };
    let commit = |s: &str| s.len() == 40 && s.bytes().all(|b| b.is_ascii_hexdigit());
    if !name(owner) || !name(repo) || !commit(rev) || !commit(head) {
        return Err(format!("can't ask GitHub about {owner}/{repo} at {rev}"));
    }
    let url =
        format!("https://api.github.com/repos/{owner}/{repo}/compare/{rev}...{head}?per_page=1");
    let output = Command::new(curl)
        .args([
            "--silent",
            "--show-error",
            "--proto",
            "=https",
            "--max-time",
            "60",
        ])
        .args(["--header", "Accept: application/vnd.github+json"])
        .args(["--header", "X-GitHub-Api-Version: 2022-11-28"])
        .args(["--write-out", "\n%{http_code}"])
        .arg(&url)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("could not run {}: {e}", curl.display()))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!("couldn't reach GitHub:\n{}", tail(&stderr, 5)));
    }
    let text = String::from_utf8_lossy(&output.stdout);
    let (body, code) = text.rsplit_once('\n').unwrap_or(("", &text));
    match code.trim() {
        "200" => {
            let answer: Option<serde_json::Value> = serde_json::from_str(body).ok();
            match answer.as_ref().and_then(|a| a.get("status")?.as_str()) {
                Some("ahead" | "identical") => Ok(true),
                Some("behind" | "diverged") => Ok(false),
                _ => Err(format!(
                    "GitHub's answer about {owner}/{repo} made no sense"
                )),
            }
        }
        "404" | "422" => Ok(false),
        other => Err(format!("GitHub answered {other} about {owner}/{repo}")),
    }
}
