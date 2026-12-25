/*
  SPDX-License-Identifier: MIT
  Copyright (C) 2026 Jaxxen
*/

{
  lib,
  rustPlatform,
  copyDesktopItems,
  makeDesktopItem,
  pkg-config,
  fontconfig,
  maple-mono,
  tzdata,
  wayland,
  libxkbcommon,
  vulkan-loader,
  libGL,
  libx11,
  libxcursor,
  libxi,
  libxrandr,
  libxcb,
}:

let
  runtimeLibraries = [
    wayland
    libxkbcommon
    vulkan-loader
    libGL
    libx11
    libxcursor
    libxi
    libxrandr
    libxcb
  ];
  compileEnv = {
    NIXOS_UPDATER_FC_MATCH = "${lib.getBin fontconfig}/bin/fc-match";
    NIXOS_UPDATER_FALLBACK_FONT = "${maple-mono.NL-Variable}/share/fonts/truetype/MapleMonoNL[wght].ttf";
    NIXOS_UPDATER_FALLBACK_FAMILY = "Maple Mono NL";
  };
in
rustPlatform.buildRustPackage {
  pname = "nixos-updater";
  inherit (import ./source.nix { inherit lib; }) version src cargoLock;

  cargoBuildFlags = [
    "--package"
    "nixos-updater"
  ];
  cargoTestFlags = [
    "--package"
    "nixos-updater"
  ];

  nativeBuildInputs = [
    copyDesktopItems
    pkg-config
  ];

  env = compileEnv // {
    TZDIR = "${tzdata}/share/zoneinfo";
  };

  desktopItems = [
    (makeDesktopItem {
      name = "nixos-updater";
      desktopName = "System Updates";
      comment = "Check for and install updates";
      exec = "nixos-updater --show";
      icon = "system-software-update";
      startupWMClass = "nixos-updater";
      categories = [
        "System"
        "Settings"
      ];
      keywords = [
        "update"
        "upgrade"
        "nixos"
      ];
    })
  ];

  # winit, wgpu and the GL fallback load these with dlopen.
  postFixup = ''
    patchelf --add-rpath ${lib.makeLibraryPath runtimeLibraries} $out/bin/nixos-updater
  '';

  passthru = { inherit runtimeLibraries compileEnv; };

  meta = {
    description = "A tray icon and window that keep a NixOS system up to date";
    license = lib.licenses.mit;
    mainProgram = "nixos-updater";
    platforms = lib.platforms.linux;
  };
}
