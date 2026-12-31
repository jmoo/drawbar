#!/usr/bin/env bash
# nix-deps: cargo git jq
# scripts/bump.bash and the release notes against throwaway workspaces, one per
# scenario.
set -euo pipefail

scripts=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
root=$(mktemp -d)
trap 'rm -rf "$root"' EXIT

fail() {
  echo "$*" >&2
  exit 1
}

# `core` and `app`, both released at 0.1.0, with one `fix(core)` commit on top.
scenario() {
  local dir="$root/$1"
  mkdir -p "$dir/scripts" "$dir/crates/core/src" "$dir/crates/app/src"
  cp "$scripts/bump.bash" "$scripts/lib.bash" "$dir/scripts/"
  cd "$dir"
  git init -q -b master
  git config user.name 'Release test'
  git config user.email 'release-test@example.invalid'
  cat >crates/Cargo.toml <<'EOF'
[workspace]
members = ["core", "app"]
resolver = "2"
EOF
  local crate
  for crate in core app; do
    cat >"crates/$crate/Cargo.toml" <<EOF
[package]
name = "$crate"
version = "0.1.0"
edition = "2021"
EOF
    echo 'pub fn value() -> u8 { 1 }' >"crates/$crate/src/lib.rs"
  done
  cat >>crates/app/Cargo.toml <<'EOF'
[dependencies]
core = { path = "../core", version = "0.1.0" }
EOF
  cargo generate-lockfile --manifest-path crates/Cargo.toml --offline
  git add .
  git commit -qm 'feat: initial release'
  git tag core-v0.1.0
  git tag app-v0.1.0
  echo 'pub fn value() -> u8 { 2 }' >crates/core/src/lib.rs
  git add .
  git commit -qm 'fix(core): return the corrected value'
}

