{ pkgs, lib }:
let
  manifest = path: builtins.fromTOML (builtins.readFile path);
  inherit (manifest ../Cargo.toml) workspace;
  members = map (path: manifest (../. + "/${path}/Cargo.toml")) workspace.members;
  memberNames = map (member: member.package.name) members;

  allowedDependencies = lib.importJSON ../tests/architecture/dependencies.json;

  dependencyName =
    name: value:
    let
      spec = if value.workspace or false then workspace.dependencies.${name} else value;
    in
    spec.package or name;

  runtimeDependencies =
    table:
    lib.concatMap (lib.mapAttrsToList dependencyName) [
      (table.dependencies or { })
      (table.build-dependencies or { })
    ];

  checkDependencies =
    member:
    let
      inherit (member.package) name;
      tables = [ member ] ++ builtins.attrValues (member.target or { });
      dependencies = lib.unique (lib.concatMap runtimeDependencies tables);
      allowed = allowedDependencies.${name};
      unexpected = lib.subtractLists allowed dependencies;
    in
    lib.assertMsg (unexpected == [ ]) ''
      ${name}: Move ${lib.concatStringsSep ", " unexpected} into the layer that owns it.
    '';

  locked = (manifest ../Cargo.lock).package;
  lockedMembers = lib.filter (pkg: builtins.elem pkg.name memberNames) locked;
  directDependencies = lib.unique (lib.concatMap (pkg: pkg.dependencies or [ ]) lockedMembers);
  byName = builtins.groupBy (dep: builtins.head (lib.splitString " " dep)) directDependencies;
  duplicates = lib.filterAttrs (_: specs: builtins.length specs > 1) byName;

  checkVersions = lib.assertMsg (duplicates == { }) ''
    Cargo.lock: Use one version of each direct dependency.
    Found ${lib.concatStringsSep ", " (lib.flatten (builtins.attrValues duplicates))}.
  '';

  checkLints =
    member:
    lib.assertMsg (member.lints.workspace or false) ''
      ${member.package.name}: Add [lints] with workspace = true to Cargo.toml.
    '';
in
assert checkVersions;
assert lib.all checkLints members;
assert lib.all checkDependencies members;
pkgs.runCommandLocal "kade-architecture" { } ''
  touch "$out"
''
