{ pkgs }:
let
  inherit (pkgs) lib;
  inherit (pkgs.stdenv.hostPlatform) isLinux;
  rustVersion = (builtins.fromTOML (builtins.readFile ../rust-toolchain.toml)).toolchain.channel;
  ghostty = import ./ghostty.nix { inherit pkgs; };
  gpui = import ./gpui.nix { inherit pkgs; };
  systemLibs = with pkgs; [
    sqlite
    openssl
    zlib
  ];
in
{
  inherit ghostty gpui systemLibs;
  rust = pkgs.rust-bin.stable.${rustVersion}.default;
  env = {
    GHOSTTY_RELEASE_DIR = ghostty.release;
    KADE_GPUI_SOURCE = gpui;
  };

  terminalTools =
    with pkgs;
    [
      pkg-config
      cmake
      gnumake
      perl
    ]
    ++ lib.optionals isLinux [
      zig_0_17
      clang
      mold
    ];

  desktopLibs =
    systemLibs
    ++ (
      with pkgs;
      if isLinux then
        [
          fontconfig
          freetype
          libxkbcommon
          vulkan-loader
          wayland
        ]
      else
        [
          apple-sdk_26
        ]
    );
}