version_is() {
  local crate=$1 expected=$2 actual
  actual=$(awk -F'"' '/^\[/ { in_package = ($0 == "[package]") }
                      in_package && /^version = / { print $2; exit }' "crates/$crate/Cargo.toml")
  [[ $actual == "$expected" ]] || fail "$crate: expected $expected, got $actual"
}

requires() {
  local crate=$1 dependency=$2 expected=$3
  grep -q "^$dependency = .*version = \"$expected\"" "crates/$crate/Cargo.toml" ||
    fail "$crate must require $dependency $expected: $(grep "^$dependency = " "crates/$crate/Cargo.toml")"
}

set_version() {
  sed -i.bak "/^\[package\]/,/^\[/ s/^version = \"[^\"]*\"/version = \"$2\"/" "crates/$1/Cargo.toml"
  rm "crates/$1/Cargo.toml.bak"
}

scenario converges
bash scripts/bump.bash
version_is core 0.1.1
version_is app 0.1.1
requires app core 0.1.1
git diff >first.diff
bash scripts/bump.bash
git diff >second.diff
cmp first.diff second.diff ||
  fail 'repeating an uncommitted catch-up bump changed the release'
git add crates
git commit -qm 'chore(release): prepare versions'
bash scripts/bump.bash
git diff --exit-code -- crates

echo 'pub fn extra() {}' >>crates/core/src/lib.rs
git add crates
git commit -qm 'feat(core): expose another operation'
bash scripts/bump.bash
version_is core 0.2.0
version_is app 0.1.1
requires app core 0.2.0
git add crates
git commit -qm 'chore(release): prepare the larger release'
bash scripts/bump.bash
git diff --exit-code -- crates

# A dependency bumped by hand still owes its dependents a release, and the
# requirement recorded against it is the version the manifest now holds.
scenario hand_edited_dependency
set_version core 0.1.1
git add crates
git commit -qm 'chore: set the version by hand'
bash scripts/bump.bash
version_is core 0.1.1
version_is app 0.1.1
requires app core 0.1.1

# The PR title says what the branch adds; it must not bump a second time over a
# release already waiting on the base branch.
scenario title_does_not_double_count
bash scripts/bump.bash
git add crates
git commit -qm 'chore(release): prepare versions'
echo 'pub fn extra() {}' >>crates/core/src/lib.rs
git add crates
git commit -qm 'feat(core): expose another operation'
bash scripts/bump.bash
version_is core 0.2.0
git add crates
git commit -qm 'chore(release): prepare the pending release'
git checkout -q -b pr
echo 'pub fn more() {}' >>crates/core/src/lib.rs
git add crates
git commit -qm 'wip: another operation'
bash scripts/bump.bash --title 'feat(core): expose one more operation' --base master
version_is core 0.2.0
version_is app 0.1.1
git diff --exit-code -- crates
bash scripts/bump.bash
version_is core 0.2.0
version_is app 0.1.1

# A squashed PR is breaking when its title, its body or any commit on the branch is,
# and then for every crate it touches.
branch_with() {
  scenario "$1"
  git checkout -q -b pr
  echo 'pub fn value() -> u16 { 3 }' >crates/core/src/lib.rs
  git add crates
  git commit -qm 'fix(core): widen the value' ${2:+-m "$2"}
  echo '// uses the value' >>crates/app/src/lib.rs
  git add crates
  git commit -qm 'fix(app): read the value'
}
warns() { grep -q "add a 'BREAKING CHANGE:' line to the PR description" warnings.txt; }
branch_with breaking_commit_footer 'BREAKING CHANGE: value is wider.'
bash scripts/bump.bash --title 'fix: widen the value' --base master 2>warnings.txt
warns || fail "a marker the squash commit drops must be reported: $(cat warnings.txt)"
version_is core 0.2.0
version_is app 0.2.0
branch_with breaking_body_footer
bash scripts/bump.bash --title 'fix: widen the value' --base master \
  --body $'Widens the value.\r\n\r\nBREAKING CHANGE: value is wider.\r\n' 2>warnings.txt
if warns; then fail 'the PR description already carries the marker'; fi
version_is core 0.2.0
version_is app 0.2.0
branch_with no_breaking_footer
bash scripts/bump.bash --title 'fix: widen the value' --base master --body 'Not a BREAKING CHANGE: footer.'
version_is core 0.1.1
version_is app 0.1.1

# A version raised past what the commits call for is a deliberate claim.
scenario a_manual_version_is_preserved
set_version core 0.9.0
git add crates
git commit -qm 'chore: claim a larger version'
bash scripts/bump.bash
version_is core 0.9.0
version_is app 0.1.1
requires app core 0.9.0

# A publishable crate that depends by path on one never published is refused by
# name, never left out of the release; a dev-dependency on one blocks nothing.
scenario unpublished_path_dependency
mkdir -p crates/private/src
cat >crates/private/Cargo.toml <<'EOF'
[package]
name = "private"
version = "0.1.0"
edition = "2021"
publish = false
EOF
touch crates/private/src/lib.rs
sed -i.bak 's/members = \["core", "app"\]/members = ["core", "app", "private"]/' crates/Cargo.toml
rm crates/Cargo.toml.bak
# Cargo drops a dev-dependency without a version when it publishes.
cat >>crates/core/Cargo.toml <<'EOF'
[dev-dependencies]
private = { path = "../private" }
EOF
bash scripts/bump.bash
version_is core 0.1.1
echo 'private = { path = "../private" }' >>crates/app/Cargo.toml
if bash scripts/bump.bash 2>refused.txt; then
  fail 'bump.bash went on without a crate it cannot place'
fi
grep -q 'app depends by path on private, which is never published' refused.txt ||
  fail "the refusal must name app and private: $(cat refused.txt)"

# A release note replaces the description, `none` leaves out a commit that breaks
# nothing, a wrapped note keeps every line, and a breaking item leads its section.
scenario release_notes
change() {
  echo "// $1" >>crates/app/src/lib.rs
  git add crates
  git commit -q --cleanup=verbatim -m "$1" ${2:+-m "$2"}
}
change 'fix(app): return the corrected value' $'Some detail.\r\nRelease-note: Values read correctly again.\r'
change 'refactor(app): tidy the internals' 'Release-note: none'
change 'fix(app): wrap a note' $'Release-note: An earlier note\nloses to the last.\n\nRelease-note: A long note\r\nkeeps every\r\n  line of it.\r\n\r\nMore detail.'
change 'fix(app): end a note at a trailer' $'Release-note: A trailer ends\na note.\nCo-Authored-By: A <a@example.invalid>'
change 'fix(app): wrap before a crate name' $'Release-note: A crate name such as\ndrawbar-cli: does not end a note.'
change 'fix(app): end a note at a breaking change' $'Release-note: So does\na footer.\nBREAKING CHANGE: the API moved.'
change 'chore(app): leave out a commit' $'Release-note: none\nCloses #1'
change 'refactor(app)!: rename the public API' 'Release-note: none'
change 'feat(app)!: replace the layout'
change 'chore: format'
written=$(source scripts/lib.bash && commits_for app app-v0.1.0 | notes app-v0.1.1 app-v0.1.0)
expected='### Features
- ⚠️ **app:** replace the layout

### Bug fixes
- ⚠️ **app:** So does a footer.
- **app:** A crate name such as drawbar-cli: does not end a note.
- **app:** A trailer ends a note.
- **app:** A long note keeps every line of it.
- **app:** Values read correctly again.

### Other changes
- ⚠️ **app:** rename the public API
- format'
[[ $written == "$expected" ]] || fail "release notes:"$'\n'"$written"$'\n'"expected:"$'\n'"$expected"

echo 'ok: bumps converge, catch up hand edits, propagate dependency requirements, refuse an unplaceable crate, and write release notes'
