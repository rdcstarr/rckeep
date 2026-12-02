#!/usr/bin/env bash
# Stops the throwaway storage and the account service, turns what the other scripts recorded into results.json and the job summary, and fails
# when a check failed. A check that was not seen never fails it; it is listed, with why.
# Usage: app/scripts/mac-checks/summary.sh [title]   (last step, with `if: always()`; the title replaces the release's)
set -euo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
# shellcheck source=lib.sh
source "$HERE/lib.sh"

"$HERE/s3.sh" stop
"$HERE/service.sh" stop

tag=${TAG:-}
if ! [[ $tag =~ ^v[0-9]+\.[0-9]+\.[0-9]+$ ]]; then
	tag=invalid
fi
touch "$MC_OUT/results.jsonl" "$MC_OUT/facts.jsonl"
jq -n --arg tag "$tag" \
	--slurpfile results "$MC_OUT/results.jsonl" --slurpfile facts "$MC_OUT/facts.jsonl" '
	{
		tag: $tag,
		facts: ($facts | map({(.key): .value}) | add // {}),
		counts: {
			passed: ($results | map(select(.status == "passed")) | length),
			failed: ($results | map(select(.status == "failed")) | length),
			not_seen: ($results | map(select(.status == "not_seen")) | length)
		},
		results: $results
	}' >"$MC_OUT/results.json"

{
	echo "## ${1:-mac-checks for $tag}"
	echo
	jq -r '"**" + (.counts.passed | tostring) + " passed, " + (.counts.failed | tostring) + " failed, "
		+ (.counts.not_seen | tostring) + " not seen**"' "$MC_OUT/results.json"
	echo
	echo "| Runner | |"
	echo "| --- | --- |"
	jq -r '.facts | to_entries[] | "| \(.key) | \(.value | gsub("\\|"; "/")) |"' "$MC_OUT/results.json"
	for status in failed not_seen passed; do
		echo
		echo "### $status"
		echo
		echo "| Check | What was seen |"
		echo "| --- | --- |"
		jq -r --arg status "$status" \
			'.results[] | select(.status == $status) | "| \(.id) | \(.detail | gsub("\\|"; "/")) |"' "$MC_OUT/results.json"
	done
	if [ -z "${1:-}" ]; then
		echo
		echo "Not verifiable on a runner, and so not seen on a physical Mac: Gatekeeper's first-launch block and its Open Anyway step,"
		echo "the App Management prompt, and the Keychain question macOS asks once after an update."
	fi
} >>"${GITHUB_STEP_SUMMARY:-/dev/stdout}"

failed=$(jq -r '.counts.failed' "$MC_OUT/results.json")
if [ "$failed" -ne 0 ]; then
	echo "$failed checks failed" >&2
	exit 1
fi
