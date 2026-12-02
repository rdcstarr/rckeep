#!/usr/bin/env bash
# Checks that macOS asks before a file that carries the app's mark runs: a Terminal settings file that runs a command when
# it is opened, as a stranger can put one in an archive. The same file without the mark runs first, so that a runner on which
# nothing would have run anyway is not taken for a pass.
# Usage: app/scripts/mac-checks/marked.sh   (after the window flows)
set -euo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
# shellcheck source=lib.sh
source "$HERE/lib.sh"

work=$(mktemp -d "$MC_WORK/marked.XXXXXX")

# Writes the settings file $1, which creates the file $2 when it is opened.
settings_file() {
	cat >"$1" <<-EOF
		<?xml version="1.0" encoding="UTF-8"?>
		<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
		<plist version="1.0"><dict>
		<key>CommandString</key><string>touch '$2'</string>
		<key>RunCommandAsShell</key><true/>
		<key>name</key><string>rckeep-check</string>
		<key>type</key><string>Window Settings</string>
		</dict></plist>
	EOF
}

# Opens $1 and succeeds when the file $2 is there within $3 seconds.
runs() {
	local waited=0
	run_limited 20 open "$1" || true
	while [ ! -e "$2" ] && [ "$waited" -lt "$3" ]; do
		sleep 1
		waited=$((waited + 1))
	done
	[ -e "$2" ]
}

settings_file "$work/plain.terminal" "$work/plain-ran"
settings_file "$work/marked.terminal" "$work/marked-ran"
xattr -w com.apple.quarantine "$(printf '0081;%08x;Rckeep;' "$(date +%s)")" "$work/marked.terminal"

if ! runs "$work/plain.terminal" "$work/plain-ran" 45; then
	record preview.marked not_seen "a settings file without the mark did not run on this runner either"
elif runs "$work/marked.terminal" "$work/marked-ran" 30; then
	record preview.marked failed "a settings file that carries the app's mark ran when it was opened, with nothing asked"
else
	shot marked
	record preview.marked passed "a settings file that carries the app's mark did not run when it was opened; without the mark it did"
fi

# Whatever asked, and the terminals the files opened, are gone before the next step reads the screen.
killall CoreServicesUIAgent Terminal 2>/dev/null || true
