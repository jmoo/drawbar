# What a release attaches for one target: `drawbar-cli`, the project's license, and the
# notices of what is compiled into it, as a zip for Windows and a tarball elsewhere.
{
  commonArgs,
  craneLib,
  cross,
  crossEnv,
  lib,
  sources,
  spec,
  target,
  workspace,
  zip,
}:
let
  inherit (workspace.manifests.drawbar-cli) version;
  inherit (spec.crossPkgs.stdenv.hostPlatform) extensions isWindows parsed;
  program = "drawbar-cli${extensions.executable}";
  stem = "drawbar-cli-${version}-${parsed.cpu.name}-${parsed.kernel.name}";
  notices = ./THIRD-PARTY-NOTICES.txt;
in
craneLib.mkCargoDerivation (
  commonArgs
  // {
    pname = "drawbar-cli-${target}-archive";
    inherit version;
    cargoArtifacts = null;
    doInstallCargoArtifacts = false;
    # Every registry crate linked into the binary must be named in the notices.
    buildPhaseCargoCommand = ''
      cargo tree --locked --offline -p drawbar-cli --edges normal,no-proc-macro \
        --target ${crossEnv.tripleOf spec} --prefix none --format '{p}' |
        sed -e 's/ (\*)$//' | grep -v ' (/' | sed -e 's/ v/ /' | sort -u >linked
      [ -s linked ] || {
        echo "cargo tree listed no crates" >&2
        exit 1
      }
      while read -r crate; do
        grep -qxF -- "- $crate" ${notices} || unlisted="''${unlisted:+$unlisted, }$crate"
      done <linked
      if [ -n "''${unlisted-}" ]; then
        echo "THIRD-PARTY-NOTICES.txt lacks $unlisted; run scripts/licenses.bash" >&2
        exit 1
      fi
    '';
    installPhaseCommand = ''
      mkdir -p "${stem}" "$out"
      cp ${cross.drawbar-cli.${target}}/${program} "${stem}/${program}"
      cp ${../LICENSE} "${stem}/LICENSE"
      cp ${notices} "${stem}/THIRD-PARTY-NOTICES.txt"
      chmod -R u+w,go-w "${stem}"
    ''
    + (
      if isWindows then
        ''
          export TZ=UTC
          find "${stem}" -exec touch --date="@$SOURCE_DATE_EPOCH" {} +
          find "${stem}" | LC_ALL=C sort | zip -9 -X -@ "$out/${stem}.zip"
        ''
      else
        ''
          tar --sort=name --owner=0 --group=0 --numeric-owner --mtime="@$SOURCE_DATE_EPOCH" -c "${stem}" |
            gzip -9n >"$out/${stem}.tar.gz"
        ''
    );
    nativeBuildInputs = lib.optional isWindows zip;
    src = sources.crates.drawbar-cli;
  }
)
