{
  description = "Kade builds and development environments";

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
    crane.url = "github:ipetkov/crane";
    rust-overlay = {
      url = "github:oxalica/rust-overlay";
      inputs.nixpkgs.follows = "nixpkgs";
    };
  };

  outputs =
    {
      self,
      nixpkgs,
      rust-overlay,
      crane,
      ...
    }:
    let
      inherit (nixpkgs) lib;
      linux = [
        "x86_64-linux"
        "aarch64-linux"
      ];
      systems = linux ++ [ "aarch64-darwin" ];
      sourceId = self.rev or (self.narHash or "");
      accountsModule = import ./nix/accounts.nix self;

      forSystem =
        system:
        let
          pkgs = import nixpkgs {
            inherit system;
            overlays = [ rust-overlay.overlays.default ];
          };
          toolchain = import ./nix/toolchain.nix { inherit pkgs; };
          build = import ./nix/packages.nix {
            inherit
              pkgs
              crane
              toolchain
              sourceId
              ;
          };
        in
        {
          formatter = pkgs.nixfmt-tree;
          devShells = import ./nix/shells.nix { inherit pkgs toolchain sourceId; };
          packages = build.packages // {
          };
        };
      outputs = lib.genAttrs systems forSystem;
    in
    {
      nixosModules.accounts = accountsModule;
      formatter = lib.mapAttrs (_: system: system.formatter) outputs;
      devShells = lib.mapAttrs (_: system: system.devShells) outputs;
      packages = lib.genAttrs linux (system: outputs.${system}.packages);
    };
}
