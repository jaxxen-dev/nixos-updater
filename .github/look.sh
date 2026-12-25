#!/usr/bin/env bash
# SPDX-License-Identifier: MIT
# Copyright (C) 2026 Jaxxen

# Finds something to update, for the jobs after it. It doesn't need Nix, so it can run often

set -euo pipefail

retry() {
  local pause
  for pause in 10 30 60; do
    if "$@"; then
      return
    fi
    sleep "$pause"
  done
  "$@"
}

main=$(retry gh api "repos/$REPO/git/ref/heads/main" --jq .object.sha)
if [ "$main" != "$BASE" ]; then
  echo "main moved after this run was started. The next one looks for updates."
  exit 0
fi

since=$(date -u -d '1 day ago' +%FT%TZ)
runs=$(retry gh api "repos/$REPO/actions/workflows/update.yml/runs?per_page=100&created=%3E%3D$since")
if jq -e "any(.workflow_runs[]; .status != \"completed\" and .id < $GITHUB_RUN_ID)" <<<"$runs" >/dev/null; then
  echo "An earlier run is still working on an update."
  exit 0
fi

# The update jobs of the runs that failed on this commit, whose names say what they tried
failed=$(jq -r --arg main "$main" '
  .workflow_runs[] | select(.status == "completed" and .conclusion != "success" and .head_sha == $main) | .id
' <<<"$runs")
tried=
for run in $failed; do
  jobs=$(retry gh api "repos/$REPO/actions/runs/$run/jobs" --jq '.jobs[].name')
  tried+=$jobs$'\n'
done

# Whether latest lacks something that main has, besides its Cargo.lock
behind() {
  local ours theirs
  ours=$(./.github/tree.sh latest Cargo.lock 2>/dev/null) || return 0
  theirs=$(./.github/tree.sh "$main" Cargo.lock) || return 0
  [ "$ours" != "$theirs" ]
}

# Whether a pull request for target $1 may still be open, which the next job finds out
leftover() {
  gh api --silent "repos/$REPO/git/ref/heads/$1-update/auto" 2>/dev/null
}

due=$(retry ./update.sh due)
nixpkgs=$(awk '$1 == "nixpkgs" { print $2 }' <<<"$due")
# Crates come out all the time, and only cargo can tell which ones apply, so the hours take turns
hour=$(date -u +%-H)
turn=latest
if [ $((hour % 2)) -eq 1 ]; then
  turn=cargo
fi

candidates=()
if behind; then
  candidates+=("latest newest")
fi
if [ -n "$nixpkgs" ]; then
  candidates+=("nixpkgs $nixpkgs")
fi
for target in latest cargo nixpkgs; do
  if leftover "$target"; then
    candidates+=("$target newest")
  fi
done
candidates+=("$turn newest")
if [ -n "$WANTED" ]; then
  candidates=("$WANTED ${nixpkgs:-newest}")
  if [ "$WANTED" != nixpkgs ]; then
    candidates=("$WANTED newest")
  fi
fi

for candidate in "${candidates[@]}"; do
  read -r target version <<<"$candidate"
  times=$(grep -cFx "update $target to $version" <<<"$tried" || true)
  if [ -z "$WANTED" ] && [ "$times" -ge 2 ]; then
    echo "::notice::Updating $target to $version failed twice in the last day."
    continue
  fi
  echo "Updating $target to $version."
  printf 'target=%s\nversion=%s\n' "$target" "$version" >>"$GITHUB_OUTPUT"
  exit 0
done
echo "Nothing to update."
