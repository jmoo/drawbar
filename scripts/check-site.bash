#!/usr/bin/env bash
# nix-deps: git
# Which releases scripts/site.bash publishes, against a throwaway repository, with `nix`
# replaced by a stand-in that records the expression it was asked to build.
set -euo pipefail

scripts=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
root=$(mktemp -d)
trap 'rm -rf "$root"' EXIT

fail() {
  echo "$*" >&2
  exit 1
}

mkdir -p "$root/bin" "$root/origin/scripts"
export EXPR="$root/expr" PATH="$root/bin:$PATH"
# The build sandbox has no /usr/bin/env, so the stand-in names this bash.
cat >"$root/bin/nix" <<EOF2
#!$BASH
printf '%s' "\${!#}" >"\$EXPR"
EOF2
chmod +x "$root/bin/nix"

cp "$scripts/site.bash" "$root/origin/scripts/"
cd "$root/origin"
git init -q -b master
git config user.name 'Release test'
git config user.email 'release-test@example.invalid'
git add .
git commit -qm 'feat: initial release'
git tag drawbar-v0.1.0
git tag drawbar-cli-v0.1.0
git clone -q "$root/origin" "$root/checkout"

# Released by another run after this checkout's tags were read.
git tag drawbar-v0.2.0
git tag drawbar-cli-v0.2.0
cd "$root/checkout"

publishes() {
  grep -qF "web = app \"drawbar-v$1\"" "$EXPR" || fail "expected drawbar $1: $(cat "$EXPR")"
  grep -qF "drawbarCliVersion = \"$1\"" "$EXPR" || fail "expected drawbar-cli $1: $(cat "$EXPR")"
}

bash scripts/site.bash --no-fetch >/dev/null
publishes 0.1.0
bash scripts/site.bash >/dev/null
publishes 0.2.0

echo 'ok: the site publishes the newest release, and with --no-fetch only one already tagged here'
