#!/usr/bin/env bash
# Starts the account service composed from api/ (its own project, ports and throwaway CA, with the Google stand-in and a mail
# catcher), runs the ignored end-to-end tests of app/src-tauri/tests/e2e.rs against it with everything on, then once more
# against the service without a Google client, and stops and removes it. Fails when a test failed, when fewer tests ran than
# there are, when an account was left behind, or when the stack could not be removed.
# With RCKEEP_E2E_WINDOW=1 it also drives the built app's own window against the service (window.sh, which says what it does and
# how to run it against production), and writes results.json and screenshots to $RCKEEP_E2E_OUT: the container joins the
# network of the service's proxy, so nothing of the stack is published to it from the host.
# Usage: app/scripts/e2e/composed.sh [test filter]   (needs docker compose, curl, jq, openssl, flock and a Rust toolchain)
set -euo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
# shellcheck source=lib.sh
source "$HERE/lib.sh"

# One run at a time on a machine: the stack has fixed names and a fixed subnet.
exec 9>"${XDG_RUNTIME_DIR:-/tmp}/rckeep-e2e.lock"
flock --nonblock 9 || { echo "another end-to-end run is going on" >&2; exit 1; }

# A stack of that project that is already here is somebody's, and is neither used nor removed.
if [ -n "$(docker ps --all --quiet --filter label=com.docker.compose.project=rckeep-test)" ] \
	|| [ -n "$(docker volume ls --quiet --filter label=com.docker.compose.project=rckeep-test)" ] \
	|| [ -n "$(docker network ls --quiet --filter label=com.docker.compose.project=rckeep-test)" ]; then
	echo "the project rckeep-test already has containers, volumes or a network: remove it yourself first" >&2
	exit 1
fi

WORK="$(mktemp -d "${TMPDIR:-/tmp}/rckeep-e2e.XXXXXX")"
export COMPOSE_ENV="$WORK/compose.env"
export RCKEEP_E2E_LEDGER="$WORK/ledger"
: >"$RCKEEP_E2E_LEDGER"
RCKEEP_E2E_RUN="$(head -c 4 /dev/urandom | od -An -tx1 | tr -d ' \n')"
export RCKEEP_E2E_RUN
export RCKEEP_E2E_EMAIL_PATTERN='e2e-%s@example.test'
armed=0

# Prints a port nothing listens on.
free_port() {
	local port
	while :; do
		port=$((20000 + RANDOM % 20000))
		if ! (exec 3<>"/dev/tcp/127.0.0.1/$port") 2>/dev/null; then
			echo "$port"
			return
		fi
	done
}

# However this ends: the accounts the ledger still names are deleted while the stack is up, and the stack, its volumes, the
# certificate authority it wrote into the checkout and this run's files are removed. A removal that fails fails the run.
# shellcheck disable=SC2329 # run by the trap
cleanup() {
	local rc=$?
	trap - EXIT INT TERM
	if [ "$armed" = 1 ]; then
		if [ -s "$RCKEEP_E2E_LEDGER" ] && ! "$HERE/sweep.sh" "$RCKEEP_E2E_LEDGER" "$RCKEEP_E2E_RUN"; then
			rc=1
		fi
		if ! compose down --volumes --remove-orphans >"$WORK/down.log" 2>&1; then
			cat "$WORK/down.log" >&2
			echo "the composed stack could not be removed: docker compose -p rckeep-test down --volumes" >&2
			rc=1
		fi
	fi
	rm -f "$API/tests/standin/ca/ca.pem"
	rm -rf "$WORK"
	exit "$rc"
}
trap cleanup EXIT
# Every step below runs in a process group of its own (`set -m`), which an interruption ends at once and waits for: the trap
# otherwise waits for the step to end by itself.
set -m
child=""
# shellcheck disable=SC2329 # run by the trap
interrupted() {
	if [ -n "$child" ]; then
		kill -TERM -- "-$child" 2>/dev/null || true
		# The step winds down first, while the stack it uses is still there: the window deletes its account at its end.
		while kill -0 "$child" 2>/dev/null; do
			wait "$child" 2>/dev/null || true
		done
	fi
	exit 130
}
trap interrupted INT TERM

# Runs the command in the background and waits for it, so that the trap above can reach it; says how it ended.
step() {
	"$@" &
	child=$!
	local rc=0
	wait "$child" || rc=$?
	child=""
	return "$rc"
}

port=$(free_port)
mail_port=$(free_port)
umask 077
{
	echo "APP_KEY=base64:$(openssl rand -base64 32)"
	echo "RCKEEP_SERVER_KEY=$(openssl rand -base64 32)"
	echo "POSTGRES_PASSWORD=$(openssl rand -hex 24)"
	echo "COMMIT=$(git -C "$REPO" rev-parse HEAD)"
	# The service's minimum is the version of this checkout, which is what the tests and the built app name.
	echo "RCKEEP_MIN_CLIENT_VERSION=$(grep -m1 '^version' "$APP/src-tauri/Cargo.toml" | cut -d'"' -f2)"
	echo "RCKEEP_TEST_PORT=$port"
	echo "RCKEEP_TEST_MAIL_PORT=$mail_port"
} >"$COMPOSE_ENV"
umask 022

