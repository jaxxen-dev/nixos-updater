#!/usr/bin/env bash
# SPDX-License-Identifier: MIT
# Copyright (C) 2026 Jaxxen

set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.."

tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
tmp=$(cd "$tmp" && pwd -P)

cp -R .github Cargo.toml Cargo.lock crates flake.nix flake.lock nix tests update.sh "$tmp/"
expected=$PWD
cd "$tmp"
export GITHUB_OUTPUT=$tmp/output CARGO_HOME=$tmp/cargo
mkdir before

echo "» looking for updates"
sed -E 's/("lastModified": )[0-9]+/\10/; s/("rev": ")[0-9a-f]+/\10/' "$expected/flake.lock" >flake.lock
./update.sh due | tee due
grep -Ex 'nixpkgs [0-9a-f]{12}' due
now=$(date +%s)
sed -E "s/(\"lastModified\": )[0-9]+/\1$now/" "$expected/flake.lock" >flake.lock
nothing=$(./update.sh due)
[ -z "$nothing" ]
cp "$expected/flake.lock" .

echo "» main's crates, from an older serde_json"
nix shell --inputs-from . nixpkgs#cargo -c cargo update -q -p serde_json --precise 1.0.100
cp Cargo.lock before/Cargo.lock
./update.sh cargo >report
grep -E '^- serde_json: v1\.0\.100 → v1\.[0-9]+\.[0-9]+$' report
grep -Fx 'title=cargo: update dependencies' output
sed -n 's/^files=//p' output | jq -er '.["Cargo.lock"]' | base64 -d | gzip -dc | cmp - Cargo.lock
./.github/guard.sh cargo before .
nix shell --inputs-from . nixpkgs#cargo -c cargo metadata -q --locked --format-version 1 >/dev/null

echo "» stopping when cargo ignores the wait"
mkdir fake
cat >fake/cargo <<'EOF'
#!/bin/sh
echo 'warning: unused config key `registry.global-min-publish-age` in `--config cli option`' >&2
EOF
chmod +x fake/cargo
if NIXOS_UPDATER_UPDATE_SHELL=1 PATH="$tmp/fake:$PATH" ./update.sh cargo 2>ignored; then
  exit 1
fi
grep -F "cargo didn't apply the wait" ignored

echo "» refusing a checksum that crates.io doesn't have"
sed -E '0,/^checksum = /s/^checksum = "[0-9a-f]+"/checksum = "'"$(printf 'f%.0s' {1..64})"'"/' Cargo.lock >forged.lock
if ./update.sh verify latest before/Cargo.lock forged.lock 2>refused; then
  exit 1
fi
grep -F "doesn't have the checksum crates.io has" refused

echo "» latest's crates"
cp Cargo.lock before/Cargo.lock
rm output
./update.sh latest >report
if ! grep -F 'Cargo.lock is up to date.' report; then
  grep -Fx 'title=cargo: update dependencies' output
  ./.github/guard.sh latest before .
fi

echo "» updating nixpkgs from an old revision"
cp "$expected/Cargo.lock" .
old=github:nixos/nixpkgs/0e38b80e89954d74990f056730ca713b6d95cdd6
nix flake lock "path:$tmp" --override-input nixpkgs "$old"
nix flake lock "path:$tmp/tests" --override-input nixpkgs "$old"
mkdir -p before/tests
cp flake.lock before/flake.lock
cp tests/flake.lock before/tests/flake.lock
rm -f output
./update.sh nixpkgs | grep -F 'from 0e38b80e8995 to '
./.github/guard.sh nixpkgs before .
grep -Fx 'title=flake, tests: update nixpkgs' output
for file in flake.lock tests/flake.lock; do
  sed -n 's/^files=//p' output | jq -er --arg file "$file" '.[$file]' | base64 -d | gzip -dc | cmp - "$file"
done
nix flake metadata "path:$tmp" --no-update-lock-file >/dev/null
nix flake metadata "path:$tmp/tests" --no-update-lock-file >/dev/null
