# A page per release file that redirects to it, for the release of each crate given as
# `{ assets, version }`. `assets` is the scripts/assets.tsv that release was cut with.
{
  lib,
  symlinkJoin,
  writeTextDir,
}:
let
  inherit (lib)
    concatLists
    concatMap
    elemAt
    filter
    mapAttrsToList
    readFile
    replaceStrings
    splitString
    tail
    ;

  # The stable names under drawbar.app/download/ of each release file scripts/assets.tsv
  # lists. A name after the first is one that links published earlier still use.
  # drawbar-cli-v0.12.0 and earlier attach the bare `drawbar-cli-windows`.
  names = {
    drawbar-app = [ "macos" ];
    drawbar-appimage = [ "linux" ];
    drawbar-cli-linux-aarch64-tarball = [
      "drawbar-cli-linux-aarch64"
      "nord-linux-aarch64"
    ];
    drawbar-cli-linux-x86_64-tarball = [
      "drawbar-cli-linux-x86_64"
      "nord-linux-x86_64"
    ];
    drawbar-cli-windows = windowsCli;
    drawbar-cli-windows-zip = windowsCli;
    drawbar-windows = [ "windows" ];
  };
  windowsCli = [
    "drawbar-cli-windows"
    "nord-windows"
  ];

  rowsOf =
    crate: assets:
    filter (row: elemAt row 0 == crate) (
      map (splitString "\t") (tail (filter (line: line != "") (splitString "\n" (readFile assets))))
    );
in
releases:
symlinkJoin {
  name = "drawbar-downloads";
  paths = concatMap (
    row:
    let
      crate = elemAt row 0;
      inherit (releases.${crate}) version;
      tag = "${crate}-v${version}";
      asset = replaceStrings [ "@version@" ] [ version ] (elemAt row 5);
      url = "https://github.com/jmoo/drawbar/releases/download/${tag}/${asset}";
    in
    map (
      name:
      writeTextDir "download/${name}/index.html" ''
        <!doctype html>
        <meta charset="utf-8">
        <meta http-equiv="refresh" content="0; url=${url}">
        <title>${asset}</title>
        <p><a href="${url}">Download ${asset}</a></p>
      ''
    ) names.${elemAt row 2}
  ) (concatLists (mapAttrsToList (crate: release: rowsOf crate release.assets) releases));
}
