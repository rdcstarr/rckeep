#!/usr/bin/env bash
# Opens the installed app, checks it stays up for 30 seconds, and records what macOS makes of it: its process, its
# Dock policy (a regular app while its window shows, task 14.1) and a first screenshot.
# Usage: app/scripts/mac-checks/launch.sh   (after verify-install.sh)
set -euo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
# shellcheck source=lib.sh
source "$HERE/lib.sh"
require_tag

app=$(state_get app)
pid=$(app_pid "$app")
if [ -z "$pid" ]; then
	open "$app"
fi
pid=$(wait_for_app 30 "$app")
if [ -z "$pid" ]; then
	record launch.process failed "no process of $app within 30 s of opening it"
	exit 1
fi
state_set app_pid "$pid"
record launch.process passed "running as process $pid"

stayed=0
while [ "$stayed" -lt 30 ]; do
	sleep 2
	stayed=$((stayed + 2))
	if ! kill -0 "$pid" 2>/dev/null; then
		shot exited
		record launch.stays-up failed "the process exited after $stayed s"
		exit 1
	fi
done
record launch.stays-up passed "still running as process $pid after 30 s"
shot launched

policy=$(app_policy)
if [ "$policy" = Foreground ]; then
	record beta.14.1.dock-while-shown passed "a regular (Foreground) app while its window opens"
elif [ -z "$policy" ]; then
	record beta.14.1.dock-while-shown not_seen "lsappinfo does not list the app on this runner"
else
	record beta.14.1.dock-while-shown failed "the app is $policy right after launch"
fi
