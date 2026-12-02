#!/usr/bin/env bash
# Checks that macOS leaves the socket the app reaches its rclone by where it is, however long the app stays open: what empties
# the temp folder of what nobody used for three days is run over a socket, in a folder like the app's, that looks years old. A
# plain file as old has to go, so that a runner on which nothing was emptied is not taken for a pass.
# Usage: app/scripts/mac-checks/socket.sh
set -euo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
# shellcheck source=lib.sh
source "$HERE/lib.sh"

temp=$(getconf DARWIN_USER_TEMP_DIR)
folder=$(mktemp -d "${temp%/}/rckeep-rc-XXXXXX")
control=$(mktemp "${temp%/}/mc-control-XXXXXX")
python3 -c 'import socket, sys; socket.socket(socket.AF_UNIX).bind(sys.argv[1])' "$folder/rc"
touch -t 202001010000 "$control" "$folder/rc" "$folder"

status=0
run_limited 120 sudo -n env CLEAN_FILES_OLDER_THAN_DAYS=3 /usr/libexec/dirhelper -cleanTemporaryItems || status=$?
wait_while 30 test -e "$control"

if [ -e "$control" ]; then
	record engine.socket not_seen "macOS did not empty the temp folder of an old file on this runner (dirhelper ended with $status)"
elif [ -S "$folder/rc" ]; then
	record engine.socket passed "macOS emptied the temp folder of an old file and left a socket as old, and its folder"
else
	record engine.socket failed "macOS empties the temp folder of old sockets: an app that stays open loses its rclone"
fi
rm -rf "$folder" "$control"
