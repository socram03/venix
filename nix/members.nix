# A workspace source holding only `crates`' files and every other member's manifest, so editing
# those members leaves a build of `crates` unchanged. Cargo still loads each member, so `stub`
# gives the bare ones an empty library before the build.
{ lib }:

let
  inherit ((lib.importTOML ../Cargo.toml).workspace) members;
  packages = lib.listToAttrs (
    map (
      dir:
      let
        path = ../. + "/${dir}";
        manifest = lib.importTOML (path + "/Cargo.toml");
      in
      lib.nameValuePair manifest.package.name { inherit path manifest; }
    ) members
  );

  dependencies =
    manifest:
    let
      tables = manifest.target or { };
      names = lib.mapAttrsToList (name: dep: dep.package or name);
      direct =
        table:
        names (table.dependencies or { })
        ++ names (table.build-dependencies or { })
        ++ names (table.dev-dependencies or { });
    in
    builtins.filter (name: packages ? ${name}) (
      lib.concatMap direct ([ manifest ] ++ lib.attrValues tables)
    );

  closure =
    roots:
    let
      entry = key: { inherit key; };
    in
    map (item: item.key) (
      builtins.genericClosure {
        startSet = map entry roots;
        operator = item: map entry (dependencies packages.${item.key}.manifest);
      }
    );

  stub = ''
    for manifest in crates/*/Cargo.toml; do
      member=''${manifest%/Cargo.toml}
      [ -e "$member/src" ] || { mkdir "$member/src" && : > "$member/src/lib.rs"; }
    done
  '';

  source =
    {
      roots,
      tests ? false,
      config ? true,
    }:
    let
      selected = closure roots;
      has = name: builtins.elem name selected;
      files =
        name:
        if name == "plugin-harness" && !tests then
          lib.fileset.difference packages.${name}.path ../crates/plugin-harness/tests
        else
          packages.${name}.path;
    in
    lib.fileset.toSource {
      root = ../.;
      fileset = lib.fileset.unions (
        [
          ../Cargo.toml
          ../Cargo.lock
          (lib.fileset.fileFilter (file: file.name == "Cargo.toml") ../crates)
        ]
        ++ map files selected
        ++ lib.optional config ../.cargo
        ++ lib.optional (has "phoenix-hook") ../crates/platform.rs
        ++ lib.optional (has "phoenix-runtime") ../wit
        ++ lib.optional (has "phoenix-runtime-desktop") ../crates/inject
        ++ lib.optionals (has "phoenix-inject") [
          ../crates/loader/winres.rs
          ../crates/ui-desktop/src/tools.sunbird.Sunbird.png
        ]
      );
    };

  scope = selection: {
    src = source selection;
    postPatch = stub;
  };
in
{
  inherit source stub scope;
  flags = roots: lib.concatMapStringsSep " " (name: "-p ${name}") roots;
  cached =
    craneLib: args: selection:
    scope selection // { cargoArtifacts = craneLib.buildDepsOnly args; };
}
