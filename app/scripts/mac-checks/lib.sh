#!/usr/bin/env bash
# Shared by the scripts of .github/workflows/mac-checks.yml; sourced, never run.
# What is recorded goes under $MC_OUT, which the job uploads and which never holds a key: the screenshots and the
# results. Everything else, the throwaway storage keys included, lives under $MC_WORK and is never uploaded.

MC_OUT="${MC_OUT:-${RUNNER_TEMP:-/tmp}/mc-out}"
MC_WORK="${MC_WORK:-${RUNNER_TEMP:-/tmp}/mc-work}"
APP_ID='com.rckeep.desktop'
mkdir -p "$MC_OUT/shots" "$MC_OUT/ax" "$MC_WORK/state"
chmod 700 "$MC_WORK"

# Stops unless $TAG, set by the workflow from its input through the environment, looks like v1.2.3.
require_tag() {
	if ! [[ ${TAG:-} =~ ^v[0-9]+\.[0-9]+\.[0-9]+$ ]]; then
		echo "the release tag must look like v1.2.3" >&2
		exit 1
	fi
}

# Records one check: $1 its id, $2 passed, failed or not_seen, $3 what was seen.
record() {
	local detail
	detail=$(printf '%s' "${3:-}" | tr '\n\t' '  ' | cut -c1-400)
	jq -cn --arg id "$1" --arg status "$2" --arg detail "$detail" \
		'{id: $id, status: $status, detail: $detail}' >>"$MC_OUT/results.jsonl"
	printf '[%s] %s: %s\n' "$2" "$1" "$detail"
	if [ "$2" = failed ]; then
		printf '::error title=%s::%s\n' "$1" "${detail//%/%25}"
	fi
}

# Records a fact about the runner or the release that is not a pass or a fail: $1 its name, $2 its value.
fact() {
	jq -cn --arg key "$1" --arg value "$2" '{key: $key, value: $value}' >>"$MC_OUT/facts.jsonl"
	printf '%s: %s\n' "$1" "$2"
}

# Keeps $2 under the name $1 for the steps that follow.
state_set() {
	printf '%s' "$2" >"$MC_WORK/state/$1"
}

# Prints what state_set kept under $1, or nothing.
state_get() {
	cat "$MC_WORK/state/$1" 2>/dev/null || true
}

# Takes a screenshot named $1; a runner that refuses the capture only costs the picture. None is taken while MC_NO_SHOTS
# is set, which is the case whenever the 24 recovery words may be on the screen.
shot() {
	local number
	if [ -n "${MC_NO_SHOTS:-}" ]; then
		return 0
	fi
	number=$(state_get shot_count)
	number=$(( ${number:-0} + 1 ))
	state_set shot_count "$number"
	screencapture -x "$MC_OUT/shots/$(printf '%02d' "$number")-$1.png" 2>/dev/null || true
}

# Runs the command $2... for at most $1 seconds with its output in LIMITED_OUT and LIMITED_ERR; 124 means it was stopped.
run_limited() {
	local seconds=$1 pid ticks=0 status=0
	shift
	LIMITED_OUT=$(mktemp "$MC_WORK/limited.XXXXXX")
	LIMITED_ERR=$(mktemp "$MC_WORK/limited.XXXXXX")
	"$@" >"$LIMITED_OUT" 2>"$LIMITED_ERR" </dev/null &
	pid=$!
	while kill -0 "$pid" 2>/dev/null && [ "$ticks" -lt $((seconds * 10)) ]; do
		sleep 0.1
		ticks=$((ticks + 1))
	done
	if kill -0 "$pid" 2>/dev/null; then
		kill "$pid" 2>/dev/null || true
		wait "$pid" 2>/dev/null || true
		status=124
	else
		wait "$pid" || status=$?
	fi
	return "$status"
}

# Succeeds when version $1 is lower than version $2, both written 1.2.3.
version_lt() {
	awk -v a="$1" -v b="$2" 'BEGIN {
		split(a, x, "."); split(b, y, ".")
		for (i = 1; i <= 3; i++) {
			if (x[i] + 0 < y[i] + 0) exit 0
			if (x[i] + 0 > y[i] + 0) exit 1
		}
		exit 1
	}'
}

# Prints the version in the Info.plist of the app $1.
app_version() {
	defaults read "$1/Contents/Info" CFBundleShortVersionString
}

# Prints the process id of the app $1 itself (not its rclone), or nothing when it is not running.
app_pid() {
	local executable
	executable=$(defaults read "$1/Contents/Info" CFBundleExecutable)
	pgrep -f "$1/Contents/MacOS/$executable\$" | head -n 1 || true
}

