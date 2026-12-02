#!/usr/bin/env bash
# Prints the newest eight-digit code mailed to an address after a time, read from the mail catcher of service.sh. The time is
# compared with jq, since BSD date has neither -d nor %N, and works on Linux and on macOS alike.
# Usage: mail-code.sh <address> <since, seconds since the epoch>
# SVC_MAIL_API is where the catcher's API is, or it is read from the file service.env that service.sh wrote.
# Prints nothing and fails when no such mail has arrived yet, so that the caller asks again. The code is read from the text
# part of the mail, which comes first; nothing else of the mail is printed.
set -euo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
address=${1:?an address}
since=${2:?a time, seconds since the epoch}

if [ -z "${SVC_MAIL_API:-}" ]; then
	# shellcheck source=lib.sh
	source "$HERE/lib.sh"
	# shellcheck source=/dev/null
	source "$MC_WORK/service.env"
fi

listing=$(curl -fsS --max-time 10 --get --data-urlencode "query=to:\"$address\"" "$SVC_MAIL_API/api/v1/search")

# The ids of the mails newer than `since`, newest first. A time is "2026-11-29T08:00:00.123456+02:00": the fraction goes, and
# the offset is taken off, which gives seconds since the epoch.
ids=$(jq -r --argjson since "$since" '
	def epoch:
		capture("^(?<day>[0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9]{2}:[0-9]{2}:[0-9]{2})(\\.[0-9]+)?(?<zone>Z|[+-][0-9]{2}:[0-9]{2})$") as $t
		| ($t.day + "Z" | fromdateiso8601)
		  - (if $t.zone == "Z" then 0
		     else (($t.zone[1:3] | tonumber) * 3600 + ($t.zone[4:6] | tonumber) * 60) * (if $t.zone[0:1] == "-" then -1 else 1 end)
		     end);
	.messages | map(select((.Created | epoch) > $since)) | sort_by(.Created | epoch) | reverse | .[].ID' <<<"$listing")

for id in $ids; do
	code=$(curl -fsS --max-time 10 "$SVC_MAIL_API/api/v1/message/$id" | jq -r '.Text' | grep -oE '(^|[^0-9])[0-9]{8}([^0-9]|$)' | grep -oE '[0-9]{8}' | head -n 1 || true)
	if [ -n "$code" ]; then
		printf '%s\n' "$code"
		exit 0
	fi
done
exit 1