echo "starting the composed stack (service on 127.0.0.1:$port, mail catcher on 127.0.0.1:$mail_port)"
armed=1
compose up --detach --build --wait --wait-timeout 600 >"$WORK/up.log" 2>&1 || {
	tail -n 40 "$WORK/up.log" >&2
	echo "the composed stack did not start" >&2
	exit 1
}

ca="$API/tests/standin/ca/ca.pem"
curl --fail --silent --show-error --cacert "$ca" "https://localhost:$port/v1/health" >/dev/null

"$APP/scripts/fetch-rclone.sh" >/dev/null

export RCKEEP_E2E_URL="https://localhost:$port"
export RCKEEP_E2E_CA="$ca"
export RCKEEP_TEST_MAIL_PORT="$mail_port"
export RCKEEP_E2E_MAIL_CMD="$HERE/mail-mailpit.sh"
export RCKEEP_E2E_DB_CMD="$HERE/composed-exec.sh db"
export RCKEEP_E2E_DELETE_CMD="$HERE/composed-exec.sh delete"
status=0
# The window run writes where it is told to, and this script is about to change folders.
if [ "${RCKEEP_E2E_WINDOW:-0}" = 1 ]; then
	mkdir -p "${RCKEEP_E2E_OUT:?where the window run writes its results}"
	RCKEEP_E2E_OUT="$(cd "$RCKEEP_E2E_OUT" && pwd)"
fi
cd "$APP/src-tauri"

# Runs the tests under the filter in $@ with Google as $1, and fails unless every test there is ran and none was skipped but
# the one the other run covers. $2 is what may be left out on purpose, $3 the log.
run_tests() {
	local google=$1 skip=$2 log=$3 expected passed rc=0
	shift 3
	expected=$(RCKEEP_E2E_GOOGLE=$google cargo test --test e2e -- --ignored --list "$@" 2>/dev/null | grep -c ': test$' || true)
	RCKEEP_E2E_GOOGLE=$google RCKEEP_E2E_ALLOW_SKIP=$skip cargo test --test e2e -- --ignored --show-output "$@" 2>&1 | tee "$log" || rc=1
	passed=$(grep -oE '[0-9]+ passed' "$log" | tail -n 1 | cut -d' ' -f1 || true)
	if [ "$expected" -eq 0 ] || [ "${passed:-0}" -ne "$expected" ]; then
		echo "$expected tests exist and ${passed:-0} passed: the run is not complete" >&2
		rc=1
	fi
	return "$rc"
}

echo "running the end-to-end tests, Google on"
# The test of a service without Google skips itself here on purpose: the second run is the one that does it.
step run_tests 1 google-off "$WORK/on.log" "$@" || status=1

if [ "${RCKEEP_E2E_WINDOW:-0}" = 1 ]; then
	echo "driving the built app's own window"
	# The window reaches the service at another port than the tests above, and a service is only itself at its own address.
	RCKEEP_TEST_URL=https://localhost:8443 compose up --detach --no-deps --force-recreate --wait --wait-timeout 300 api proxy >"$WORK/up.log" 2>&1 || {
		tail -n 40 "$WORK/up.log" >&2
		echo "the service did not start at the window's address" >&2
		exit 1
	}
	proxy="$(compose ps --quiet proxy)"
	# Inside the proxy's network the service is its own port and the mail catcher is a service of the stack.
	RCKEEP_E2E_NETWORK="container:$proxy" RCKEEP_E2E_URL=https://localhost:8443 RCKEEP_TEST_MAIL_URL=http://mailpit:8025 \
		RCKEEP_E2E_MAIL_CMD=/e2e/mail-mailpit.sh step "$HERE/window.sh" || status=1
fi

# The same service with no Google client: the one check that needs it missing.
cat >"$WORK/no-google.yaml" <<'YAML'
services:
    api:
        environment:
            GOOGLE_CLIENT_ID: ""
            GOOGLE_CLIENT_SECRET: ""
YAML
echo "restarting the service without a Google client"
COMPOSE_EXTRA="$WORK/no-google.yaml" compose up --detach --no-deps --force-recreate --wait --wait-timeout 300 api proxy >"$WORK/up.log" 2>&1 || {
	tail -n 40 "$WORK/up.log" >&2
	echo "the service did not start without Google" >&2
	exit 1
}
echo "running the end-to-end tests, Google not set up"
step run_tests off "" "$WORK/off.log" google_is_not_offered || status=1

if [ -s "$RCKEEP_E2E_LEDGER" ]; then
	echo "these accounts were not deleted by the tests:" >&2
	cat "$RCKEEP_E2E_LEDGER" >&2
	status=1
fi
if [ "$status" -ne 0 ]; then
	echo "the end-to-end tests failed" >&2
	exit 1
fi
echo "the end-to-end tests passed"
