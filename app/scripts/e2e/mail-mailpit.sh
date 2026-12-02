#!/usr/bin/env bash
# Prints the newest eight-digit code mailed to an address after a time, read from the mail catcher of the composed stack.
# Usage: mail-mailpit.sh <address> <since, RFC 3339>
# RCKEEP_TEST_MAIL_URL is where the catcher's API is, or RCKEEP_TEST_MAIL_PORT its port on 127.0.0.1 (8025 by default).
# Prints nothing and fails when no such mail has arrived yet, so that the caller asks again.
set -euo pipefail

address=${1:?an address}
since=${2:?a time, RFC 3339}
base="${RCKEEP_TEST_MAIL_URL:-http://127.0.0.1:${RCKEEP_TEST_MAIL_PORT:-8025}}"
since_ns=$(date -d "$since" +%s%N)

listing=$(curl -fsS --get --data-urlencode "query=to:\"$address\"" "$base/api/v1/search")
while IFS=$'\t' read -r id created; do
	# Newest first, so the first mail that is not older than `since` is the one.
	if [ "$(date -d "$created" +%s%N)" -le "$since_ns" ]; then
		continue
	fi
	code=$(curl -fsS "$base/api/v1/message/$id" | jq -r '.Text' | grep -oE '(^|[^0-9])[0-9]{8}([^0-9]|$)' | grep -oE '[0-9]{8}' | head -n 1 || true)
	if [ -n "$code" ]; then
		printf '%s\n' "$code"
		exit 0
	fi
done < <(jq -r '.messages | sort_by(.Created) | reverse | .[] | [.ID, .Created] | @tsv' <<<"$listing")
exit 1
