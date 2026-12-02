#!/usr/bin/env bash
# Runs the app's own tests on this Mac and records each as a check (beta 7.2): Vitest, `cargo test` in full, clippy, and
# apart from them what needs more than the build: the tests on the real Keychain, which may wait for an answer a script
# cannot give (not seen then), and the tests of the Garage test bucket, which only the owner's workstation has.
# What they print goes to $MC_OUT as a log per check; it holds test output only, no key.
# Usage: app/scripts/mac-checks/run-tests.sh   (from the repository root, after `npm ci` and the rclone sidecar)
set -euo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
# shellcheck source=lib.sh
source "$HERE/lib.sh"
APP="$(cd "$HERE/../.." && pwd)"

# Runs the command $3... in the folder $2 and records it under the id $1 with the last lines its tests say.
run_check() {
	local id=$1 dir=$2 log status=0 said
	shift 2
	log="$MC_OUT/$id.log"
	(cd "$dir" && "$@") >"$log" 2>&1 || status=$?
	said=$(grep -E '^ *(Test Files|Tests) |^test result|^(warning|error)' "$log" | tail -n 4 | tr '\n' ' ' || true)
	if [ "$status" -eq 0 ]; then
		record "$id" passed "${said:-$* exited 0}"
	else
		record "$id" failed "$* exited $status: ${said:-$(tail -n 3 "$log")}"
	fi
}

run_check beta.7.2.vitest "$APP" npx vitest run
run_check beta.7.2.cargo-test "$APP/src-tauri" cargo test --no-fail-fast -- --skip the_item_round_trips_through_the_platform_store
run_check beta.7.2.clippy "$APP/src-tauri" cargo clippy --all-targets -- -D warnings

# The test on the real Keychain, under a throwaway name, stopped after three minutes: a Keychain that asks is not a failure.
status=0
# shellcheck disable=SC2016
run_limited 180 bash -c 'cd "$1" && cargo test --test keyring' _ "$APP/src-tauri" || status=$?
case $status in
	0) record beta.7.2.cargo-keychain passed "the item round-trips through the runner's Keychain" ;;
	124) record beta.7.2.cargo-keychain not_seen "the Keychain did not answer within 180 s, which a script cannot help" ;;
	*) record beta.7.2.cargo-keychain failed "cargo test --test keyring exited $status: $(tail -n 3 "$LIMITED_OUT" "$LIMITED_ERR" | tr '\n' ' ')" ;;
esac
record beta.7.2.cargo-garage not_seen "the tests of the Garage test bucket are ignored by design and need the owner's CI bucket, which a runner must not hold"
