/*
  SPDX-License-Identifier: MIT
  Copyright (C) 2026 Jaxxen
*/

{
  config,
  lib,
  pkgs,
  ...
}:
let
  cfg = config.services.nixos-updater;
  inherit (lib) mkOption types;
  toml = pkgs.formats.toml { };

  color = types.strMatching "#([0-9a-fA-F]{3}|[0-9a-fA-F]{6}|[0-9a-fA-F]{8})";
  number = types.addCheck types.number (n: n >= 0);

  unset =
    type: description:
    mkOption {
      type = types.nullOr type;
      default = null;
      inherit description;
    };

  palette =
    scheme:
    mkOption {
      description = "Colors for when the desktop is ${scheme}, as `#rgb`, `#rrggbb` or `#rrggbbaa`.";
      default = { };
      type = types.submodule {
        options = lib.genAttrs [
          "background"
          "foreground"
          "muted"
          "border"
          "surface"
          "accent"
          "accentForeground"
          "success"
          "danger"
        ] (name: unset color "The ${name} color. Unset keeps the built-in one.");
      };
    };

  colors = p: {
    inherit (p)
      background
      foreground
      muted
      border
      surface
      accent
      success
      danger
      ;
    accent_foreground = p.accentForeground;
  };

  # Drops what's unset, so the app's defaults and the desktop's fonts apply.
  clean =
    value:
    if lib.isAttrs value then
      lib.filterAttrs (_: v: v != null && v != { }) (lib.mapAttrs (_: clean) value)
    else
      value;

  settings = clean {
    color_scheme = cfg.colorScheme;
    style = {
      font = cfg.font.family;
      monospace_font = cfg.font.monospace;
      font_size = cfg.font.size;
      inherit (cfg)
        width
        height
        radius
        padding
        blur
        decorations
        ;
      border_width = cfg.borderWidth;
      animations = cfg.animations.enable;
      animation_ms = cfg.animations.duration;
      light = colors cfg.light;
      dark = colors cfg.dark;
    };
    tray = {
      inherit (cfg.tray) icon;
      icon_available = cfg.tray.iconAvailable;
      icon_updating = cfg.tray.iconUpdating;
      icon_restart = cfg.tray.iconRestart;
      icon_failed = cfg.tray.iconFailed;
    };
  };
in
{
  options.services.nixos-updater = {
    colorScheme = unset (types.enum [
      "auto"
      "light"
      "dark"
    ]) "Which palette to use. Unset, or `auto`, follows the desktop's light or dark setting.";

    font = {
      family = unset types.str "The font family. Unset follows the desktop's font, then fontconfig's.";
      monospace = unset types.str "The font of the update log. Unset follows the desktop's monospace font.";
      size = unset number "The text size, in logical pixels. Unset follows the desktop's font size.";
    };

    width = unset number "The window's width, in logical pixels.";
    height = unset number "The window's height, in logical pixels.";
    radius = unset number "How round the window's corners are. Buttons follow.";
    borderWidth = unset number "The width of the window's border.";
    padding = unset number "The space between the border and the content.";
    blur = unset types.bool "Whether to ask the compositor to blur what shows through a translucent background.";
    decorations = unset types.bool "Whether to use the desktop's title bar instead of a borderless, rounded window.";

    animations = {
      enable = unset types.bool "Whether screens and the progress bar animate.";
      duration = unset types.ints.unsigned "How long a screen takes to come in, in milliseconds.";
    };

    light = palette "light";
    dark = palette "dark";

    tray = {
      icon = unset types.str "The tray icon when there is nothing to do.";
      iconAvailable = unset types.str "The tray icon when updates are ready.";
      iconUpdating = unset types.str "The tray icon while updating.";
      iconRestart = unset types.str "The tray icon when a restart would finish an update.";
      iconFailed = unset types.str "The tray icon after an update failed.";
    };
  };

  config = lib.mkIf (settings != { }) {
    xdg.configFile."nixos-updater/config.toml".source = toml.generate "nixos-updater.toml" settings;
  };
}
