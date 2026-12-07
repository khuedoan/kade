{ pkgs }:
let
  inherit (pkgs.stdenv) hostPlatform;
  version = "1.0.1";

  archive =
    name: hash:
    pkgs.fetchurl {
      inherit name hash;
      url = "https://release.files.ghostty.org/libghostty-vt/${version}/${name}";
    };
  apple = archive "ghostty-vt-${version}.xcframework.zip" "sha256-wPljEnf3JhVMj1IZVNF83EGqxGJvwN+M+SWhnuWOgps=";
  source = archive "libghostty-vt-${version}.tar.gz" "sha256-Mz386XZB75tTa7ngiQethquqraUOj3QXtw2ShK3vN6o=";
  deps = archive "libghostty-vt-${version}-deps.tar.gz" "sha256-kaThCWClK/W/SxWqKizdr/ionWzZA9MFW9pP0X3jNW0=";
in
{
  inherit version source deps;
  release = pkgs.linkFarm "ghostty-vt-${version}-release" (
    if hostPlatform.isDarwin then
      {
        ${apple.name} = apple;
      }
    else
      {
        ${source.name} = source;
        ${deps.name} = deps;
      }
  );
}
