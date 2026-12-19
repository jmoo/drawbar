# The Cargo workspace as its manifests state it. Nothing here builds.
{ lib }:
let
  inherit (lib)
    attrNames
    attrValues
    concatMap
    concatStringsSep
    filter
    findFirst
    genericClosure
    importTOML
    listToAttrs
    nameValuePair
    optionalString
    unique
    ;

  root = ../crates;

  manifest = (importTOML (root + "/Cargo.toml")).workspace;

  members = map (
    member:
    let
      dir = root + "/${member}";
      toml = importTOML (dir + "/Cargo.toml");
    in
    {
      inherit dir;
      inherit (toml) package;
      # The members this one names by path, in any dependency table.
      dependencies = unique (
        map (dependency: at (dir + "/${dependency.path}")) (
          filter (dependency: dependency ? path) (
            concatMap (table: concatMap (kind: attrValues (table.${kind} or { })) dependencyKinds) (
              [ toml ] ++ attrValues (toml.target or { })
            )
          )
        )
      );
    }
  ) manifest.members;

  dependencyKinds = [
    "build-dependencies"
    "dependencies"
    "dev-dependencies"
  ];

  at =
    dir:
    (findFirst (member: member.dir == dir) (throw "${toString dir} is not a workspace member") members)
    .package.name;

  dependencies = listToAttrs (
    map (member: nameValuePair member.package.name member.dependencies) members
  );

  # Every member's `[package]` table, keyed by the name cargo knows it by.
  manifests = listToAttrs (map (member: nameValuePair member.package.name member.package) members);

  # Crates declare test-only features in `package.metadata.nix.testFeatures`, so new
  # workspace members need no wiring.
  testFeaturesFor = name: manifests.${name}.metadata.nix.testFeatures or [ ];
in
{
  inherit manifests root testFeaturesFor;

  # A member and every member it depends on, however far.
  closureOf =
    name:
    map (item: item.key) (genericClosure {
      operator = item: map (key: { inherit key; }) dependencies.${item.key};
      startSet = [ { key = name; } ];
    });

  # Every member's directory, keyed as `manifests` is.
  dirs = listToAttrs (map (member: nameValuePair member.package.name member.dir) members);
  inherit (manifest.package) edition repository;

  # The crates with a `corpus` feature.
  corpusCrates = [
    "drawbar-format"
    "drawbar-usb"
  ];

  featureArgs =
    features: optionalString (features != [ ]) "--features ${concatStringsSep "," features}";

  testFeatures = concatMap (name: map (feature: "${name}/${feature}") (testFeaturesFor name)) (
    attrNames manifests
  );
}
