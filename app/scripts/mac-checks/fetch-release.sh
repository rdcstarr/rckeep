#!/usr/bin/env bash
# Downloads the release under test: its app bundle, latest.json and install.sh; and finds out which release is the
# latest, which decides whether the update can be checked.
# Usage: app/scripts/mac-checks/fetch-release.sh   (TAG, GITHUB_REPOSITORY and GH_TOKEN in the environment)
set -euo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
# shellcheck source=lib.sh
source "$HERE/lib.sh"
require_tag

release="$MC_WORK/release"
mkdir -p "$release"
assets=$(gh release view "$TAG" --repo "$GITHUB_REPOSITORY" --json assets --jq '.assets[].name')
bundle=$(printf '%s\n' "$assets" | grep -E '\.app\.tar\.gz$' | head -n 1 || true)
if [ -z "$bundle" ] || ! printf '%s\n' "$assets" | grep -qx 'latest.json'; then
	record release.assets failed "$TAG does not carry an app bundle and latest.json: $(printf '%s' "$assets" | tr '\n' ' ')"
	exit 1
fi

if ! printf '%s\n' "$assets" | grep -qx 'install.sh'; then
	record release.installer failed "$TAG should carry install.sh and does not"
	exit 1
fi
gh release download "$TAG" --repo "$GITHUB_REPOSITORY" --dir "$release" --clobber \
	--pattern "$bundle" --pattern latest.json --pattern install.sh
state_set bundle "$bundle"
state_set latest "$(gh api "repos/$GITHUB_REPOSITORY/releases/latest" --jq .tag_name)"

fact release_assets "$(printf '%s' "$assets" | tr '\n' ' ')"
fact latest_release "$(state_get latest)"
record release.assets passed "$bundle, latest.json, install.sh"
