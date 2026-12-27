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
          vmTests = import ./nix/vm-tests.nix {
            inherit pkgs accountsModule;
            inherit (build) packages nativeBuild workspaceTest;
          };
        in
        {
          formatter = pkgs.nixfmt-tree;
          devShells = import ./nix/shells.nix { inherit pkgs toolchain sourceId; };
          checks = {
            architecture = import ./nix/architecture.nix { inherit pkgs lib; };
          }
          // lib.optionalAttrs pkgs.stdenv.hostPlatform.isLinux vmTests.checks;
          packages = build.packages // {
            inherit (vmTests) network-driver;
          };
        };
      outputs = lib.genAttrs systems forSystem;
    in
    {
      nixosModules.accounts = accountsModule;
      formatter = lib.mapAttrs (_: system: system.formatter) outputs;
      devShells = lib.mapAttrs (_: system: system.devShells) outputs;
      checks = lib.mapAttrs (_: system: system.checks) outputs;
      packages = lib.genAttrs linux (system: outputs.${system}.packages);
    };
}
