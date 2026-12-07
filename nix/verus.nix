{
  lib,
  stdenv,
  fetchurl,
  unzip,
  makeWrapper,
  autoPatchelfHook,
  rust,
}:
let
  inherit (stdenv.hostPlatform) isLinux isDarwin system;
  version = "0.2026.12.20.7c69201";
  platform =
    {
      aarch64-darwin = {
        name = "arm64-macos";
        hash = "sha256-K00XNpyOjhnSBFXNqKwFdoXA8HNUg+qWT5n0x7pWYnw=";
      };
      aarch64-linux = {
        name = "arm64-linux";
        hash = "sha256-Vqfo4GXoa4+wUy9VQ8cpAGH4yGsHiNFd+LaosfIruKo=";
      };
      x86_64-linux = {
        name = "x86-linux";
        hash = "sha256-6trvF5I0Pnu4wiDWNBHSKNiYCF9aZrynnhV1TPRDs2U=";
      };
    }
    .${system} or (throw "Verus ${version} has no release for ${system}");
in
stdenv.mkDerivation {
  pname = "verus";
  inherit version;

  src = fetchurl {
    url = "https://github.com/verus-lang/verus/releases/download/release/${version}/verus-${version}-${platform.name}.zip";
    inherit (platform) hash;
  };

  nativeBuildInputs = [
    unzip
    makeWrapper
  ]
  ++ lib.optional isLinux autoPatchelfHook;
  # rust_verify links the rustc_driver of the exact toolchain Verus was built with.
  buildInputs = [ rust ] ++ lib.optional isLinux stdenv.cc.cc.lib;
  dontStrip = true;

  # verus finds rust_verify, z3 and vstd next to itself, and cargo-verus finds verus the same way.
  installPhase = ''
    runHook preInstall
    mkdir -p $out/libexec/verus $out/bin
    cp -r . $out/libexec/verus
    rm -f $out/libexec/verus/macos_allow_gatekeeper.sh
    ${lib.optionalString isDarwin ''
      install_name_tool -add_rpath ${rust}/lib $out/libexec/verus/rust_verify
    ''}
    wrapProgram $out/libexec/verus/verus --set VERUS_USE_RUSTUP 0
    ln -s $out/libexec/verus/verus $out/libexec/verus/cargo-verus $out/bin
    runHook postInstall
  '';

  doInstallCheck = true;
  installCheckPhase = ''
    $out/bin/verus --version
  '';

  meta = {
    description = "Verified Rust for low-level systems code";
    homepage = "https://github.com/verus-lang/verus";
    license = lib.licenses.mit;
    sourceProvenance = [ lib.sourceTypes.binaryNativeCode ];
    platforms = [
      "aarch64-darwin"
      "aarch64-linux"
      "x86_64-linux"
    ];
  };
}
