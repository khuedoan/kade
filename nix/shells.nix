{
  pkgs,
  toolchain,
  sourceId,
}:
let
  inherit (pkgs) lib;
  inherit (pkgs.stdenv.hostPlatform) isDarwin isLinux system;
  inherit (toolchain)
    rust
    terminalTools
    desktopLibs
    systemLibs
    ;
  # Cargo requires local patch paths before it can resolve either workspace.
  prepare = ''
    if [ -f nix/gpui.nix ] && [ "$(readlink .gpui || true)" != "${toolchain.gpui}" ]; then
      ln -sfn "${toolchain.gpui}" .gpui
    fi
  '';
  verus = pkgs.callPackage ./verus.nix { inherit rust; };
  baseTools = [
    pkgs.git
    rust
    pkgs.just
    pkgs.mdbook
  ]
  ++ terminalTools;
  terminalEnv = toolchain.env // {
    KADE_HOST_SOURCE = sourceId;
  };
  desktopEnv =
    terminalEnv
    // lib.optionalAttrs isLinux {
      LD_LIBRARY_PATH = lib.makeLibraryPath desktopLibs;
    };
  xcode = pkgs.writeShellScriptBin "xcrun" ''
    unset DEVELOPER_DIR SDKROOT
    exec /usr/bin/xcrun "$@"
  '';

  desktop = pkgs.mkShell (
    desktopEnv
    // {
      packages = baseTools ++ [ pkgs.poppler-utils ];
      buildInputs = desktopLibs;
      shellHook =
        prepare
        + lib.optionalString isDarwin ''
          export PATH="${xcode}/bin:$PATH"
        '';
    }
  );

  test = desktop.overrideAttrs (
    old:
    {
      # The test must own Sway directly so that stopping it also closes the display.
      nativeBuildInputs =
        old.nativeBuildInputs
        ++ [
          pkgs.cargo-machete
          pkgs.ncurses
          pkgs.openssh
        ]
        ++ lib.optional isDarwin pkgs.python3
        ++ lib.optionals isLinux (
          with pkgs;
          [
            cargo-mutants
            dbus
            dragon-drop
            ffmpeg
            grim
            iproute2
            kitty
            nftables
            sway-unwrapped
            util-linux
            wl-clipboard
            (python3.withPackages (ps: [
              ps.dbus-python
              ps.pygobject3
            ]))
          ]
        );
    }
    // lib.optionalAttrs isLinux {
      # alloca 0.4 enables LLVM bitcode for the literal CC=clang. The system
      # linker needs native objects. Select the same Clang by its full path.
      shellHook = prepare + ''
        export CC="${pkgs.clang}/bin/clang"
      '';
      FONTCONFIG_FILE = pkgs.makeFontsConf {
        fontDirectories = [
          pkgs.dejavu_fonts
          pkgs.noto-fonts-color-emoji
        ];
        impureFontDirectories = [ ];
      };
      KADE_TEST_ATSPI = "${pkgs.at-spi2-core}/libexec";
      KADE_TEST_DBUS_CONFIG = "${pkgs.dbus}/share/dbus-1/session.conf";
      VK_DRIVER_FILES = "${pkgs.mesa}/share/vulkan/icd.d/lvp_icd.${pkgs.stdenv.hostPlatform.parsed.cpu.name}.json";
    }
  );
in
{
  inherit desktop test;
  default = desktop;

  cli = pkgs.mkShell (
    terminalEnv
    // {
      packages = baseTools;
      shellHook = prepare;
      buildInputs = systemLibs;
    }
  );

  coverage = test.overrideAttrs (_: {
    KADE_COVERAGE_TOOLCHAIN = rust.override {
      extensions = [ "llvm-tools-preview" ];
    };
    RUSTC_WORKSPACE_WRAPPER = pkgs.writeShellScript "kade-instrument" ''
      exec "$@" -C instrument-coverage -Cllvm-args=-runtime-counter-relocation
    '';
  });

  tools = pkgs.mkShell {
    packages = with pkgs; [
      just
      mdbook
      nixfmt
      statix
      deadnix
    ];
  };

  containers = pkgs.mkShell {
    shellHook = prepare;
    packages = [
      rust
      pkgs.git
      pkgs.gnutar
      pkgs.just
    ]
    ++ lib.optionals isLinux [ pkgs.util-linux ];
  };

  verus = pkgs.mkShell {
    shellHook = prepare;
    packages = [
      rust
      verus
    ];
  };

  formal = pkgs.mkShell {
    packages = [
      pkgs.git
      pkgs.lean4
      pkgs.just
    ];
  };
}
// lib.optionalAttrs (system == "x86_64-linux") {
  fuzz = pkgs.mkShell {
    shellHook = prepare;
    packages = [
      (pkgs.rust-bin.selectLatestNightlyWith (nightly: nightly.minimal))
      pkgs.cargo-fuzz
      pkgs.llvmPackages.clang
    ];
  };
}
