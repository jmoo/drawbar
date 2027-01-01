# Tools and checks

Tools come from Nix; do not assume one is installed globally. Without Nix, follow
[Build by hand](building.md#build-by-hand) and
[Checks by hand](building.md#checks-by-hand). Run Cargo from
`crates/`, inside `nix develop`.

[Building from source](building.md) covers builds, generated files and
CI's jobs, and [Testing](testing.md) what each suite verifies.

## Before a change is done

| Command | When |
|---|---|
| `nix fmt` | Always |
| `nix develop -c cargo test --workspace`, in `crates/` | Always |
| `nix flake check` | Always; CI's `check` job |
| `nix build .#drawbarPackages.all-corpus`, or `.#drawbarPackages.<crate>-corpus` for one crate | Decoded layout or protocol evidence changed, and you can read the corpus |
| `scripts/evidence.bash --fast`, and without `--fast` before the merge | toshokan changed; CI does not run all of it |

In Nix, alphabetize attribute-set keys. Use a dotted path for one child (`a.b.c = v`) and
braces for two or more.

## The corpus

Proprietary specimens live in the private `jmoo/nord-corpus`. The `corpus` Cargo feature
reads the tree `DRAWBAR_CORPUS_ROOT` names, which can be any tree of Nord files;
[`crates/drawbar-format/tests/fixtures`](https://github.com/jmoo/drawbar/tree/master/crates/drawbar-format/tests/fixtures)
is the public example. `tests/corpus` finds files
by content and applies the `.oracle.json` beside one.

CI's `corpus` job reads the repository through the read-only `NORD_CORPUS_DEPLOY_KEY`
secret. Forks cannot receive it, so the job skips them.

## Guide page budgets

Words as `wc -w` counts them, for pages under `docs/src`.

| Page | Words |
|---|---|
| `introduction.md` | 250 |
| `getting-started/install.md` | 400 |
| `getting-started/support.md` | 400 |
| `drawbar/overview.md` | 250 |
| `drawbar/organize.md` | 450 |
| `drawbar/folders.md` | 450 |
| `drawbar/recovery.md` | 550 |
| `drawbar/instrument.md` | 400 |
| `drawbar/sending.md` | 400 |
| `drawbar/editing.md` | 400 |
| `drawbar/setlists.md` | 180 |
| `drawbar/shortcuts.md` | 200 |
| `drawbar/building.md` | 110 |
| `drawbar/samples.md` | 400 |
| `drawbar/pianos.md` | 450 |
| `drawbar/recording.md` | 750 |
| `drawbar/help.md` | 200 |
| `drawbar-cli/overview.md` | 600 |
| `drawbar-cli/instrument.md` | 350 |
| `drawbar-cli/libraries.md` | 450 |
| `privacy.md` | 620 |
| `reference/takes.md` | 2,000 |
| `reference/data-model.md` | 2,500 |
| `reference/building.md` | 700 |
| `reference/testing.md` | 1,000 |
