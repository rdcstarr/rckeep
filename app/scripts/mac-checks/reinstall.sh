#!/usr/bin/env bash
# Quits the app and runs the release's install.sh over it, checking that what the app kept is still there: a file in
# its data folder and, when drive.sh connected a storage, the library instead of a request for a storage.
# Usage: app/scripts/mac-checks/reinstall.sh   (after drive.sh, TAG in the environment)
set -euo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
# shellcheck source=lib.sh
source "$HERE/lib.sh"
# shellcheck source=gui.sh
source "$HERE/gui.sh"
require_tag

# drive.sh leaves the app running; a process that is gone crashed, and that is a failure, not a step that was not seen.
if app_vanished; then
	record install.app-survived-the-flows failed "the app's process $(state_get app_pid) is gone: it crashed or quit during the window flows"
fi

app=$(state_get app)
data="$HOME/Library/Application Support/$APP_ID"
mkdir -p "$data"
echo "kept" >"$data/mc-sentinel"

# Prints what is left of Rckeep in Applications.
leftovers() {
	find /Applications -maxdepth 1 \( -iname 'rckeep*' -o -iname '.rckeep-install*' \) | sort | tr '\n' ' '
}

stop_app "$app"
inode=$(stat -f %i "$app")
status=0
bash <"$MC_WORK/release/install.sh" >"$MC_OUT/reinstall.log" 2>&1 || status=$?
if [ "$status" -eq 0 ] && [ "$(leftovers)" = "/Applications/Rckeep.app " ] && [ "$(stat -f %i "$app")" != "$inode" ]; then
	record install.reinstall passed "install.sh exited 0, replaced the app's folder and left only Rckeep.app"
else
	record install.reinstall failed "install.sh exited $status; Applications holds: $(leftovers); the folder's inode was $inode and is $(stat -f %i "$app" 2>&1)"
fi
if [ "$(cat "$data/mc-sentinel" 2>/dev/null)" = kept ]; then
	record install.reinstall-keeps-data passed "the app's data folder is as it was"
else
	record install.reinstall-keeps-data failed "the sentinel file in $data is gone or changed"
fi

pid=$(wait_for_app 30 "$app")
state_set app_pid "$pid"
if [ -z "$pid" ]; then
	record install.reinstall-keeps-storage failed "install.sh did not leave the app running"
elif [ "$(state_get gui_connected)" != yes ]; then
	record install.reinstall-keeps-storage not_seen "no storage was connected through the window, so there is none to keep"
else
	if wait_for 'Settings' 90; then
		record install.reinstall-keeps-storage passed "the app opened on its library with the storage it had"
	elif is_shown 'S3 address' || is_shown 'Sign in to Rckeep'; then
		record install.reinstall-keeps-storage failed "the app asked for a storage again"
	elif is_shown 'Opening' contains; then
		record install.reinstall-keeps-storage not_seen "the app stayed on its loading screen, which a Keychain prompt would cause"
	else
		record install.reinstall-keeps-storage not_seen "$DETAIL"
	fi
	shot reinstalled
fi
