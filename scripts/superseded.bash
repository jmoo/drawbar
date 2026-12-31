#!/usr/bin/env bash
# nix-deps: gh git
# Print a commit later than HEAD that a successful job already took to a GitHub
# environment, or nothing. A job that skips its deploy because of one succeeds too, so
# any success means the environment holds that commit or a later one.
set -euo pipefail

if (($# != 1)); then
  echo "usage: $0 <environment>" >&2
  exit 2
fi

cd "$(dirname "${BASH_SOURCE[0]}")"
head="$(git rev-parse HEAD)"

# A deployment reads as inactive once a later one succeeds, so its whole history counts.
# shellcheck disable=SC2016 # GraphQL's variables, not the shell's
deployed="$(gh api graphql -f environment="$1" -F owner='{owner}' -F name='{repo}' -f query='
  query($owner: String!, $name: String!, $environment: String!) {
    repository(owner: $owner, name: $name) {
      deployments(environments: [$environment], first: 100, orderBy: {field: CREATED_AT, direction: DESC}) {
        nodes { commitOid statuses(first: 20) { nodes { state } } }
      }
    }
  }' --jq '.data.repository.deployments.nodes[] | select(any(.statuses.nodes[]; .state == "SUCCESS")) | .commitOid')"

for commit in $deployed; do
  if [[ $commit != "$head" ]] && git merge-base --is-ancestor "$head" "$commit"; then
    echo "$1 already holds $commit, later than $head" >&2
    echo "$commit"
    exit 0
  fi
done
