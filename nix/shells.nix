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
    ]
    # The cvc5 Lake build uses tar to extract a ZIP archive on macOS.
    ++ lib.optionals isDarwin [
      (pkgs.writeShellScriptBin "tar" ''exec /usr/bin/tar "$@"'')
    ]
    ++ lib.optionals isLinux [ pkgs.unzip ];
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
// lib.optionalAttrs isDarwin {
  ios = pkgs.mkShellNoCC {
    KADE_GPUI_SOURCE = toolchain.gpui;
    GHOSTTY_RELEASE_DIR = toolchain.ghostty.release;
    packages = [
      (rust.override {
        targets = [
          "aarch64-apple-ios-sim"
          "aarch64-apple-ios"
        ];
      })
      pkgs.just
    ];
    shellHook = prepare + ''
      unset SDKROOT DEVELOPER_DIR
      export IPHONEOS_DEPLOYMENT_TARGET=17.0
      export CARGO_TARGET_AARCH64_APPLE_IOS_SIM_LINKER=/usr/bin/clang
      export CARGO_TARGET_AARCH64_APPLE_IOS_LINKER=/usr/bin/clang
      export CC_aarch64_apple_ios_sim=/usr/bin/clang
      export CC_aarch64_apple_ios=/usr/bin/clang
    '';
  };
}
// {
  android = pkgs.mkShellNoCC {
    KADE_GPUI_SOURCE = toolchain.gpui;
    RUSTLS_ANDROID = pkgs.fetchurl {
      url = "https://raw.githubusercontent.com/rustls/rustls-platform-verifier/maven-archive/android-release-support/maven/org/rustls/rustls-platform-verifier/0.2.0/rustls-platform-verifier-0.2.0.aar";
      hash = "sha256-qgIXlCMPvC8L41WZniz2c5jdVj3gZqLhcAH/vQtpEBs=";
    };
    # Android Build Tools 36 reads Kotlin metadata through 2.2.
    KOTLIN_STDLIB = pkgs.fetchurl {
      url = "https://repo.maven.apache.org/maven2/org/jetbrains/kotlin/kotlin-stdlib/2.2.21/kotlin-stdlib-2.2.21.jar";
      hash = "sha256-ZVij0jPaVqIJNLMhWfnbX4btWBbvCY94osIj3Gq7ed0=";
    };
    GHOSTTY_SOURCE = toolchain.ghostty.source;
    GHOSTTY_DEPS = toolchain.ghostty.deps;
    packages = [
      (rust.override { targets = [ "aarch64-linux-android" ]; })
      pkgs.unzip
      pkgs.jdk17
      pkgs.kotlin
      pkgs.zig_0_17
      pkgs.cmake
      pkgs.gnumake
      pkgs.perl
      pkgs.zip
    ];
    shellHook = prepare;
  };
}
