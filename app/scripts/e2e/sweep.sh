#!/usr/bin/env bash
# Deletes the account of every address a ledger still names, and drops each address from the ledger once its account is gone.
# Usage: sweep.sh <ledger> <run id>
# RCKEEP_E2E_DELETE_CMD is a command given an address, which succeeds when the account is gone or never was, and
# RCKEEP_E2E_EMAIL_PATTERN is the pattern of the addresses of the run. A line that is not an address of this run, made from the pattern
# and the run id (or a Google identity of the run), is never given to the command: the ledger is refused. Fails, naming the
# addresses, when an account could not be deleted: those stay in the ledger, to be swept again.
set -euo pipefail

ledger=${1:?a ledger file}
run=${2:?the run id}
: "${RCKEEP_E2E_DELETE_CMD:?a command that deletes the account of the address it is given}"
pattern=${RCKEEP_E2E_EMAIL_PATTERN:?the pattern of the addresses of the run}
[ -f "$ledger" ] || exit 0

prefix=${pattern%%\%s*}
suffix=${pattern#*\%s}
# Whether the line is an address of this run: the pattern around `<run id>-<label>`, or the run's Gmail identity.
of_this_run() {
	local line=$1 label
	if [[ $line == "$prefix$run-"* && $line == *"$suffix" ]]; then
		label=${line#"$prefix$run-"}
		label=${label%"$suffix"}
		[[ $label =~ ^[a-z]+$ ]] && return 0
	fi
	[[ $line =~ ^rckeep-e2e-$run-[a-z]+@gmail\.com$ ]]
}

mapfile -t addresses <"$ledger"
for address in "${addresses[@]}"; do
	if [ -n "$address" ] && ! of_this_run "$address"; then
		echo "$ledger holds a line that is not an address of run $run: nothing is deleted" >&2
		exit 1
	fi
done

left=0
for address in "${addresses[@]}"; do
	[ -n "$address" ] || continue
	if sh -c "$RCKEEP_E2E_DELETE_CMD \"\$@\"" sh "$address" >/dev/null 2>&1; then
		# grep says 1 when nothing is left, which is right; anything else is a failure, and the ledger is not touched.
		rc=0
		grep -vxF -- "$address" "$ledger" >"$ledger.next" || rc=$?
		if [ "$rc" -gt 1 ]; then
			echo "the ledger could not be rewritten" >&2
			exit 1
		fi
		mv "$ledger.next" "$ledger"
	else
		echo "the account of $address could not be deleted and stays in $ledger" >&2
		left=1
	fi
done
exit "$left"
