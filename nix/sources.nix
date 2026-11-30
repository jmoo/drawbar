# What cargo builds from: the whole workspace, and each crate with only the members
# it depends on.
{
  craneLib,
  lib,
  runCommandLocal,
  workspace,
}:
let
  inherit (lib)
    attrNames
    concatMapStrings
    genAttrs
    subtractLists
    ;
  inherit (lib.fileset) maybeMissing toSource unions;
  inherit (lib.path) removePrefix;
  inherit (workspace) root;

  # A member's Rust and manifests, its committed specimens and replay scripts, and
  # the files its `package.metadata.nix.files` names.
  filesOf =
    name:
    let
      dir = workspace.dirs.${name};
    in
    unions (
      [
        (craneLib.fileset.commonCargoSources dir)
        (maybeMissing (dir + "/tests/fixtures"))
        (maybeMissing (dir + "/tests/scripts"))
      ]
      ++ map (file: dir + "/${file}") (workspace.manifests.${name}.metadata.nix.files or [ ])
    );

  sourceOf =
    names:
    toSource {
      inherit root;
      fileset = unions (
        [
          (root + "/.cargo/config.toml")
          (root + "/Cargo.lock")
          (root + "/Cargo.toml")
        ]
        ++ map filesOf names
      );
    };

  members = attrNames workspace.manifests;
  whole = sourceOf members;

  # Every member's manifest, with a stand-in for each target it names.
  standIns = craneLib.mkDummySrc { src = whole; };
  standIn =
    name:
    let
      dir = removePrefix root workspace.dirs.${name};
    in
    ''
      cp -r ${standIns}/${dir} "$out/${dir}"
    '';
in
{
  # ⚠️ Cargo loads every member's manifest and looks for its targets, whatever it
  # builds, so the members a crate does not depend on are present as stand-ins.
  # The derivation's name is the directory crane unpacks into, and the dependency
  # build's must match it.
  crates = genAttrs members (
    crate:
    let
      closure = workspace.closureOf crate;
    in
    runCommandLocal "source" { } ''
      cp -r ${sourceOf closure} "$out"
      chmod u+w "$out"
      ${concatMapStrings standIn (subtractLists closure members)}
    ''
  );

  workspace = whole;
}
