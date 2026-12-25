#!/bin/sh
# SPDX-License-Identifier: MIT
# Copyright (C) 2026 Jaxxen

cat >&2 <<'MESSAGE'
nixos-updater has to be installed through its NixOS module, which adds the services it relies on
and starts it in your session. The Usage section of its README shows how:
https://github.com/jaxxen-dev/nixos-updater
MESSAGE
exit 1
