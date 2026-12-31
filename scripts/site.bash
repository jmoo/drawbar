#!/usr/bin/env bash
# nix-deps: git nix
# Assemble the deployed Pages tree: a released app and its downloads, this checkout's guide.
# `--no-fetch` picks the newest release among the tags already here, for a caller that
# has checked their files.
set -euo pipefail

usage() {
  echo "usage: $0 [--tag <drawbar-v*>] [--no-fetch] [--out <path>]" >&2
  exit 2
}

tag="" fetch=1 out=./result-site
while (($#)); do
  case $1 in
  --tag)
    [[ $# -ge 2 ]] || usage
    tag=$2
    shift
    ;;
  --no-fetch) fetch=0 ;;
  --out)
    [[ $# -ge 2 ]] || usage
    out=$2
    shift
    ;;
  *) usage ;;
  esac
  shift
done

repo="$(git -C "$(dirname "${BASH_SOURCE[0]}")" rev-parse --show-toplevel)"

if [[ -z $tag ]]; then
  if ((fetch)); then git -C "$repo" fetch --quiet --tags origin; fi
  tag="$(git -C "$repo" tag --list 'drawbar-v*' --sort=-v:refname | head -n1)"
  [[ -n $tag ]] || {
    echo "no drawbar-v* tag to publish; release drawbar before deploying the site" >&2
    exit 1
  }
elif ! git -C "$repo" rev-parse -q --verify "refs/tags/$tag" >/dev/null; then
  echo "$tag is not a tag in $repo" >&2
  exit 1
fi

drawbar_cli_tag="$(git -C "$repo" tag --list 'drawbar-cli-v*' --sort=-v:refname | head -n1)"
[[ -n $drawbar_cli_tag ]] || {
  echo "no drawbar-cli-v* tag to link; release drawbar-cli before deploying the site" >&2
  exit 1
}

# The release before keeps its modules beside the new ones, for pages cached
# before this deploy.
previous="$(git -C "$repo" tag --list 'drawbar-v*' --sort=-v:refname |
  grep -A1 -Fx "$tag" | tail -n +2)"

# The layout lives in the overlay's `site`; the tags supply the apps it wraps,
# each through the nixpkgs and toolchain that release pinned.
# shellcheck disable=SC2016 # `${system}` is Nix's interpolation, not the shell's
expr="$(printf '
  let
    system = builtins.currentSystem;
    here = builtins.getFlake "git+file://%s";
    release = tag: builtins.getFlake "git+file://%s?ref=refs/tags/${tag}";
    app = tag: (release tag).packages.${system}.drawbar-web;
  in
  here.legacyPackages.${system}.drawbarPackages.site.override {
    drawbarCliAssets = "${release "%s"}/scripts/assets.tsv";
    drawbarCliVersion = "%s";
    previous = if "%s" == "" then null else app "%s";
    web = app "%s";
  }' "$repo" "$repo" "$drawbar_cli_tag" "${drawbar_cli_tag#drawbar-cli-v}" "$previous" "$previous" "$tag")"

echo "site: app from $tag (keeping ${previous:-no earlier release}), downloads from $tag and $drawbar_cli_tag, guide from $(git -C "$repo" rev-parse --short HEAD) -> $out"

# `builtins.currentSystem` and an unlocked tag ref both need `--impure`; the
# tag's own flake.lock still pins everything the app is built from.
nix build --impure --print-build-logs --out-link "$out" --expr "$expr"
