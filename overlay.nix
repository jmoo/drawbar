final: prev:
let
  inherit (final) lib;
  inherit (lib)
    concatMapAttrs
    genAttrs
    listToAttrs
    mapAttrs
    mapAttrs'
    nameValuePair
    ;

  workspace = import ./nix/workspace.nix { inherit lib; };

  # `<crate>-<suffix>` for each corpus crate.
  corpusNamed =
    suffix: suites:
    listToAttrs (
      map (crate: nameValuePair "${crate}-${suffix}" suites.${crate}) workspace.corpusCrates
    );
in
{
  # Everything the project builds, and what builds it. Each file states its inputs
  # as arguments, which `callPackage` fills from this scope and then from nixpkgs.
  # ⚠️ No attribute name here may depend on `self`: listing the scope's names would
  # then need the scope.
  drawbarPackages = lib.makeScope final.newScope (
    self:
    let
      inherit (self) callPackage;
    in
    {
      inherit workspace;

      craneLib = lib.crane;
      sources = import ./nix/sources.nix {
        inherit lib;
        inherit (final) runCommandLocal;
        inherit (self) craneLib workspace;
      };
      # What every cargo build of the workspace starts from.
      commonArgs = {
        # ⚠️ Crane otherwise reads the lock file out of each build's `src` while
        # evaluating, and a crate's `src` is a derivation.
        cargoVendorDir = self.craneLib.vendorCargoDeps { src = self.sources.workspace; };
        src = self.sources.workspace;
        strictDeps = true;
      };
      inherit (callPackage ./crates/drawbar/native-libs.nix { }) audioArgs guiLibs;
      cargoArtifacts = callPackage ./nix/cargo-artifacts.nix { };
      mkCrate = callPackage ./nix/crate.nix { };

      # A crate with a `package.nix` builds itself; any other is `mkCrate`'s.
      crates = mapAttrs (
        crate: dir:
        if builtins.pathExists (dir + "/package.nix") then
          callPackage (dir + "/package.nix") { }
        else
          self.mkCrate { inherit crate; }
      ) workspace.dirs;

      cliInstallCheck = callPackage ./crates/drawbar-cli/install-check.nix { };

      inherit (callPackage ./nix/cross/targets.nix { }) crateTargets emulators targets;
      crossEnv = import ./nix/cross/env.nix { inherit lib; };
      mkCross = callPackage ./nix/cross/build.nix { };
      cross = mapAttrs (
        crate: names: genAttrs names (name: self.mkCross crate name self.targets.${name})
      ) self.crateTargets;

      # The archive of each target `drawbar-cli` builds for.
      archives = mapAttrs' (
        target: _:
        nameValuePair "drawbar-cli-${target}-${if target == "windows" then "zip" else "tarball"}" (
          callPackage ./crates/drawbar-cli/archive.nix {
            inherit target;
            spec = self.targets.${target};
          }
        )
      ) self.cross.drawbar-cli;

      # Every `<crate>-<target>` this host builds, the release archives and the web
      # bundle in one set, because the names are host-dependent and a consumer
      # enumerating them cannot write the list down.
      crossPackages =
        concatMapAttrs (crate: mapAttrs' (target: nameValuePair "${crate}-${target}")) self.cross
        // self.archives
        // {
          inherit (self) drawbar-web;
        };

      tests = callPackage ./nix/tests.nix { };
      clippy = callPackage ./nix/clippy.nix { };
      rustdoc = callPackage ./nix/rustdoc.nix { };
      browser-tests = callPackage ./nix/browser-tests.nix { };

      drawbar-web = callPackage ./crates/drawbar/web.nix { };
      drawbar-web-launch = callPackage ./crates/drawbar/web-launch.nix { };
      drawbar-app = callPackage ./crates/drawbar/macos-app.nix { };

      # drawbar as one Linux executable: the tested binary, set to run on the host's
      # libraries, and the AppImage runtime.
      drawbar-appimage = callPackage ./crates/drawbar/appimage {
        inherit (self.crates) drawbar;
        inherit (workspace) repository;
      };

      # The power-loss workloads and checker in a page whose runs a driver kills, in
      # Chromium and Firefox; Linux only, as the other browser suites.
      toshokan-browser-crash = callPackage ./crates/toshokan/power-loss/browser {
        wasm = callPackage ./crates/toshokan/power-loss/browser/wasm.nix { };
      };
      # `nix run .#toshokan-browser-crash -- --stride 1`: the whole crash sweep,
      # with WebKit on macOS.
      toshokan-browser-crash-sweep = self.toshokan-browser-crash.sweep;

      # The portable-root protocol, model-checked: the small suite, and the deep one.
      toshokan-spec = callPackage ./crates/toshokan/spec { suite = "toshokan-spec"; };
      toshokan-spec-configs = callPackage ./crates/toshokan/spec/configs.nix { };
      toshokan-spec-deep = callPackage ./crates/toshokan/spec { suite = "toshokan-spec-deep"; };

      docs = callPackage ./nix/docs.nix { };
      mkDownloads = callPackage ./nix/downloads.nix { };
      site = callPackage ./nix/site.nix { web = self.drawbar-web; };

      # The corpus package supplies its library-filtered committed tier; `full` adds
      # the R2 vendor samples, untrimmed captures and bundles.
      corpus = final.callPackage (import ./nix/corpus.nix) { };
      corpus-full = self.corpus.override { full = true; };

      # The full tier is the committed suite pointed at the bigger assembly.
      corpusSuites = {
        committed = genAttrs workspace.corpusCrates (
          crate: callPackage ./nix/corpus-suite.nix { inherit crate; }
        );
        full = mapAttrs (
          _: suite:
          suite.override {
            corpus = self.corpus-full;
            tier = "corpus-full";
          }
        ) self.corpusSuites.committed;
      };

      # `all` excludes the corpus roll-ups; the R2 tier needs credentials this build
      # cannot assume.
      all = final.linkFarm "all" (
        self.crates
        // self.crossPackages
        // {
          inherit (self) docs;
        }
      );
      all-corpus = final.linkFarm "all-corpus" self.corpusSuites.committed;
      # ⚠️ R2 stays outside checks because it needs credentials or a store seeded
      # by `corpus nix-add`.
      all-corpus-full = final.linkFarm "all-corpus-full" self.corpusSuites.full;

      # Each crate's shipping build on its own features; `tests` runs the suites.
      shipping = final.linkFarm "packages" (
        mapAttrs (_: crate: crate.overrideAttrs { doCheck = false; }) self.crates
      );
    }
    // corpusNamed "corpus" self.corpusSuites.committed
    // corpusNamed "corpus-full" self.corpusSuites.full
  );
}
