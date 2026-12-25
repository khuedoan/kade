{
  pkgs,
  crane,
  toolchain,
  sourceId,
}:
let
  inherit (pkgs) lib;
  craneLib = (crane.mkLib pkgs).overrideToolchain (_: toolchain.rust);
  src = lib.fileset.toSource {
    root = ../.;
    fileset = lib.fileset.unions [
      ../Cargo.toml
      ../Cargo.lock
      ../LICENSE.md
      ../docs/reference/agent-skill.md
      ../crates
      ../tests
    ];
  };
  native = toolchain.env // {
    inherit src;
    prePatch = ''
      ln -s ${toolchain.gpui} .gpui
    '';
    cargoVendorDir = craneLib.vendorCargoDeps { inherit src; };
    pname = "kade-native";
    version = "0.1.0";
    cargoExtraArgs = "-p kade-desktop -p kade-cli --locked";
    nativeBuildInputs = toolchain.terminalTools;
    buildInputs = toolchain.desktopLibs;
    strictDeps = true;
    doCheck = false;
    dontUseZigConfigure = true;
    dontUseZigBuild = true;
    dontUseZigInstall = true;
    preBuild = ''
      export AWS_LC_SYS_USE_SYSTEM=0
      export ZIG_GLOBAL_CACHE_DIR="$TMPDIR/zig-cache"
    '';
  };

  cargoArtifacts = craneLib.buildDepsOnly native;
  nativeBuild = craneLib.buildPackage (
    native
    // {
      inherit cargoArtifacts;
      KADE_HOST_SOURCE = sourceId;
    }
  );

  desktopPath = lib.makeBinPath [
    pkgs.ffmpeg
    pkgs.poppler-utils
    pkgs.xdg-utils
  ];
  desktopSetup = ''
    wrapProgram "$out/bin/kade-desktop" \
      --prefix LD_LIBRARY_PATH : "${lib.makeLibraryPath native.buildInputs}" \
      --prefix PATH : "${desktopPath}"
    install -Dm644 "${../crates/desktop/assets/Lucide-LICENSE}" "$out/share/licenses/kade/Lucide.txt"
    install -Dm644 "${toolchain.gpui}/gpui_platform_linux/LICENSE-APACHE" "$out/share/licenses/kade/GPUI.txt"
    install -Dm644 "${../crates/desktop/assets/FiraMono-LICENSE}" "$out/share/licenses/kade/FiraMono.txt"
    install -Dm644 "${../crates/desktop/assets/FiraCodeNerdFont-LICENSE}" "$out/share/licenses/kade/FiraCodeNerdFont.txt"
  '';

  updateRevision = ''
    mkdir -p "$out/lib/kade"
    printf '%s\n' ${lib.escapeShellArg sourceId} > "$out/lib/kade/revision"
  '';

  desktop =
    pkgs.runCommand "kade-desktop-${native.version}"
      {
        nativeBuildInputs = [ pkgs.makeWrapper ];
        meta.mainProgram = "kade-desktop";
      }
      ''
        install -Dm755 "${nativeBuild}/bin/kade-desktop" "$out/bin/kade-desktop"
        ln -s "${cli}/bin/kade" "$out/bin/kade"
        mkdir -p "$out/share"
        ln -s "${cli}/share/"* "$out/share/"
        ${updateRevision}
        ${desktopSetup}
      '';

  cli =
    pkgs.runCommand "kade-cli-${native.version}"
      {
        nativeBuildInputs = [ pkgs.installShellFiles ];
        meta.mainProgram = "kade";
      }
      ''
        install -Dm755 "${nativeBuild}/bin/kade" "$out/bin/kade"
        ${updateRevision}
        "$out/bin/kade" completions bash > kade.bash
        "$out/bin/kade" completions zsh > _kade
        "$out/bin/kade" completions fish > kade.fish
        installShellCompletion --bash kade.bash --zsh _kade --fish kade.fish
        mkdir -p "$out/share/powershell/Completions"
        "$out/bin/kade" completions powershell > "$out/share/powershell/Completions/kade.ps1"
      '';

in
{
  inherit nativeBuild;
  workspaceTest = craneLib.mkCargoDerivation (
    native
    // {
      inherit cargoArtifacts;
      pname = "kade-workspace-test";
      nativeBuildInputs = native.nativeBuildInputs ++ [
        pkgs.openssl
        pkgs.python3
        pkgs.jq
      ];
      doInstallCargoArtifacts = false;
      buildPhaseCargoCommand = ''
        cargo test --locked --release -p kade-client --test installed --no-run --message-format=json > test.json
        bash ${./vm-tests/channel.sh} ${cli}/bin/kade ${pkgs.stdenv.hostPlatform.parsed.cpu.name}
      '';
      installPhaseCommand = ''
        executable=$(${lib.getExe pkgs.jq} -r '
          select(.reason == "compiler-artifact" and .target.name == "installed" and .executable != null)
          | .executable
        ' test.json)
        install -Dm755 "$executable" "$out/bin/kade-workspace-test"
        install -Dm755 channel-client "$out/bin/kade-channel-test"
        cp -r test-feed "$out/share"
      '';
    }
  );
  packages = {
    inherit desktop cli;
    default = desktop;
  };
}
