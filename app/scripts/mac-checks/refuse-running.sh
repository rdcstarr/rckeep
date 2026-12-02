#!/usr/bin/env bash
# Runs the release's install.sh while the app runs and checks that it refuses and changes nothing: the same bundle, the
# same process, no work folder left in Applications.
# Usage: app/scripts/mac-checks/refuse-running.sh   (after launch.sh)
set -euo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
# shellcheck source=lib.sh
source "$HERE/lib.sh"
require_tag

app=$(state_get app)
pid=$(app_pid "$app")

# The fingerprint covers every file of the bundle, so an app swapped for an identical copy would also pass.
fingerprint() {
	(cd "$app" && find . -type f -exec shasum -a 256 {} + | sort | shasum -a 256)
}
before=$(fingerprint)
inode=$(stat -f %i "$app")

status=0
bash <"$MC_WORK/release/install.sh" >"$MC_OUT/refuse-running.log" 2>&1 || status=$?
if [ "$status" -ne 0 ] && grep -q 'is running' "$MC_OUT/refuse-running.log"; then
	record install.refuses-running passed "exit $status: $(tail -n 1 "$MC_OUT/refuse-running.log")"
else
	record install.refuses-running failed "install.sh exited $status over a running app: $(tail -n 2 "$MC_OUT/refuse-running.log")"
fi

if [ -n "$pid" ] && [ "$(fingerprint)" = "$before" ] && [ "$(stat -f %i "$app")" = "$inode" ] && [ "$(app_pid "$app")" = "$pid" ]; then
	record install.refuses-running-untouched passed "same bundle, same folder (inode $inode), same process $pid"
else
	record install.refuses-running-untouched failed "the app was not running, or its bundle, its folder or its process changed"
fi
if find /Applications -maxdepth 1 -name '.rckeep-install*' | grep -q .; then
	record install.refuses-running-clean failed "a work folder was left in Applications"
else
	record install.refuses-running-clean passed "no work folder left in Applications"
fi
