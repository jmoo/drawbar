# Releases

A crate's version lives only in its `Cargo.toml`. Merging a raised version to `master`
releases the crate. Every release script accepts `--dry-run` and can be run again safely.

## Raise versions

`scripts/bump.bash` raises each crate to what the commits touching it since its last
release tag call for:

- breaking: major, or minor for a 0.x crate
- `feat`: minor
- `fix`, `perf` or `revert`: patch
- a dependency with an unpublished release: at least a patch

A manifest already at or past that version is left alone.

- On a pull request, add the `bump` label. It commits the versions to the branch, counting
  the PR's title and description, and runs again on each push and edit.
- For a fork, run `scripts/bump.bash --title <title> --body <description>` locally.
- To catch up, run `scripts/bump.bash` on `master`.

## What a push to `master` does

1. After `check` and `build` pass, `scripts/release.bash` publishes each crate whose
   version has no `<crate>-v<version>` tag, then creates the tag and the GitHub release.
   It publishes nothing if a version understates its commits; run `scripts/bump.bash`.
2. `scripts/assets.bash` attaches the files `scripts/assets.tsv` lists, built from the
   tag's own flake.
3. The site deploys: the guide from `master`, the app from the newest `drawbar-v*` tag. A
   docs change goes live without a release.

## When something fails

- **The site did not deploy.** It waits for missing files the newest releases can build:
  rerun the run's failed jobs. A run older than the commit already deployed skips it.
- **A release lacks a file.** `scripts/assets.bash --missing` lists what is left, and
  `scripts/assets.bash --tag <crate>-v<version>` attaches it, from a host of the system the
  table names. It needs no crates.io credentials.
- **A download link leads nowhere.** Its package is newer than the crate's last release;
  the next release fixes it.

## A new crate

Trusted Publishing cannot publish a crate for the first time. Run `cargo publish` once
locally.
