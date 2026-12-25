#!/usr/bin/env bash
# SPDX-License-Identifier: MIT
# Copyright (C) 2026 Jaxxen

set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")"

ref=origin/main
workflow=.github/workflows/check.yml
decides=(.github flake.lock update.sh tests)

if git rev-parse --verify --quiet "$ref" >/dev/null \
   && ! git diff --quiet "$ref" -- "${decides[@]}"; then
  user=$(whoami)
  echo "⚠  These changed since $ref, and they decide what this script runs as $user:"
  echo "----------------------------------------"
  git --no-pager diff "$ref" -- "${decides[@]}"
  echo "----------------------------------------"
  [ -t 0 ] || { echo "refusing to run changed checks non-interactively."; exit 1; }
  read -rp "Proceed? [y/N] " reply
  [ "$reply" = y ] || [ "$reply" = Y ] || { echo "aborted."; exit 1; }
fi

names=()
runs=()
steps=$(nix run --inputs-from . nixpkgs#yq -- -r \
  '.jobs[].steps[] | select(.run) | "names+=(\(.name | @sh)); runs+=(\(.run | @sh))"' \
  "$workflow")
eval "$steps"
[ "${#runs[@]}" -gt 0 ] || { echo "found no steps to run in $workflow." >&2; exit 1; }

duration() {
  if [ "$1" -ge 60 ]; then
    printf '%dm %02ds' $(($1 / 60)) $(($1 % 60))
  else
    printf '%ds' "$1"
  fi
}

results=()
width=0
for name in "${names[@]}"; do
  [ "${#name}" -gt "$width" ] && width=${#name}
done
failed=0
for i in "${!runs[@]}"; do
  echo
  echo "» ${names[i]}"
  start=$SECONDS
  if bash -euo pipefail -c "${runs[i]}"; then
    mark=✓
  else
    mark=✗
    failed=$((failed + 1))
  fi
  took=$(duration $((SECONDS - start)))
  result=$(printf '%s %-*s  %s' "$mark" "$width" "${names[i]}" "$took")
  results+=("$result")
done

commit=$(git rev-parse --short HEAD 2>/dev/null || echo none)
changes=$(git status --porcelain --untracked-files=no)
if [ -n "$changes" ]; then
  commit+=" (with uncommitted changes)"
fi

echo
echo '```txt'
echo "nixos-updater ci.sh"
echo "commit  $commit"
nix=$(nix --version 2>/dev/null) || nix=unknown
kernel=$(uname -r)
echo "nix     ${nix#nix (Nix) }"
echo "kernel  $kernel"
echo
printf '%s\n' "${results[@]}"
echo
if [ "$failed" -eq 0 ]; then
  echo "passed"
else
  echo "failed: $failed of ${#runs[@]} steps"
fi
echo '```'

[ "$failed" -eq 0 ]
