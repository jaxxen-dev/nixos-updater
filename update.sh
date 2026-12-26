#!/usr/bin/env bash
# SPDX-License-Identifier: MIT
# Copyright (C) 2026 Jaxxen

set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")"

hours=$((60 * 60))
# How long a crate release waits for main, where others may find what the checks miss
wait=$((72 * hours))
registry='registry+https://github.com/rust-lang/crates.io-index'

tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT

# Every package from crates.io in the Cargo.lock on stdin, as "name version checksum"
packages() {
  awk -v registry="\"$registry\"" '
    function flush() {
      if (source == registry) print name, version, checksum
      name = version = source = checksum = ""
    }
    /^\[\[package\]\]$/ { flush() }
    /^name = "/ { name = substr($3, 2, length($3) - 2) }
    /^version = "/ { version = substr($3, 2, length($3) - 2) }
    /^source = "/ { source = $3 }
    /^checksum = "/ { checksum = substr($3, 2, length($3) - 2) }
    END { flush() }
  '
}

# What crates.io's index says about every version of crate $1, one JSON object a line
index_of() {
  local name=${1,,} path
  case ${#name} in
    1) path=1/$name ;;
    2) path=2/$name ;;
    3) path=3/${name:0:1}/$name ;;
    *) path=${name:0:2}/${name:2:2}/$name ;;
  esac
  if [ ! -f "$tmp/$name" ]; then
    curl -sSfL --proto =https --retry 3 "https://index.crates.io/$path" >"$tmp/$name"
  fi
  cat "$tmp/$name"
}

# When crates.io published version $2 of crate $1, or nothing if it doesn't have it
published() {
  local entry
  entry=$(index_of "$1" | jq -c --arg version "$2" 'select(.vers == $version)')
  [ -n "$entry" ] || return 0
  jq -r '.pubtime // empty' <<<"$entry"
}

# Every crate whose version went down within a semver-compatible range, as "name old new"
downgrades() {
  local before after pairs name old new newest
  before=$(packages <"$1")
  after=$(packages <"$2")
  pairs=$(awk '
    function range(v, p) {
      split(v, p, /[.+-]/)
      if (p[1] > 0) return p[1]
      if (p[2] > 0) return "0." p[2]
      return "0.0." p[3]
    }
    NR == FNR { old[$1 " " range($2)] = $2; next }
    { key = $1 " " range($2); if (key in old && old[key] != $2) print $1, old[key], $2 }
  ' <(echo "$before") <(echo "$after"))
  while read -r name old new; do
    [ -n "$name" ] || continue
    newest=$(printf '%s\n' "$old" "$new" | sort -V | tail -n 1)
    if [ "$newest" = "$old" ]; then
      echo "$name $old $new"
    fi
  done <<<"$pairs"
}

# Whether crates.io vouches for every package that updated Cargo.lock $3 adds to Cargo.lock $2:
# it has the version, with that checksum, and hasn't yanked it. For main ($1 = cargo), each also has
# to have waited, and only a version that hasn't can go back to an older one.
verify() {
  local target=$1 current=$2 updated=$3 before after added now name version checksum entry
  local fields cksum yanked pubtime at old new lowered
  before=$(packages <"$current" | sort)
  after=$(packages <"$updated" | sort)
  added=$(comm -13 <(echo "$before") <(echo "$after"))
  now=$(date +%s)
  while read -r name version checksum; do
    [ -n "$name" ] || continue
    entry=$(index_of "$name" | jq -c --arg version "$version" 'select(.vers == $version)')
    if [ -z "$entry" ]; then
      echo "crates.io has no $name $version" >&2
      return 1
    fi
    fields=$(jq -r '[.cksum, .yanked, .pubtime // "none"] | @tsv' <<<"$entry")
    read -r cksum yanked pubtime <<<"$fields"
    if [ "$cksum" != "$checksum" ]; then
      echo "$name $version doesn't have the checksum crates.io has" >&2
      return 1
    fi
    if [ "$yanked" != false ]; then
      echo "crates.io yanked $name $version" >&2
      return 1
    fi
    if [ "$target" = cargo ]; then
      at=$(date -d "$pubtime" +%s 2>/dev/null) || at=$now
      if [ "$at" -gt $((now - wait)) ]; then
        echo "$name $version came out less than 72 hours ago" >&2
        return 1
      fi
    fi
  done <<<"$added"
  lowered=$(downgrades "$current" "$updated")
  while read -r name old new; do
    [ -n "$name" ] || continue
    if [ "$target" = cargo ]; then
      pubtime=$(published "$name" "$old")
      at=$(date -d "$pubtime" +%s 2>/dev/null) || at=0
      if [ "$at" -gt $((now - wait)) ]; then
        continue
      fi
    fi
    echo "$name goes back from $old to $new" >&2
    return 1
  done <<<"$lowered"
}

case ${1:-} in
  due)
    locked=$(jq -r .nodes.nixpkgs.locked.rev flake.lock)
    locked_at=$(jq .nodes.nixpkgs.locked.lastModified flake.lock)
    now=$(date +%s)
    if [ "$locked_at" -lt $((now - 7 * 24 * hours)) ]; then
      rev=$(git ls-remote https://github.com/nixos/nixpkgs refs/heads/nixos-unstable | cut -f1)
      if [ "$rev" != "$locked" ]; then
        echo "nixpkgs ${rev:0:12}"
      fi
    fi
    exit 0
    ;;
  verify)
    verify "$2" "$3" "$4"
    exit
    ;;
  latest | cargo | nixpkgs) ;;
  *)
    echo "usage: ./update.sh [latest | cargo | nixpkgs | due | verify <latest | cargo> <current> <updated>]" >&2
    exit 1
    ;;
