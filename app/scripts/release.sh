#!/usr/bin/env bash
# Publishes a new Rckeep version: bumps it everywhere, commits, tags and pushes.
# The v* tag makes .github/workflows/release.yml build, sign and publish the GitHub Release
# that installed apps update from.
# Usage: app/scripts/release.sh 0.2.1   (works from any directory of the repository)
set -euo pipefail

VERSION="${1:?usage: app/scripts/release.sh <version, e.g. 0.2.1>}"
if ! [[ "$VERSION" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]]; then
	echo "version must look like 1.2.3" >&2
	exit 1
fi

for tool in git npm cargo; do
	command -v "$tool" >/dev/null || { echo "$tool is not on PATH" >&2; exit 1; }
done

APP="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
ROOT="$(git -C "$APP" rev-parse --show-toplevel)"
cd "$ROOT"

if [ -n "$(git status --porcelain)" ]; then
	echo "commit or stash your changes first" >&2
	exit 1
fi
if [ "$(git branch --show-current)" != "main" ]; then
	echo "releases are cut from main" >&2
	exit 1
fi
git fetch -q origin main --tags
if [ "$(git rev-parse HEAD)" != "$(git rev-parse origin/main)" ]; then
	echo "main is not in sync with origin/main; pull or push first" >&2
	exit 1
fi
if git rev-parse -q --verify "refs/tags/v$VERSION" >/dev/null ||
	[ -n "$(git ls-remote --tags origin "refs/tags/v$VERSION")" ]; then
	echo "v$VERSION already exists" >&2
	exit 1
fi

# The three places a Tauri app carries its version; the updater compares against tauri.conf.json.
(cd "$APP" && npm version "$VERSION" --no-git-tag-version >/dev/null)
# GNU sed: the release is cut from the Linux workstation.
sed -i -E "0,/^version = \".*\"/s//version = \"$VERSION\"/" "$APP/src-tauri/Cargo.toml"
sed -i -E "s/^(  \"version\": )\"[^\"]*\"/\1\"$VERSION\"/" "$APP/src-tauri/tauri.conf.json"
# Refreshes Cargo.lock's own entry for the new version without touching dependencies.
(cd "$APP/src-tauri" && cargo metadata --format-version 1 >/dev/null)

git add app/package.json app/package-lock.json app/src-tauri/Cargo.toml app/src-tauri/Cargo.lock app/src-tauri/tauri.conf.json
git commit -q -m "Release v$VERSION"
git tag "v$VERSION"
# Atomic, so the tag (which publishes to every installed app) never lands without its commit.
git push -q --atomic origin main "v$VERSION"
echo "pushed v$VERSION; the release appears at https://github.com/rdcstarr/rckeep/releases when the build ends"
