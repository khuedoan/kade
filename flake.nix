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
          runDesktop = pkgs.writeShellScript "kade-desktop" ''
            set -e
            target="''${CARGO_TARGET_DIR:-target}"
            cargo build --release --locked -p kade-cli -p kade-desktop --target-dir "$target"
            exec "$target/release/kade-desktop" "$@"
          '';
          desktopApp = {
            type = "app";
            program = toString (
              pkgs.writeShellScript "run-kade" ''
                exec nix develop .#desktop --command ${runDesktop} "$@"
              ''
            );
          };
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
          apps = {
            default = desktopApp;
            desktop = desktopApp;
          };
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
      apps.aarch64-darwin = outputs.aarch64-darwin.apps;
      formatter = lib.mapAttrs (_: system: system.formatter) outputs;
      devShells = lib.mapAttrs (_: system: system.devShells) outputs;
      checks = lib.mapAttrs (_: system: system.checks) outputs;
      packages = lib.genAttrs linux (system: outputs.${system}.packages);
    };
}
