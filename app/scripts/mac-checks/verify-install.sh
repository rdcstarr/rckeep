#!/usr/bin/env bash
# Checks the installed app without opening it: no quarantine mark anywhere in it, a valid signature, the identifier and
# version of the release, a universal rclone sidecar that runs, one app and no leftovers in Applications, and the
# updater's public key inside the binary.
# Usage: app/scripts/mac-checks/verify-install.sh   (after install-release.sh)
set -euo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
# shellcheck source=lib.sh
source "$HERE/lib.sh"
require_tag

app=$(state_get app)
version=${TAG#v}

marked=$(xattr -lr "$app" 2>/dev/null | grep -c 'com.apple.quarantine' || true)
if [ "$marked" -eq 0 ]; then
	record install.quarantine passed "no file of $app carries com.apple.quarantine"
else
	record install.quarantine failed "$marked entries of $app carry com.apple.quarantine"
fi

if signature=$(codesign --verify --deep --verbose=2 "$app" 2>&1); then
	record install.codesign passed "codesign --verify --deep accepts $app: $(codesign -dv "$app" 2>&1 | grep -E '^(Signature|Identifier)' | tr '\n' ' ')"
else
	record install.codesign failed "codesign --verify refused $app: $signature"
fi

fact gatekeeper_assessment "$(spctl --assess --type execute --verbose=2 "$app" 2>&1 | tr '\n' ' ' || true)"

identifier=$(defaults read "$app/Contents/Info" CFBundleIdentifier)
installed=$(app_version "$app")
if [ "$identifier" = "$APP_ID" ] && [ "$installed" = "$version" ]; then
	record install.identity passed "$identifier $installed"
else
	record install.identity failed "found $identifier $installed, expected $APP_ID $version"
fi

sidecar="$app/Contents/MacOS/rclone"
if [ -x "$sidecar" ] && sidecar_version=$("$sidecar" version 2>&1 | head -n 1); then
	status=0
	architectures=$(lipo -archs "$sidecar" 2>&1) || status=$?
	if [ "$status" -eq 0 ] && [[ " $architectures " == *' arm64 '* ]] && [[ " $architectures " == *' x86_64 '* ]]; then
		record install.sidecar passed "$sidecar runs ($sidecar_version), architectures: $architectures"
	else
		record install.sidecar failed "$sidecar is not a universal binary (arm64 and x86_64): $architectures"
	fi
else
	record install.sidecar failed "$sidecar is missing or does not run"
fi

left=$(find /Applications -maxdepth 1 \( -iname 'rckeep*' -o -iname '.rckeep-install*' \) | sort | tr '\n' ' ')
if [ "$left" = "/Applications/Rckeep.app " ]; then
	record install.single passed "Applications holds one app, Rckeep.app, and no leftover"
else
	record install.single failed "Applications holds: $left"
fi

executable=$(defaults read "$app/Contents/Info" CFBundleExecutable)
pubkey=$(jq -r '.plugins.updater.pubkey' "$HERE/../../src-tauri/tauri.conf.json")
if grep -aqF "$pubkey" "$app/Contents/MacOS/$executable"; then
	record install.updater-key passed "the public key of tauri.conf.json is inside $executable"
else
	record install.updater-key failed "the key of tauri.conf.json is not inside $executable"
fi
