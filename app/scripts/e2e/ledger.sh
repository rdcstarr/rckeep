#!/usr/bin/env bash
# Prints the path of the ledger of one part of a run, made private and empty: the file that names every address whose account
# is not deleted yet. It is named by the service's host, the run id and the part, lives in a folder only this user can enter, and
# is never given to a container. Refuses a ledger that is not empty: what it names was left by an earlier run with this id, and
# `sweep.sh` deletes it first.
# Usage: app/scripts/e2e/ledger.sh <service url> <run id> <part: window or tests>
set -euo pipefail

url=${1:?the url of the service}
run=${2:?the run id}
part=${3:?window or tests}
host=${url#*://}
host=${host%%[/:]*}
if ! [[ $run =~ ^[a-z0-9]+$ && $part =~ ^(window|tests)$ && $host =~ ^[A-Za-z0-9.-]+$ ]]; then
	echo "the run id is lower-case letters and digits, the part is window or tests, and the url has a plain host" >&2
	exit 2
fi

folder="${XDG_STATE_HOME:-$HOME/.local/state}/rckeep-e2e"
mkdir -p "$folder"
chmod 700 "$folder"
ledger="$folder/$host-$run-$part.ledger"
if [ -s "$ledger" ]; then
	echo "$ledger is not empty: an earlier run with this id left accounts. Run sweep.sh on it first." >&2
	exit 1
fi
(umask 077 && : >>"$ledger")
chmod 600 "$ledger"
printf '%s\n' "$ledger"
