#!/usr/bin/env bash
# Builds the image of window/Dockerfile and drives the built app's own window in it, against the account service the
# environment names, as four profiles: create an account, add a storage, upload a folder, sign in on a second profile,
# recover on a third, find the old password refused and the new one accepted on a fourth. Writes results.json and screenshots
# to $RCKEEP_E2E_OUT (./e2e-window by default), after deleting what an earlier run left there, and prints that folder first.
#
# Environment (the same names as the Rust tests, tests/e2e.rs, which also says what each is):
#   RCKEEP_E2E_URL            the service's https address, as the container reaches it
#   RCKEEP_E2E_CA             a PEM file of the authority that vouches for it, when no public one does (optional)
#   RCKEEP_E2E_MAIL_CMD       the mail command as the container runs it: this folder is there as /e2e, so the composed stack's is
#                             /e2e/mail-mailpit.sh and the IMAP one is "node /e2e/mail-imap.mjs"
#   RCKEEP_E2E_EMAIL_PATTERN  an address with %s exactly once, where the run id and a label go
#   RCKEEP_E2E_DELETE_CMD     a command given an address, run HERE on the host, which deletes its account and succeeds when
#                             there is none
#   RCKEEP_E2E_RUN            the run id; random when unset
#   RCKEEP_E2E_NETWORK        the container's network: the default bridge when unset
#   RCKEEP_E2E_APT_MIRROR     a mirror of Ubuntu's archive for the image's packages, when the archive itself is not answering
#
# The account's address is written to a ledger before anything is sent to it (ledger.sh: private to this user, named by the
# service's host and the run id, outside $RCKEEP_E2E_OUT and never mounted), and deleted by an exit trap on the host, which fails
# the run when it cannot: nothing the run made outlives it unnoticed. `sweep.sh <ledger> <run id>` deletes what a ledger still
# names, and refuses a line that is not an address of that run. Only one window run goes at a time.
#
# Against production (api.rckeep.com), the order is:
#   1. Choose a run id, say r1: it makes every address, so that registration, which is limited to a list there, can be given
#      them first.   RCKEEP_E2E_EMAIL_PATTERN='e2e-%s@<throwaway domain>' app/scripts/e2e/addresses.sh r1
#      lists them (the Rust tests' and this one's, one per line); put them into REGISTRATION_EMAILS, and take them out again after.
#   2. The mail command is a throwaway mailbox read over IMAP: RCKEEP_E2E_MAIL_CMD="node /e2e/mail-imap.mjs" with
#      RCKEEP_E2E_IMAP_FILE naming a file of host=, port=, user=, password= lines (see mail-imap.mjs), mounted into the container
#      (RCKEEP_E2E_MOUNT=/path/to/file:/imap.env:ro), never given on a command line.
#   3. RCKEEP_E2E_URL=https://api.rckeep.com, no RCKEEP_E2E_CA, RCKEEP_E2E_RUN=r1, RCKEEP_E2E_DELETE_CMD=<a command that runs
#      `php artisan account:delete "$1" --force` on the server, and succeeds when there is no such account>.
#      The mailbox is read once per code, and a code already handed out is never handed out again within a run: the state of that
#      is the file RCKEEP_E2E_IMAP_STATE names (the window's container has one of its own).
#   4. The Rust tests with RCKEEP_E2E_RUN=r1, RCKEEP_E2E_GOOGLE=0, RCKEEP_E2E_ALLOW_SKIP=google,google-off (and rollback when
#      there is no RCKEEP_E2E_DB_CMD), RCKEEP_E2E_LEDGER="$(app/scripts/e2e/ledger.sh "$RCKEEP_E2E_URL" r1 tests)" and
#      RCKEEP_E2E_IMAP_STATE=<a file for this run>, from app/src-tauri: cargo test --test e2e -- --ignored
#   5. This script, with the same run id. Afterwards `sweep.sh <ledger> r1` on both ledgers names anything left, and the run is
#      not clean until both are empty.
#
# The container runs with Docker's default seccomp profile plus add_key, keyctl and request_key (window/seccomp.json, whose
# source is in window/seccomp.source): the Linux Keychain of the app is the kernel keyring. It runs with no new privileges and with
# only the capabilities it needs (running the app as another user, handing the output back, installing the CA).
set -euo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
APP="$(cd "$HERE/../.." && pwd)"
: "${RCKEEP_E2E_URL:?the https address of the service}"
: "${RCKEEP_E2E_MAIL_CMD:?the mail command, as the container runs it}"
: "${RCKEEP_E2E_EMAIL_PATTERN:?an address with a percent s for the run id}"
: "${RCKEEP_E2E_DELETE_CMD:?a command that deletes the account of the address it is given}"
if [ "$(grep -o '%s' <<<"$RCKEEP_E2E_EMAIL_PATTERN" | wc -l)" -ne 1 ]; then
	echo "RCKEEP_E2E_EMAIL_PATTERN holds %s exactly once" >&2
	exit 2
