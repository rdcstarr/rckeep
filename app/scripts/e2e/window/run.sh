#!/usr/bin/env bash
# Runs inside the image of ./Dockerfile: a virtual display, a throwaway storage from rclone serve s3 with keys made for this
# run, and the Node driver that works the app's window. Everything it needs comes from the environment.
#   RCKEEP_E2E_URL            the account service's https address
#   RCKEEP_E2E_CA            a PEM file of the authority that vouches for it, when no public one does (optional)
#   RCKEEP_E2E_MAIL_CMD       a command given an address and an RFC 3339 time, which prints the newest code mailed after it
#   RCKEEP_E2E_EMAIL          the address of the account, which window.sh wrote to its ledger before starting
#   RCKEEP_E2E_OUT            where results.json and the screenshots go (/out by default)
#   HOST_OWNER                uid:gid that what this run wrote in $RCKEEP_E2E_OUT is handed to
set -euo pipefail

export RCKEEP_E2E_OUT="${RCKEEP_E2E_OUT:-/out}"
mkdir -p "$RCKEEP_E2E_OUT"
USERS=(e2e1 e2e2 e2e3 e2e4)
background=()
node_pid=""
wipe_failed=0

# Writes `n` random hex characters.
random_hex() {
	head -c "$(($1 / 2 + 1))" /dev/urandom | od -An -tx1 | tr -d ' \n' | head -c "$1"
}

# Empties the kernel keyrings of every profile's user. The kernel keeps them beyond the container, in the host's table of
# users, so a run never starts on what an earlier one left and leaves nothing behind; a keyring that cannot be emptied fails the run.
wipe_keyrings() {
	local user
	for user in "${USERS[@]}"; do
		# shellcheck disable=SC2016 # the inner shell expands it
		runuser -u "$user" -- keyctl session - sh -c 'keyctl clear "$(keyctl get_persistent @s)" && keyctl clear @s' >/dev/null 2>&1 || wipe_failed=1
	done
}

# The one exit of this script, whichever way it ends: the keyrings are emptied again, what was started here is stopped, and
# what this run wrote, and only that, is handed back to whoever started the container.
# shellcheck disable=SC2329 # run by the trap
finish() {
	local status=$?
	trap - EXIT INT TERM
	wipe_keyrings
	if [ "$wipe_failed" -ne 0 ]; then
		echo "a keyring could not be emptied" >&2
		status=1
	fi
	local pid
	for pid in "${background[@]}"; do
		kill "$pid" 2>/dev/null || true
	done
	if [ -n "${HOST_OWNER:-}" ]; then
		local path
		for path in results.json shots xvfb.log rclone.log; do
			if [ -e "$RCKEEP_E2E_OUT/$path" ]; then
				chown -R "$HOST_OWNER" "$RCKEEP_E2E_OUT/$path" || status=1
			fi
		done
	fi
	exit "$status"
}
trap finish EXIT
# An interruption goes on to the driver, which quits the apps and empties the keyrings and results first; before the driver
# runs there is nothing to wait for, and the exit trap above does the cleaning.
# shellcheck disable=SC2329 # run by the trap
interrupted() {
	if [ -n "$node_pid" ]; then
		kill -TERM "$node_pid" 2>/dev/null || true
	else
		exit 130
	fi
}
trap interrupted INT TERM

wipe_keyrings
if [ "$wipe_failed" -ne 0 ]; then
	echo "a keyring could not be emptied" >&2
	exit 1
fi

# The container may share the host's network, and with it the host's abstract X sockets: Xvfb picks a display that nobody has, and
# listens on neither the network nor the abstract socket.
display_file="$(mktemp)"
Xvfb -screen 0 1280x900x24 -ac -nolisten tcp -nolisten local -displayfd 3 3>"$display_file" >"$RCKEEP_E2E_OUT/xvfb.log" 2>&1 &
background+=("$!")
for _ in $(seq 1 50); do
	[ -s "$display_file" ] && break
	sleep 0.2
done
[ -s "$display_file" ] || { echo "Xvfb did not start" >&2; exit 1; }
DISPLAY=":$(tr -d '\n' <"$display_file")"
export DISPLAY

root="$(mktemp -d)"
export RCKEEP_E2E_S3_DIR="$root" RCKEEP_E2E_S3_BUCKET=window-e2e
RCKEEP_E2E_S3_KEY="e2e$(random_hex 12)"
RCKEEP_E2E_S3_SECRET="$(random_hex 32)"
export RCKEEP_E2E_S3_KEY RCKEEP_E2E_S3_SECRET
export RCKEEP_E2E_S3_ADDRESS=http://127.0.0.1:18080
mkdir -p "$root/$RCKEEP_E2E_S3_BUCKET"
# Nothing may answer on the storage's port before the storage is started: what answers afterwards must be this one.
if (exec 3<>/dev/tcp/127.0.0.1/18080) 2>/dev/null; then
	echo "something already answers on port 18080" >&2
	exit 1
fi
# The key pair goes through the environment, as one quoted field of the list, so that no process list shows it.
RCLONE_AUTH_KEY="\"$RCKEEP_E2E_S3_KEY,$RCKEEP_E2E_S3_SECRET\"" /opt/rckeep/rclone serve s3 "$root" --addr 127.0.0.1:18080 --config "" \
	>"$RCKEEP_E2E_OUT/rclone.log" 2>&1 &
rclone_pid=$!
background+=("$rclone_pid")
for _ in $(seq 1 50); do
	(exec 3<>/dev/tcp/127.0.0.1/18080) 2>/dev/null && break
	sleep 0.2
done
# It answers, and it is the one started here: it still runs, and refuses a request without the key.
kill -0 "$rclone_pid" 2>/dev/null || { echo "the storage did not stay up" >&2; exit 1; }
[ "$(curl -s -o /dev/null -w '%{http_code}' http://127.0.0.1:18080/ || true)" = 403 ] || { echo "what answers on port 18080 is not the storage started here" >&2; exit 1; }

# The codes handed out by the mail command in this run, which is private to this container.
export RCKEEP_E2E_IMAP_STATE=/tmp/imap-state
node /opt/e2e/driver.mjs &
node_pid=$!
status=0
wait "$node_pid" || status=$?
# A signal ends the first wait; the driver then cleans up and writes its results, which this waits for.
while kill -0 "$node_pid" 2>/dev/null; do
	wait "$node_pid" || status=$?
done
exit "$status"
