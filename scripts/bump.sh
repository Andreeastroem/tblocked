#!/usr/bin/env bash
# Bump the workspace version and open a release PR. Merging it releases: .github/workflows/
# release.yml tags v<version> at the merge and publishes the bundle.
#
#   scripts/bump.sh 0.1.2          branch bump-v0.1.2 from origin/main, set the version in
#                                  Cargo.toml + Cargo.lock, commit, push, open the PR
#   scripts/bump.sh 0.2.0-rc1      same; a suffix publishes as a pre-release
#   scripts/bump.sh 0.1.2 --local  only branch + commit; no push, no PR
#   scripts/bump.sh --current      print the current version (used by release.yml)
set -euo pipefail
cd "$(dirname "$0")/.."

current() { sed -n '/^\[workspace\.package\]/,/^\[/s/^version *= *"\(.*\)"/\1/p' Cargo.toml | head -1; }

[ "${1:-}" = --current ] && { current; exit 0; }

new="${1:-}"; local_only=0
[ "${2:-}" = --local ] && local_only=1
if ! [[ "$new" =~ ^[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.]+)?$ ]]; then
  echo "usage: scripts/bump.sh <major.minor.patch[-suffix]> [--local] | --current" >&2; exit 2
fi
command -v cargo >/dev/null || . "$HOME/.cargo/env" 2>/dev/null || true

[ -z "$(git status --porcelain --untracked-files=no)" ] || { echo "commit or stash your changes first" >&2; exit 1; }
git fetch -q origin main --tags
git rev-parse -q --verify "refs/tags/v$new" >/dev/null && { echo "tag v$new already exists" >&2; exit 1; }

old=$(git show origin/main:Cargo.toml | sed -n '/^\[workspace\.package\]/,/^\[/s/^version *= *"\(.*\)"/\1/p' | head -1)
[ "$old" != "$new" ] || { echo "main is already at $new" >&2; exit 1; }

branch="bump-v$new"
git switch -q --no-track -c "$branch" origin/main
sed -i '' '/^\[workspace\.package\]/,/^\[/s/^version *= *".*"/version = "'"$new"'"/' Cargo.toml
[ "$(current)" = "$new" ] || { echo "failed to set the version in Cargo.toml" >&2; exit 1; }
cargo update --workspace -q   # rewrites only the workspace crates' versions in Cargo.lock
git add Cargo.toml Cargo.lock
git commit -q -m "Bump version to $new" -m "Merging this releases v$new (release.yml tags and publishes it)."
echo "committed $old -> $new on $branch"

[ "$local_only" = 1 ] && exit 0
git push -q -u origin "$branch"
gh pr create --base main --head "$branch" --title "Release v$new" \
  --body "Bumps the workspace version $old → $new. Merging this tags \`v$new\` and publishes the release (\`.github/workflows/release.yml\`)."