fi
run="${RCKEEP_E2E_RUN:-$(head -c 4 /dev/urandom | od -An -tx1 | tr -d ' \n')}"
if ! [[ $run =~ ^[a-z0-9]+$ ]]; then
	echo "RCKEEP_E2E_RUN is lower-case letters and digits" >&2
	exit 2
fi

# One window run at a time on a machine, whatever started it: the apps, the users' keyrings and the ports are shared.
exec 9>"${XDG_RUNTIME_DIR:-/tmp}/rckeep-e2e-window.lock"
flock --nonblock 9 || { echo "another window run is going on" >&2; exit 1; }

# The output folder is this script's: one it made carries a marker, and only such a folder has its old results deleted. A folder
# that exists without the marker must be empty.
out_arg="${RCKEEP_E2E_OUT:-./e2e-window}"
marker=.rckeep-e2e-window
if [ -d "$out_arg" ]; then
	if [ ! -e "$out_arg/$marker" ] && [ -n "$(ls -A "$out_arg")" ]; then
		echo "$out_arg exists, is not empty and was not made by this script: give another folder" >&2
		exit 1
	fi
else
	mkdir -p "$out_arg"
fi
touch "$out_arg/$marker"
out="$(cd "$out_arg" && pwd)"
echo "the results and the screenshots are in $out"
# What an earlier run left is not what this one saw.
rm -rf "$out/results.json" "$out/shots" "$out/xvfb.log" "$out/rclone.log"

# The address is in the ledger before anything can create its account, and the trap deletes it however this ends. The ledger is
# private to this user, outside $out, and never mounted into the container.
email="${RCKEEP_E2E_EMAIL_PATTERN/\%s/$run-window}"
ledger="$("$HERE/ledger.sh" "$RCKEEP_E2E_URL" "$run" window)"
printf '%s\n' "$email" >>"$ledger"
status=0
# shellcheck disable=SC2329 # run by the trap
cleanup() {
	local rc=$?
	trap - EXIT INT TERM
	if "$HERE/sweep.sh" "$ledger" "$run"; then
		rm -f "$ledger"
	else
		echo "the window's account could not be deleted: $ledger names it" >&2
		rc=1
	fi
	exit "$rc"
}
trap cleanup EXIT
trap 'exit 130' INT TERM

commit="$(git -C "$APP" rev-parse HEAD)"
if [ -n "$(git -C "$APP" status --porcelain -- . 2>/dev/null)" ]; then
	commit="$commit-dirty"
fi

# The archive of Ubuntu's packages is not always there: the build is tried again a few times.
for attempt in 1 2 3 4 5; do
	if docker build --quiet --file "$HERE/window/Dockerfile" --build-arg "COMMIT=$commit" --build-arg "APT_MIRROR=${RCKEEP_E2E_APT_MIRROR:-}" --tag rckeep-window "$APP" >/dev/null; then
		built=1
		break
	fi
	echo "the image was not built (attempt $attempt of 5); trying again in a minute" >&2
	sleep 60
done
[ "${built:-0}" = 1 ] || { echo "the image could not be built" >&2; exit 1; }

args=(--rm --init
	--security-opt "seccomp=$HERE/window/seccomp.json" --security-opt no-new-privileges
	--cap-drop ALL --cap-add SETUID --cap-add SETGID --cap-add CHOWN --cap-add KILL --cap-add DAC_OVERRIDE --cap-add FOWNER
	--volume "$HERE:/e2e:ro" --volume "$out:/out"
	--env RCKEEP_E2E_URL --env RCKEEP_E2E_MAIL_CMD --env RCKEEP_TEST_MAIL_PORT --env RCKEEP_TEST_MAIL_URL
	--env RCKEEP_E2E_IMAP_FILE
	--env "RCKEEP_E2E_EMAIL=$email" --env "HOST_OWNER=$(id -u):$(id -g)")
if [ -n "${RCKEEP_E2E_NETWORK:-}" ]; then
	args+=(--network "$RCKEEP_E2E_NETWORK")
fi
if [ -n "${RCKEEP_E2E_MOUNT:-}" ]; then
	args+=(--volume "$RCKEEP_E2E_MOUNT")
fi
if [ -n "${RCKEEP_E2E_CA:-}" ]; then
	args+=(--volume "$RCKEEP_E2E_CA:/etc/rckeep-e2e-ca.pem:ro" --env RCKEEP_E2E_CA=/etc/rckeep-e2e-ca.pem)
fi

# In the background, so that an interruption of this script reaches the container at once and is waited out: the container then
# quits its apps and empties the keyrings before it ends, and the trap above deletes the account.
# Job control gives the client a process group of its own, so that a signal from the terminal reaches this script alone and
# is passed on, once, to the client, which passes it to the container.
set -m
docker run "${args[@]}" rckeep-window &
container=$!
told=0
# shellcheck disable=SC2329 # run by the trap
pass_on() {
	if [ "$told" = 0 ]; then
		told=1
		kill -TERM "$container" 2>/dev/null || true
	fi
}
trap pass_on INT TERM
wait "$container" || status=$?
while kill -0 "$container" 2>/dev/null; do
	wait "$container" || status=$?
done
exit "$status"
