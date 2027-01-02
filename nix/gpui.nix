{ pkgs }:
let
  upstream = pkgs.fetchurl {
    url = "https://codeload.github.com/zed-industries/gpui/tar.gz/e7aeb804605e8b220d0213e47617e23a5c258b3b";
    hash = "sha256-mZVO8u7jOtWU/nhuY2Q6RQMMfFdzQR7864C3pRsi1jc=";
  };
  android = pkgs.fetchurl {
    url = "https://codeload.github.com/itsbalamurali/gpui-mobile/tar.gz/247d46235e3f5b09db8ef69c216d5ce3b354ce4e";
    hash = "sha256-fNPozPWylG3+yCFkHfopGQp4id0zKTh2bOgJy6dIS9w=";
  };
in
pkgs.runCommand "kade-gpui" { nativeBuildInputs = [ pkgs.patch ]; } ''
  mkdir -p "$out/gpui-mobile"
  tar -xzf ${upstream} -C "$out" --strip-components=1
  for change in ${./gpui/core.patch} ${./gpui/apple.patch} ${./gpui/ios.patch} ${./gpui/linux.patch} ${./gpui/macos.patch}; do
    patch -d "$out" -p1 --fuzz=0 < "$change"
  done
  cp -R ${./gpui/apple}/. "$out/crates/gpui_renderer_metal/"
  cp -R ${./gpui/linux}/. "$out/crates/gpui_platform_linux/"
  tar -xzf ${android} -C "$out/gpui-mobile" --strip-components=1
  patch -d "$out/gpui-mobile" -p1 --fuzz=0 < ${./gpui/android.patch}

  # Store mtimes are constant. Track the source path in Cargo's fingerprint.
  for dir in "$out"/crates/* "$out"/gpui-mobile; do
    for file in "$dir/src/$(basename "$dir").rs" "$dir/src/lib.rs" "$dir/build.rs"; do
      if test -f "$file"; then
        echo 'const _: Option<&str> = option_env!("KADE_GPUI_SOURCE");' >> "$file"
      fi
    done
  done
''
