#!/usr/bin/env bash
# Runs the end-to-end tests of app/src-tauri/tests/e2e.rs on this Mac against the account service in production, with throwaway
# addresses that its registration list names while it runs, and records the result as one check (8.3). The tests print no
# password, word, token, key or code, and what they print stays on the runner: the artifact holds only the outcome of each test.
# Usage: app/scripts/mac-checks/e2e.sh   (from the repository root, after the rclone sidecar)
#   RCKEEP_E2E_RUN    the run id that names the addresses (lower-case letters and digits)
#   RCKEEP_E2E_IMAP   the lines of the mailbox's credentials file, from the environment's secret; never printed
# The tests are built by an earlier step without the credentials (cargo test --locked --test e2e --no-run): build code never runs here.
# Nothing on this Mac can delete the accounts: whoever starts the run deletes them afterwards, by the run's addresses.
set -euo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
# shellcheck source=lib.sh
source "$HERE/lib.sh"
APP="$(cd "$HERE/../.." && pwd)"

if ! [[ ${RCKEEP_E2E_RUN:-} =~ ^[a-z0-9]{1,12}$ ]]; then
	record 8.3.e2e-mac failed "the run id is missing or not lower-case letters and digits"
	exit 1
fi

umask 077
private="$(mktemp -d)"
trap 'rm -rf "$private"' EXIT
printf '%s\n' "$RCKEEP_E2E_IMAP" >"$private/imap.env"
unset RCKEEP_E2E_IMAP

export RCKEEP_E2E_URL=https://api.rckeep.com RCKEEP_E2E_EMAIL_PATTERN='e2e-%s@rckeep.com' RCKEEP_E2E_GOOGLE=0
# The Google flows exist only against the composed stand-in, and the rollback test only on Linux: on a Mac exactly the skips google
# and google-off are allowed, and the six other tests must pass.
export RCKEEP_E2E_ALLOW_SKIP=google,google-off RCKEEP_E2E_DELETE_CMD=true
export RCKEEP_E2E_MAIL_CMD="node $APP/scripts/e2e/mail-imap.mjs" RCKEEP_E2E_IMAP_FILE="$private/imap.env" RCKEEP_E2E_IMAP_STATE="$private/imap.state"
export RCKEEP_E2E_LEDGER="$private/ledger"
EXPECTED_REAL=6

# What this run leaves behind is said before it can leave anything, so that a run that dies still says it.
record 8.3.e2e-accounts-remain not_seen "the accounts of run $RCKEEP_E2E_RUN remain on the service until they are deleted from the workstation, by the run's addresses"
record 8.3.e2e-google not_seen "the Google flows run only against the composed stand-in (RCKEEP_E2E_GOOGLE=1), never against production"

# The tests were built by an earlier step, which had no credentials: this only runs them, and builds nothing.
status=0
(cd "$APP/src-tauri" && cargo test --locked --test e2e -- --ignored --show-output) >"$private/log" 2>&1 || status=$?

# Each name shortened to 28 characters, because a check keeps 400 in all.
shorten() { awk '{ printf "%s%s", sep, substr($0, 1, 28); sep = " " } END { print "" }'; }
ok_names=$(sed -n 's/^test \(.*\) \.\.\. ok$/\1/p' "$private/log")
failed_names=$(sed -n 's/^test \(.*\) \.\.\. FAILED$/\1/p' "$private/log")
# A test that skips itself prints `SKIPPED <what>: <why>` in its captured output, under its name.
skipped=$(awk '/^---- .* stdout ----$/ { name = $2 } /^SKIPPED / { token = $2; sub(":", "", token); print name, token }' "$private/log")
skipped_names=$(printf '%s\n' "$skipped" | awk 'NF { print $1 }')
not_allowed=$(printf '%s\n' "$skipped" | awk 'NF && $2 != "google" && $2 != "google-off" { print $2 }' | sort -u | tr '\n' ' ')
real_names=$(printf '%s\n' "$ok_names" | grep -vxF -f <(printf '%s\n' "$skipped_names" "") || true)
real=$(printf '%s\n' "$real_names" | awk 'NF' | wc -l | tr -d ' ')

if [ "$status" -eq 0 ] && [ -z "$failed_names" ] && [ -z "$not_allowed" ] && [ "$real" -eq "$EXPECTED_REAL" ]; then
	record 8.3.e2e-mac passed "$real real passes: $(printf '%s\n' "$real_names" | shorten); skipped on purpose: google, google-off"
else
	record 8.3.e2e-mac failed "exit $status, $real of $EXPECTED_REAL real passes; failed: $(printf '%s\n' "$failed_names" | shorten); skips not allowed: ${not_allowed:-none}"
fi