esac

if [ -z "${NIXOS_UPDATER_UPDATE_SHELL:-}" ]; then
  rm -rf "$tmp"
  NIXOS_UPDATER_UPDATE_SHELL=1 exec nix shell --inputs-from . \
    nixpkgs#bash nixpkgs#cargo nixpkgs#coreutils nixpkgs#curl nixpkgs#gawk nixpkgs#git \
    nixpkgs#gnugrep nixpkgs#gnused nixpkgs#gzip nixpkgs#jq nixpkgs#rustc \
    -c "$PWD/update.sh" "$@"
fi
shopt -s inherit_errexit

# Writes a pull request's title and body, and the files after them, to $GITHUB_OUTPUT. The files go
# compressed, since Linux holds no environment variable over 128 KiB, and propose.sh gets them in one
report() {
  local title=$1 body=$2 files='{}' path
  shift 2
  if [ -n "${GITHUB_OUTPUT:-}" ]; then
    for path in "$@"; do
      gzip -9 -n -c "$path" | base64 -w 0 >"$tmp/encoded"
      files=$(jq -c --arg path "$path" --rawfile content "$tmp/encoded" '. + {($path): $content}' <<<"$files")
    done
    {
      echo "title=$title"
      echo "body<<NIXOS_UPDATER_EOF"
      echo "$body"
      echo "NIXOS_UPDATER_EOF"
      echo "files=$files"
    } >>"$GITHUB_OUTPUT"
  fi
  echo "$title"
  echo
  echo "$body"
}

case $1 in
  latest | cargo)
    cp Cargo.lock "$tmp/before.lock"
    if [ "$1" = latest ]; then
      cargo update 2>"$tmp/log"
    else
      cargo update --config 'registry.global-min-publish-age="72 hours"' 2>"$tmp/log"
    fi
    cat "$tmp/log" >&2
    if grep -q '^warning: .*publish-age' "$tmp/log"; then
      echo "cargo didn't apply the wait, so the update stops here." >&2
      exit 1
    fi
    if cmp -s "$tmp/before.lock" Cargo.lock; then
      echo "Cargo.lock is up to date."
      exit 0
    fi
    changes=$(awk '
      $1 == "Updating" && $3 ~ /^v/ { print "- " $2 ": " $3 " → " $5 }
      $1 == "Downgrading" { print "- " $2 ": " $3 " → " $5 ", the newest that has waited" }
      $1 == "Adding" { print "- " $2 ": new, " $3 }
      $1 == "Removing" { print "- " $2 ": no longer needed" }
    ' "$tmp/log")
    if [ "$1" = latest ]; then
      why="Moves every dependency to its newest compatible release."
    else
      why="Moves every dependency to its newest compatible release that came out at least 72 hours ago."
    fi
    report "cargo: update dependencies" "$why

$changes" Cargo.lock
    ;;
  nixpkgs)
    rev() {
      jq -r ".nodes[\"$2\"].locked.rev" "$1"
    }
    old=$(rev flake.lock nixpkgs)
    old_home=$(rev tests/flake.lock home-manager)
    nix flake update --flake "path:$PWD" nixpkgs
    new=$(rev flake.lock nixpkgs)
    owner=$(jq -r .nodes.nixpkgs.locked.owner flake.lock)
    nix flake update --flake "path:$PWD/tests" home-manager \
      --override-input nixpkgs "github:$owner/nixpkgs/$new"
    new_home=$(rev tests/flake.lock home-manager)
    if [ "$old" = "$new" ] && [ "$old_home" = "$new_home" ]; then
      echo "flake.lock and tests/flake.lock are up to date at nixpkgs ${old:0:12}."
      exit 0
    fi
    report "flake, tests: update nixpkgs" "Updates nixpkgs from ${old:0:12} to ${new:0:12} \
([changes](https://github.com/NixOS/nixpkgs/compare/$old...$new)), and the tests' home-manager from \
${old_home:0:12} to ${new_home:0:12} \
([changes](https://github.com/nix-community/home-manager/compare/$old_home...$new_home))." \
      flake.lock tests/flake.lock
    ;;
esac
