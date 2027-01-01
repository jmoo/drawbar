# Building from source

Everything goes through Nix, so a checkout needs nothing else installed.

```sh
git clone https://github.com/jmoo/drawbar && cd drawbar
nix run .#drawbar                 # the desktop app
nix run .#drawbar-web             # the browser build, with this guide beside it
nix run .#drawbar-cli -- --help   # the drawbar-cli command
nix build .#site                  # drawbar.app's layout, from this checkout
nix build .#docs                  # this guide
```

`nix run .#drawbar-web` serves on <http://127.0.0.1:8080/>. Set `DRAWBAR_PORT` for
another port.

## Checks

| Command | Runs |
|---|---|
| `nix fmt` | The formatters |
| `nix flake check` | Formatting, Clippy, rustdoc, the script tests and TLC's model check |
| `nix build .#<crate>` | One crate's build and tests |
| `nix build .#drawbarPackages.tests` | The workspace tests and CLI checks |
| `nix build .#drawbarPackages.browser-tests` | The browser suites, on Linux |

A crate's files reach Nix only when its `package.metadata.nix.files` names them, besides
Rust, manifests, `tests/fixtures` and `tests/scripts`. [Testing](testing.md) describes the
suites.

### In CI

| Job | Runs |
|---|---|
| `check` | `nix flake check` |
| `native` | The workspace tests and shipping packages on Linux and macOS, and `scripts/test.bash` on Windows |
| `downloads` | The files releases attach from Linux |
| `web` | `nix build .#site .#drawbarPackages.browser-tests` |
| `corpus` | `nix build .#drawbarPackages.all-corpus`, on `master` and in-repository pull requests |
| `build` | Passes when `native`, `downloads`, `web` and `corpus` pass, or `corpus` is skipped |

## Generated files

Four scripts generate files. Run them in the `nix develop` shell.

| Script | Writes | Run it when |
|---|---|---|
| `scripts/licenses.bash` | The license notices drawbar and `drawbar-cli` carry | `Cargo.lock` changes what either reaches |
| `scripts/glyphs.py` | `drawbar-glyphs.ttf` | The app's text uses a character no font has |
| `scripts/icons.py` | `drawbar-icons.ttf` | The list in `icon.rs` changes |
| `scripts/fonts.py` | The Ubuntu and Hack faces | A bundled font's release changes |

## Build by hand

Cargo needs stable Rust, and on Linux the ALSA headers and `pkg-config`. Run it from
`crates/`, where `.cargo/config.toml` carries a flag the wasm build needs.

```sh
cd crates
cargo run -p drawbar
cargo run -p drawbar-cli -- --help
cargo test --workspace
```

### The browser build

This also needs the `wasm32-unknown-unknown` target and `wasm-bindgen-cli` at the version
in `Cargo.lock`. From `crates/`:

```sh
cargo build -p drawbar --lib --target wasm32-unknown-unknown --release
wasm-bindgen --target web --out-dir drawbar/pkg \
  target/wasm32-unknown-unknown/release/drawbar.wasm
cd drawbar && python3 -m http.server 8000
```

`--lib` is required: without it the module can export nothing. Serve over
`http://localhost`, since WebUSB and the library's storage fail from `file://`.

## Checks by hand

The checks need taplo, shfmt, shellcheck and nixfmt beside rustfmt and Clippy. A version
other than the one Nix pins can disagree with CI.

Format from the repository root, after `git add` of new files:

```sh
cargo fmt --manifest-path crates/Cargo.toml --all
git ls-files -z '*.toml' | xargs -0 taplo format --option array_auto_collapse=false
git ls-files -z '*.sh' '*.bash' | xargs -0 shfmt -w -i 2 -s
git ls-files -z '*.sh' '*.bash' | xargs -0 shellcheck --external-sources
git ls-files -z '*.nix' | xargs -0 nixfmt
```

Lint and test from `crates/`, with each crate's `testFeatures`:

```sh
cargo clippy --locked --workspace --all-targets --features drawbar-format/bundle,drawbar-format/corpus,drawbar-usb/blocking,drawbar-usb/replay,drawbar-usb/corpus,toshokan/web -- --deny warnings
RUSTDOCFLAGS="--deny warnings" cargo doc --locked --workspace --no-deps
cargo test --locked --workspace --features drawbar-format/bundle,drawbar-usb/blocking,drawbar-usb/replay,toshokan/web
```
