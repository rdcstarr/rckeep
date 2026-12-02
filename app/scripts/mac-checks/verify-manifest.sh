#!/usr/bin/env bash
# Checks the release's latest.json as an installed app would: its version and bundle addresses, and the signature over
# the bundle, verified with the public key in tauri.conf.json. Tauri keys and signatures are base64 of minisign files.
# A tampered copy of the bundle must fail the same check, or the check proves nothing.
# Usage: app/scripts/mac-checks/verify-manifest.sh   (after fetch-release.sh)
set -euo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
# shellcheck source=lib.sh
source "$HERE/lib.sh"
require_tag

release="$MC_WORK/release"
bundle=$(state_get bundle)
manifest="$release/latest.json"
conf="$HERE/../../src-tauri/tauri.conf.json"
version=${TAG#v}

if [ "$(jq -r .version "$manifest")" = "$version" ]; then
	record manifest.version passed "latest.json says $version"
else
	record manifest.version failed "latest.json says $(jq -r .version "$manifest"), the release is $version"
fi

expected="https://github.com/$GITHUB_REPOSITORY/releases/download/$TAG/$bundle"
wrong=$(jq -r --arg url "$expected" '.platforms | to_entries[] | select(.value.url != $url) | .key' "$manifest" | tr '\n' ' ')
platforms=$(jq -r '.platforms | length' "$manifest")
distinct=$(jq -r '[.platforms[].signature] | unique | length' "$manifest")
if [ -z "$wrong" ] && [ "$platforms" -ge 1 ] && [ "$distinct" -eq 1 ]; then
	record manifest.urls passed "$platforms platforms, all pointing at $bundle with one signature"
else
	record manifest.urls failed "platforms with another address: ${wrong:-none}; distinct signatures: $distinct"
fi

if ! command -v minisign >/dev/null 2>&1; then
	HOMEBREW_NO_AUTO_UPDATE=1 HOMEBREW_NO_INSTALL_CLEANUP=1 brew install minisign >/dev/null 2>&1 || true
fi
if ! command -v minisign >/dev/null 2>&1; then
	record manifest.signature not_seen "minisign could not be installed on this runner"
	exit 0
fi

jq -r '.plugins.updater.pubkey' "$conf" | openssl base64 -d -A >"$MC_WORK/updater.pub"
jq -r '[.platforms[].signature][0]' "$manifest" | openssl base64 -d -A >"$MC_WORK/bundle.minisig"
if verified=$(minisign -V -p "$MC_WORK/updater.pub" -x "$MC_WORK/bundle.minisig" -m "$release/$bundle" 2>&1); then
	record manifest.signature passed "verified with the key of tauri.conf.json: $(printf '%s' "$verified" | tr '\n' ' ')"
else
	record manifest.signature failed "minisign refused the bundle: $verified"
fi

cp "$release/$bundle" "$MC_WORK/tampered.tar.gz"
printf 'x' >>"$MC_WORK/tampered.tar.gz"
if minisign -V -p "$MC_WORK/updater.pub" -x "$MC_WORK/bundle.minisig" -m "$MC_WORK/tampered.tar.gz" >/dev/null 2>&1; then
	record manifest.signature-control failed "a bundle with one byte added still verified, so the check cannot fail"
else
	record manifest.signature-control passed "a bundle with one byte added is refused"
fi
