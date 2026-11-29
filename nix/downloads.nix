# A page per release file that redirects to it at the given crate versions.
{
  lib,
  symlinkJoin,
  writeTextDir,
}:
let
  inherit (lib)
    concatMap
    elemAt
    filter
    readFile
    replaceStrings
    splitString
    tail
    ;

  # The stable names under drawbar.app/download/ of each release file scripts/assets.tsv
  # lists. A name after the first is one that links published earlier still use.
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
    drawbar-cli-windows = [
      "drawbar-cli-windows"
      "nord-windows"
    ];
    drawbar-windows = [ "windows" ];
  };
in
versions:
symlinkJoin {
  name = "drawbar-downloads";
  paths = concatMap (
    line:
    let
      row = splitString "\t" line;
      crate = elemAt row 0;
      tag = "${crate}-v${versions.${crate}}";
      asset = replaceStrings [ "@version@" ] [ versions.${crate} ] (elemAt row 5);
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
  ) (tail (filter (line: line != "") (splitString "\n" (readFile ../scripts/assets.tsv))));
}
