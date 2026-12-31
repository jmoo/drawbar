{
  description = "Read, edit and move the sounds on your keyboard: an app, a command, and Rust libraries.";

  inputs = {
    crane.url = "github:ipetkov/crane";

    flake-parts.url = "github:hercules-ci/flake-parts";

    nixpkgs.url = "github:nixos/nixpkgs/nixos-unstable";

    treefmt-nix = {
      url = "github:numtide/treefmt-nix";
      inputs.nixpkgs.follows = "nixpkgs";
    };
  };

  outputs =
    inputs@{ flake-parts, nixpkgs, ... }:
    flake-parts.lib.mkFlake { inherit inputs; } (
      { config, lib, ... }:
      {
        imports = [ inputs.treefmt-nix.flakeModule ];

        systems = [
          "x86_64-linux"
          "aarch64-linux"
          "aarch64-darwin"
        ];

        flake.overlays.default = lib.composeManyExtensions [
          (final: prev: { lib = prev.lib.extend (_: _: { crane = inputs.crane.mkLib final; }); })
          (import ./overlay.nix)
        ];

        perSystem =
          { system, pkgs, ... }:
          let
            telemetry = lib.fileset.toSource {
              fileset = lib.fileset.unions [
                ./crates/drawbar/telemetry.json
                ./docs/feedback.js
                ./docs/src/privacy.md
                ./js/telemetry
              ];
              root = ./.;
            };
          in
          {
            _module.args.pkgs = import nixpkgs {
              inherit system;
              overlays = [ config.flake.overlays.default ];
            };

            # `nix run` prefers apps over packages, so `nix run .#drawbar-web`
            # launches the site that `nix build .#site` produces.
            apps.drawbar-web = {
              meta.description = "serve the drawbar browser build with its guide and open it";
              program = pkgs.lib.getExe pkgs.drawbarPackages.drawbar-web-launch;
              type = "app";
            };

            apps.telemetry-dashboard = {
              meta.description = "serve a private dashboard of drawbar.app's anonymous counts and open it";
              program = pkgs.lib.getExe (
                pkgs.writeShellApplication {
                  name = "telemetry-dashboard";
                  runtimeInputs = [
                    pkgs.nodejs
                    pkgs.wrangler
                  ];
                  text = "exec node ${telemetry}/js/telemetry/dashboard/dashboard.js";
                }
              );
              type = "app";
            };

            apps.toshokan-browser-crash = {
              meta.description = "kill toshokan's library mid-change in browsers and check what is left";
              program = pkgs.lib.getExe pkgs.drawbarPackages.toshokan-browser-crash-sweep;
              type = "app";
            };

            # Rust tests run in the package builds: `nix build .#drawbarPackages.all`.
            checks = {
              assets =
                pkgs.runCommand "check-assets"
                  {
                    nativeBuildInputs = with pkgs; [
                      cargo
                      git
                      jq
                    ];
                  }
                  ''
                    bash ${./scripts}/check-assets.bash
                    touch "$out"
                  '';
              bump =
                pkgs.runCommand "check-bump"
                  {
                    nativeBuildInputs = with pkgs; [
                      cargo
                      git
                      jq
                    ];
                  }
                  ''
                    bash ${./scripts}/check-bump.bash
                    touch "$out"
                  '';
              clippy = pkgs.drawbarPackages.clippy;
              # CI's Windows job installs its compiler through rustup.
              rustc-pin = pkgs.runCommand "check-rustc-pin" { } ''
                for workflow in ${./.github/workflows/ci.yml} ${./.github/workflows/safari.yml}; do
                  grep -q '^ *RUST_VERSION: ${pkgs.rustc.version}$' "$workflow" || {
                    echo "$workflow's RUST_VERSION differs from nixpkgs' rustc ${pkgs.rustc.version}" >&2
                    exit 1
                  }
                done
                grep -q 'tool: wasm-bindgen@${pkgs.wasm-bindgen-cli.version}$' ${./.github/workflows/safari.yml} || {
                  echo "safari.yml's wasm-bindgen differs from nixpkgs' ${pkgs.wasm-bindgen-cli.version}" >&2
                  exit 1
                }
                touch "$out"
              '';
              rustdoc = pkgs.drawbarPackages.rustdoc;
              site =
                pkgs.runCommand "check-site"
                  {
                    nativeBuildInputs = [ pkgs.git ];
                  }
                  ''
                    bash ${./scripts}/check-site.bash
                    touch "$out"
                  '';
              telemetry =
                pkgs.runCommand "check-telemetry"
                  {
                    nativeBuildInputs = [ pkgs.nodejs ];
                    src = telemetry;
                  }
                  ''
                    node --test "$src"/js/telemetry/test/*.test.js
                    touch "$out"
                  '';
              toshokan-spec = pkgs.drawbarPackages.toshokan-spec;
            };

            devShells.default = pkgs.lib.crane.devShell {
              LD_LIBRARY_PATH = pkgs.lib.makeLibraryPath pkgs.drawbarPackages.guiLibs;
              RUST_SRC_PATH = "${pkgs.rustPlatform.rustLibSrc}";
              inputsFrom = pkgs.lib.attrValues pkgs.drawbarPackages.crates;
              # scripts/* (see their `nix-deps` lines), `mdbook serve docs`, the
              # collector in js/telemetry (its tests, `wrangler dev`), and toshokan's
              # browser suites (geckodriver, lld, wasm-bindgen-cli).
              packages = with pkgs; [
                cargo-about
                curl
                geckodriver
                gh
                jq
                lld
                mdbook
                mdbook-mermaid
                nodejs
                (python3.withPackages (python: [
                  python.fonttools
                  python.picosvg
                  python.skia-pathops
                ]))
                rust-analyzer
                wasm-bindgen-cli
                wrangler
              ];
            };

            legacyPackages = pkgs;

            packages =
              pkgs.drawbarPackages.crates
              // pkgs.drawbarPackages.crossPackages
              // {
                inherit (pkgs.drawbarPackages) docs site;
              }
              // pkgs.lib.optionalAttrs pkgs.stdenv.hostPlatform.isDarwin {
                inherit (pkgs.drawbarPackages) drawbar-app;
              }
              // pkgs.lib.optionalAttrs pkgs.stdenv.hostPlatform.isLinux {
                inherit (pkgs.drawbarPackages) drawbar-appimage toshokan-browser-crash;
              };

            treefmt = {
              programs = {
                nixfmt.enable = true;
                rustfmt = {
                  inherit (pkgs.drawbarPackages.workspace) edition;
                  enable = true;
                };
                shellcheck.enable = true;
                shfmt.enable = true;
                taplo = {
                  enable = true;
                  settings.formatting.array_auto_collapse = false;
                };
              };
              # Follow `source`d files so lib.bash's definitions count.
              settings.formatter.shellcheck.options = [ "--external-sources" ];
            };
          };
      }
    );
}
