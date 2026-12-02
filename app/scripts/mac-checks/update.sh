#!/usr/bin/env bash
# Updates the installed app through its own button when the release is not the latest: opens the settings, presses
# "Update to <latest>", and waits for the app to come back as the latest, signed and unmarked.
# Usage: app/scripts/mac-checks/update.sh   (after reinstall.sh, TAG in the environment)
set -euo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
# shellcheck source=lib.sh
source "$HERE/lib.sh"
# shellcheck source=gui.sh
source "$HERE/gui.sh"
require_tag

app=$(state_get app)
latest=$(state_get latest)
latest=${latest#v}
installed=$(app_version "$app")

if app_vanished; then
	record update.install failed "the app's process $(state_get app_pid) is gone: it crashed or quit before the update"
	exit 0
fi
if ! version_lt "$installed" "$latest"; then
	record update.install not_seen "$TAG is the latest release or newer, so there is nothing to update to"
	exit 0
fi
if ! ax_allowed; then
	record update.install not_seen "System Events may not drive windows on this runner; the bundle's signature was checked by manifest.signature"
	exit 0
fi

if [ "$(state_get gui_connected)" != yes ]; then
	record update.install not_seen "no storage was connected through the window, so the update button is not on screen"
	exit 0
fi

pid=$(wait_for_app 30 "$app")
if [ -z "$pid" ]; then
	open "$app"
	pid=$(wait_for_app 30 "$app")
fi
wait_for_window 30 || true

status=0
{
	wait_for 'Settings' 90 &&
		open_settings App &&
		wait_for "Update to $latest" 90 &&
		shot update-offered &&
		press "Update to $latest"
} || status=$?
if [ "$status" -eq 3 ]; then
	record update.install not_seen "macOS refused to let the script drive windows"
	exit 0
elif [ "$status" -ne 0 ]; then
	record update.install failed "the update button for $latest could not be pressed: ${DETAIL:-no detail}"
	exit 0
fi

ticks=0
while [ "$ticks" -lt 150 ]; do
	sleep 2
	ticks=$((ticks + 1))
	now=$(app_pid "$app")
	if [ "$(app_version "$app")" = "$latest" ] && [ -n "$now" ] && [ "$now" != "$pid" ]; then
		record update.install passed "$installed became $latest and the app restarted as process $now"
		shot updated
		if codesign --verify --deep "$app" 2>/dev/null; then
			record update.result passed "the updated app's signature is valid"
		else
			record update.result failed "the updated app's signature is not valid"
		fi
		if xattr -lr "$app" 2>/dev/null | grep -q 'com.apple.quarantine'; then
			record update.unmarked failed "the updated app carries com.apple.quarantine"
		else
			record update.unmarked passed "the updated app carries no quarantine mark"
		fi
		# macOS asks for the Keychain when the code that reads it changed, and only a person can answer that.
		sleep 20
		shot updated-after-20s
		if wait_for 'Settings' 60; then
			shot updated-library
			record update.opens passed "the updated app opened on its library with the storage it had"
		elif pgrep -x SecurityAgent >/dev/null 2>&1; then
			shot updated-keychain
			record update.opens not_seen "macOS asks for the Keychain (SecurityAgent is running), which a script may not answer"
		else
			shot updated-stuck
			record update.opens failed "the updated app shows neither its library nor a Keychain question: ${DETAIL:-no detail}"
		fi
		exit 0
	fi
done
shot update-timeout
record update.install failed "after 5 minutes the app is $(app_version "$app") and was not restarted into $latest"