# Prints how macOS treats the running app: Foreground (in the Dock), UIElement (menu bar only) or nothing.
app_policy() {
	local asn
	asn=$(lsappinfo find "bundleid=$APP_ID" 2>/dev/null || true)
	case $asn in
		*ASN:*) ;;
		*) return 0 ;;
	esac
	lsappinfo info "$asn" 2>/dev/null | grep -Eo 'Foreground|UIElement|BackgroundOnly' | head -n 1 || true
}

# Succeeds while caffeinate holds the process of the app $1 awake, which it does while a transfer is queued or running.
caffeinating() {
	pgrep -f "caffeinate -i -w $(app_pid "$1")" >/dev/null 2>&1
}

# Succeeds when launch.sh recorded the app's process and that process is gone: the app crashed or quit by itself.
app_vanished() {
	local pid
	pid=$(state_get app_pid)
	[ -n "$pid" ] && ! kill -0 "$pid" 2>/dev/null
}

# Waits up to $1 seconds for the app $2 to run and prints its process id; prints nothing if it never does.
wait_for_app() {
	local pid='' ticks=0
	while [ -z "$pid" ] && [ "$ticks" -lt "$1" ]; do
		pid=$(app_pid "$2")
		if [ -z "$pid" ]; then
			sleep 1
			ticks=$((ticks + 1))
		fi
	done
	printf '%s' "$pid"
}

# Sends the signal $1 (STOP or CONT) to the rclone of the app $2, which freezes or resumes whatever transfer it is running.
signal_rclone() {
	pkill -"$1" -f "$2/Contents/MacOS/rclone" 2>/dev/null || true
}

# Succeeds when the check $1 was already recorded as passed in this run, which shows that what it needed works here.
worked_before() {
	grep -q "\"id\":\"$1\",\"status\":\"passed\"" "$MC_OUT/results.jsonl" 2>/dev/null
}

# Succeeds when every rclone of the app $1 is stopped: the transfer it moves cannot go on.
rclone_held() {
	local pid found=no
	for pid in $(pgrep -f "$1/Contents/MacOS/rclone" 2>/dev/null); do
		found=yes
		case $(ps -o state= -p "$pid" 2>/dev/null) in
			T*) ;;
			*) return 1 ;;
		esac
	done
	[ "$found" = yes ]
}

# Slows the rclone of the app $1 by letting it run for $2 seconds (0.05 by default) in every second, so that a transfer
# lasts long enough to be looked at. stop_throttle ends it and lets the rclone go.
throttle_rclone() {
	stop_throttle "$1"
	(
		while :; do
			signal_rclone CONT "$1"
			/bin/sleep "${2:-0.05}"
			signal_rclone STOP "$1"
			/bin/sleep 0.95
		done
	) >/dev/null 2>&1 &
	state_set throttle_pid "$!"
}

# Ends the slowing of throttle_rclone, if it runs, and resumes the rclone of the app $1.
stop_throttle() {
	local pid
	pid=$(state_get throttle_pid)
	if [ -n "$pid" ]; then
		kill "$pid" 2>/dev/null || true
		state_set throttle_pid ''
		# A STOP sent by the loop in its last instant must not outlive it.
		/bin/sleep 0.3
		signal_rclone CONT "$1"
	fi
}

# Prints how many kilobytes the throwaway storage holds.
bucket_kb() {
	du -sk "$MC_WORK/bucket/mc-bucket" | cut -f1
}

# Sleeps a second at a time for as long as the command $2... succeeds (with a ! first, for as long as it fails), for at most
# $1 seconds. What the command says is not shown; the caller looks at the result afterwards.
wait_while() {
	local seconds=$1 ticks=0 negate=no
	shift
	if [ "$1" = '!' ]; then
		negate=yes
		shift
	fi
	while [ "$ticks" -lt "$seconds" ]; do
		if [ "$negate" = yes ]; then
			if "$@" >/dev/null 2>&1; then break; fi
		else
			if ! "$@" >/dev/null 2>&1; then break; fi
		fi
		sleep 1
		ticks=$((ticks + 1))
	done
}

# Stops the app $1 and its rclone, waiting for them to be gone.
stop_app() {
	pkill -TERM -f "$1/Contents/MacOS/" 2>/dev/null || true
	wait_while 20 pgrep -f "$1/Contents/MacOS/"
	pkill -KILL -f "$1/Contents/MacOS/" 2>/dev/null || true
}
