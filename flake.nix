/*
  SPDX-License-Identifier: MIT
  Copyright (C) 2026 Jaxxen
*/

{
  description = "nixos-updater: a tray icon and window that keep a NixOS system up to date";

  inputs.nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";

  outputs =
    { self, nixpkgs }:
    let
      inherit (nixpkgs) lib;
      systems = [
        "x86_64-linux"
        "aarch64-linux"
      ];
      forAllSystems = f: lib.genAttrs systems (system: f nixpkgs.legacyPackages.${system});
      packagesFor = pkgs: self.packages.${pkgs.stdenv.hostPlatform.system};
    in
    {
      overlays.default = final: _: {
        nixos-updater = final.callPackage ./nix/app.nix { };
        nixos-updater-helper = final.callPackage ./nix/helper.nix { };
      };

      nixosModules.default = ./nix/nixos-module.nix;
      homeModules.default = ./nix/home-module.nix;

      apps = forAllSystems (_: {
        default = {
          type = "app";
          program = "${self}/nix/run.sh";
          meta.description = "Says that nixos-updater is installed through its NixOS module";
        };
      });

      packages = forAllSystems (
        pkgs:
        let
          nixos-updater = pkgs.callPackage ./nix/app.nix { };
          nixos-updater-helper = pkgs.callPackage ./nix/helper.nix { };
        in
        {
          inherit nixos-updater nixos-updater-helper;
          default = nixos-updater;
        }
      );

      devShells = forAllSystems (
        pkgs:
        let
          app = (packagesFor pkgs).nixos-updater;
        in
        {
          default = pkgs.mkShell {
            inputsFrom = [ app ];
            packages = with pkgs; [
              cargo
              rustc
              rustfmt
              clippy
              rust-analyzer
              nixfmt
            ];
            env = app.compileEnv;
            LD_LIBRARY_PATH = lib.makeLibraryPath app.runtimeLibraries;
          };
        }
      );

      checks = forAllSystems (
        pkgs:
        let
          packages = packagesFor pkgs;
          tree = lib.fileset.toSource {
            root = ./.;
            fileset = lib.fileset.unions [
              ./crates
              ./flake.nix
              ./nix
              ./tests
            ];
          };
        in
        {
          inherit (packages) nixos-updater nixos-updater-helper;

          clippy = packages.nixos-updater.overrideAttrs (old: {
            pname = "nixos-updater-clippy";
            nativeBuildInputs = old.nativeBuildInputs ++ [ pkgs.clippy ];
            buildPhase = "cargo clippy --workspace --all-targets --offline -- -D warnings";
            installPhase = "touch $out";
            postFixup = "";
            desktopItems = [ ];
            doCheck = false;
          });

          rustfmt = pkgs.runCommand "nixos-updater-rustfmt" { nativeBuildInputs = [ pkgs.rustfmt ]; } ''
            find ${tree}/crates -name '*.rs' -print0 | xargs -0 rustfmt --check --edition 2024
            touch "$out"
          '';

          nixfmt = pkgs.runCommand "nixos-updater-nixfmt" { nativeBuildInputs = [ pkgs.nixfmt ]; } ''
            find ${tree} -name '*.nix' -exec nixfmt --check {} +
            touch "$out"
          '';

          workflow =
            pkgs.runCommand "nixos-updater-workflow"
              {
                nativeBuildInputs = [
                  pkgs.jq
                  pkgs.python3
                ];
              }
              ''
                python3 -I ${./tests/workflow.py} ${
                  lib.fileset.toSource {
                    root = ./.;
                    fileset = lib.fileset.unions [
                      ./.github
                      ./update.sh
                    ];
                  }
                }
                touch "$out"
              '';
        }
      );

      formatter = forAllSystems (pkgs: pkgs.nixfmt);
    };
}
