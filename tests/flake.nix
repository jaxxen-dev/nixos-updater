/*
  SPDX-License-Identifier: MIT
  Copyright (C) 2026 Jaxxen
*/

{
  description = "nixos-updater's VM and policy tests";

  inputs = {
    nixpkgs.url = "github:nixos/nixpkgs/nixos-unstable";
    home-manager = {
      url = "github:nix-community/home-manager";
      inputs.nixpkgs.follows = "nixpkgs";
    };
    nixos-updater = {
      url = "path:..";
      inputs.nixpkgs.follows = "nixpkgs";
    };
  };

  outputs =
    {
      nixpkgs,
      home-manager,
      nixos-updater,
      ...
    }:
    let
      system = "x86_64-linux";
      args = {
        inherit nixpkgs home-manager nixos-updater;
        pkgs = nixpkgs.legacyPackages.${system};
      };
    in
    {
      checks.${system} = {
        policy = import ./policy.nix args;
        check = import ./check.nix args;
        apply = import ./apply.nix args;
        desktop = import ./desktop.nix args;
      };
    };
}
