#!/usr/bin/env bash
# nix-deps: cargo jq
# Run from crates/, including in a Nix build whose source is the workspace.
set -euo pipefail

# The Nix build supplies the list its dependency build used.
features=${DRAWBAR_TEST_FEATURES-$(cargo metadata --locked --no-deps --format-version 1 | jq -r '
  [.packages[] | .name as $crate | .metadata.nix.testFeatures[]? | "\($crate)/\(.)"]
  | sort | join(",")')}
cargo test --locked --workspace --profile release-tests --features "$features"
# drawbar's library again on a folder that renames no folder, as a browser's, and on one
# that renames nothing, as a folder picked in Brave.
for folder in browser copying; do
  DRAWBAR_TEST_FOLDER=$folder cargo test --locked --workspace --profile release-tests \
    --features "$features" --lib -- store:: app::
done
bin=$(cargo build --locked --workspace --profile release-tests --features "$features" --bin drawbar-cli \
  --message-format json | jq -r 'select(.reason == "compiler-artifact" and .target.name == "drawbar-cli")
  | .executable // empty')
if command -v cygpath >/dev/null; then bin=$(cygpath -u "$bin"); fi
bash drawbar-cli/checks/check.sh "$bin"
