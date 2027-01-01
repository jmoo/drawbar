# Testing

A failing test should say which behavior or contract broke. The rules are in
[CONTRIBUTING.md](https://github.com/jmoo/drawbar/blob/master/CONTRIBUTING.md#tests-specify-behavior).
Two file-driven sweeps carry most of the evidence: a specimen joins the format
sweep by being readable, and a capture joins the replay sweep by existing.

## drawbar-format

`cargo test -p drawbar-format` runs the unit tests, a round trip of a synthesized file for
every registered tag, and the specimen sweep over `tests/fixtures`. Each specimen is
round-tripped byte for byte, and every registry field is set and read back without moving
another. A large file is also indexed, edited and streamed, and must give the same bytes as
a whole read and write.

With `--features corpus`, the sweep also runs over every file `DRAWBAR_CORPUS_ROOT` holds
that the reader recognizes. Claims about one file live in the `<file>.oracle.json` beside it.

## drawbar-usb

```sh
cargo test -p drawbar-usb --features replay
```

The replay tests drive the whole stack from recorded captures and check that the bytes the
crate emits are the bytes Nord Sound Manager sent. ⚠️ `replay` is not a default feature:
without it, none of the wire encoding is verified.

`drawbar-cli … --record <path>` writes a script, and
[`crates/drawbar-usb/tests/scripts/README.md`](https://github.com/jmoo/drawbar/blob/master/crates/drawbar-usb/tests/scripts/README.md)
describes the format.

## drawbar on an instrument

`cargo test -p drawbar` runs headless, against a scripted instrument. Two more suites drive
an attached one: `crates/drawbar/src/device/hardware.rs` sends and replaces pianos and
samples, and `links_on_hardware.rs` beside it checks links between files and program slots.

They write to the instrument, so they are ignored and do nothing unless
`DRAWBAR_HARDWARE=1`. Close drawbar and Nord Sound Manager first, and run one test at a time:

```sh
DRAWBAR_HARDWARE=1 cargo test -p drawbar --lib device::hardware -- --ignored --test-threads=1 --nocapture
DRAWBAR_HARDWARE=1 cargo test -p drawbar --lib device::links_on_hardware -- --ignored --test-threads=1 --nocapture
```

`DRAWBAR_HARDWARE_CLI` names the `drawbar-cli` they check with, when it is not on the path.
The sources of the first suite are slots on the instrument:

| Variable | Default | Holds |
|---|---|---|
| `DRAWBAR_HARDWARE_PIANO` | `1:6` | a piano library of a few megabytes |
| `DRAWBAR_HARDWARE_OTHER_PIANO` | `6:3` | another piano library of a few megabytes |
| `DRAWBAR_HARDWARE_SAMPLE` | `1:20` | a sample instrument of more than a megabyte |
| `DRAWBAR_HARDWARE_PROGRAM` | `6:9` | a program that plays a piano and a sample, which the bundle test reads |

The first suite writes only to the last vacant slots of bank 1, and deletes only names it
gave. The second writes to programs 7:6 and 7:44, which must be empty, to programs 8:1 to
8:12, which it puts back, and to one empty sample slot. `DRAWBAR_HARDWARE_SMALL_SAMPLE` names
the sample file it sends.

## In the browser

`crates/drawbar/tests/web.rs` runs the browser's library through its worker, and toshokan's
`backends`, `effects`, `hints` and `web` suites run its browser backends. On Linux, Nix runs
both crates' suites in Chromium and Firefox:

```sh
nix build .#drawbarPackages.browser-tests
```

Each crate declares its browser suites as `browserTests` in its `[package.metadata.nix]`.

Elsewhere, from `crates/` in `nix develop`, point the runner at a browser's
driver, with the browser installed:

```sh
CARGO_TARGET_WASM32_UNKNOWN_UNKNOWN_RUNNER=wasm-bindgen-test-runner \
  CHROMEDRIVER=chromedriver cargo test -p drawbar --target wasm32-unknown-unknown --test web
CARGO_TARGET_WASM32_UNKNOWN_UNKNOWN_RUNNER=wasm-bindgen-test-runner \
  GECKODRIVER=geckodriver cargo test -p toshokan --features web --target wasm32-unknown-unknown \
  --test backends --test effects --test hints --test web
```

For Edge, set `MSEDGEDRIVER`. For Safari, set `SAFARIDRIVER=/usr/bin/safaridriver` after
`sudo safaridriver --enable`.

`nix build .#toshokan-browser-crash` kills toshokan's library partway through its power-loss
workloads on Linux, and checks that nothing acknowledged is lost or damaged.

## Everything at once

`nix flake check` and `nix build .#drawbarPackages.tests .#drawbarPackages.shipping .#site` run the
public CI gates locally. On Linux, add `.#drawbarPackages.browser-tests` for declared browser
suites. See [Building from source](building.md).

From `crates/`, `nix develop -c bash ../scripts/test.bash` runs the same native suite without
a sandbox. It then runs drawbar's `store::` and `app::` tests on folders that rename as a
browser's do.

`nix build .#drawbarPackages.all-corpus` runs every suite against the pinned private corpus,
and `.#drawbarPackages.<crate>-corpus` runs one crate's.

A change to toshokan also needs `scripts/evidence.bash`, which adds its retention and crash
sweeps and gates the merge. `--fast` runs toshokan's own suite and Clippy, for every change in
between.
