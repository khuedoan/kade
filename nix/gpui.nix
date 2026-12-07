{ pkgs }:
let
  inherit (pkgs) lib;
  patched =
    platform: sha256:
    let
      name = if platform == "core" then "gpui" else "gpui_platform_${platform}";
      source = pkgs.fetchurl {
        url = "https://static.crates.io/crates/${name}/${name}-0.3.0.crate";
        inherit sha256;
      };
      extra = ./gpui + "/${platform}";
    in
    ''
      mkdir -p "$out/${name}"
      tar -xzf ${source} -C "$out/${name}" --strip-components=1
      patch -d "$out/${name}" -p1 --fuzz=0 < ${./gpui + "/${platform}.patch"}
      ${lib.optionalString (builtins.pathExists extra) ''cp -R ${extra}/. "$out/${name}/"''}
      # Store mtimes are constant. Track the patched source path in Cargo's fingerprint.
      echo 'const _: Option<&str> = option_env!("KADE_GPUI_SOURCE");' >> "$out/${name}/src/${name}.rs"
    '';
in
pkgs.runCommand "kade-gpui" { nativeBuildInputs = [ pkgs.patch ]; } (
  ''
    ${patched "core" "92c8921628e3982138048a3f759d156040a440ca299c99977a8472e4c311035c"}
    ${patched "apple" "40c66e5c761edd470af0006b280667165bc660767e4baf1f426eed6315ee7c52"}
    ${patched "linux" "661f1ddbc3dd778f083f4bdffc931dfc13ad02c6d4c1b6b434c4b85dbcf12f51"}
    ${patched "macos" "c824aeadb7d718d6407c7cb61912844a89e948085419446b641af737657d3afd"}
  ''
  + lib.optionalString pkgs.stdenv.hostPlatform.isDarwin ''
    echo 'const _: Option<&str> = option_env!("KADE_GPUI_SOURCE");' >> "$out/gpui_platform_apple/build.rs"
  ''
)
