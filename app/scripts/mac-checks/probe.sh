#!/usr/bin/env bash
# Records what this runner is and what it lets a script do: the system, Gatekeeper, System Events and screenshots.
# Whether System Events may drive windows decides if the window steps run or are listed as not seen.
# Usage: app/scripts/mac-checks/probe.sh   (TAG in the environment)
set -euo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
# shellcheck source=lib.sh
source "$HERE/lib.sh"
require_tag

fact tag "$TAG"
fact system "macOS $(sw_vers -productVersion) ($(sw_vers -buildVersion)), $(uname -m)"
fact gatekeeper "$(spctl --status 2>&1 || true)"

# Reading a menu bar needs the accessibility permission, which is what driving windows needs too. A permission
# dialog nobody answers would hang the call, so it is cut off.
status=0
run_limited 30 osascript -e 'tell application "System Events" to tell process "Finder" to get name of every menu bar item of menu bar 1' || status=$?
if [ "$status" -eq 0 ]; then
	state_set ax allowed
	fact system_events "allowed"
else
	state_set ax refused
	if [ "$status" -eq 124 ]; then
		fact system_events "refused: no answer within 30 s"
	else
		fact system_events "refused: $(tr '\n' ' ' <"$LIMITED_ERR" | cut -c1-200)"
	fi
fi

shot probe
if [ -s "$MC_OUT/shots/01-probe.png" ]; then
	fact screenshots "taken"
else
	fact screenshots "not available on this runner"
fi
