/*
  SPDX-License-Identifier: MIT
  Copyright (C) 2026 Jaxxen
*/

{
  lib,
  rustPlatform,
}:

rustPlatform.buildRustPackage {
  pname = "nixos-updater-helper";
  inherit (import ./source.nix { inherit lib; }) version src cargoLock;

  cargoBuildFlags = [
    "--package"
    "nixos-updater-helper"
  ];
  cargoTestFlags = [
    "--package"
    "nixos-updater-helper"
    "--package"
    "nixos-updater-common"
  ];

  meta = {
    description = "The system side of nixos-updater: checks for and applies flake input updates";
    license = lib.licenses.mit;
    mainProgram = "nixos-updater-helper";
    platforms = lib.platforms.linux;
  };
}
