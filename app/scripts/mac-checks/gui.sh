#!/usr/bin/env bash
# Drives an app's windows through System Events and cliclick; sourced after lib.sh, never run.
# Every helper returns 0 when it did its work, 1 when the thing it waited for never came, 3 when macOS refuses to let a
# script drive windows and 4 when the driver cannot do it (the element or the process is not there). DETAIL then says why.

AX_SCRIPT="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)/ax.applescript"
# What the last failed ax said; a file, since ax mostly runs in a subshell that cannot hand a variable back.
AX_ERROR_FILE="$MC_WORK/ax.error"
DETAIL=''

# Succeeds when the probe found that System Events may drive windows on this runner.
ax_allowed() {
	[ "$(state_get ax)" = allowed ]
}

# Runs one command of ax.applescript and prints what it says; see the codes at the top of this file. A transient error of
# System Events (a lost connection, say) is tried again twice, since it says nothing about the app; a refusal, an element
# that is not there and a call that gave no answer in time are not.
ax() {
	local tries=0 status
	while :; do
		status=0
		ax_once "$@" && return 0 || status=$?
		tries=$((tries + 1))
		case $(ax_error) in
			*'ax: not found'* | *'gave no answer'*) return "$status" ;;
		esac
		if [ "$status" -eq 3 ] || [ "$tries" -ge 3 ]; then
			return "$status"
		fi
		sleep 1
	done
}

# One try of ax.
ax_once() {
	local status=0 error
	run_limited "${AX_TIMEOUT:-90}" osascript "$AX_SCRIPT" "$@" || status=$?
	cat "$LIMITED_OUT"
	error=$(cat "$LIMITED_ERR")
	rm -f "$LIMITED_OUT" "$LIMITED_ERR"
	if [ "$status" -eq 0 ]; then
		case $1 in
			dump | dumpall | rect | row | find | press | pressall | presslast | window | green) state_set "window_read_${AX_BUNDLE:-$APP_ID}" yes ;;
		esac
		return 0
	fi
	if [ "$status" -eq 124 ]; then
		error="System Events gave no answer within ${AX_TIMEOUT:-90} s"
	fi
	printf '%s' "$error" >"$AX_ERROR_FILE"
	DETAIL="$error"
	classify "$error"
}

# Prints what the last failed ax said.
ax_error() {
	cat "$AX_ERROR_FILE" 2>/dev/null || true
}

# Reads the dump (the verb $1, or the front window's) and tries again twice when a read fails, since one transient error
# of System Events says nothing about the app; a refusal (code 3) is not tried again.
read_dump() {
	local tries=0 status
	while :; do
		status=0
		ax "${1:-${AX_DUMP:-dump}}" && return 0 || status=$?
		tries=$((tries + 1))
		if [ "$status" -eq 3 ] || [ "$tries" -ge 3 ]; then
			return "$status"
		fi
		sleep 1
	done
}

# Returns the code for something that cannot be seen: 1 (the app is wrong) once a window of the process was read in this
# run, so that System Events does work here, and 4 (the driver cannot) before that.
unseen() {
	if [ "$(state_get "window_read_${AX_BUNDLE:-$APP_ID}")" = yes ]; then
		return 1
	fi
	return 4
}

# Turns what a failed osascript said into a code: 3 when macOS refuses, 4 when the driver cannot read the process, its
# window or its menu bar, and, once a window of that process has been read, 1 for a button or field that is not on it.
classify() {
	case $1 in
		*-25211* | *-1743* | *-25204* | *'not allowed assistive'* | *'not authorized'* | *'Not authorized'*) return 3 ;;
		*'ax: not found: process'*) return 4 ;;
		*'ax: not found: menu bar item'*)
			# The window was read, so System Events works on this app: an app with no menu bar item is a finding.
			if [ "$(state_get "window_read_${AX_BUNDLE:-$APP_ID}")" = yes ]; then
				return 1
			fi
			return 4
			;;
		*'ax: not found: window'*)
			# A window that had been read and then went missing is a finding, unless the script itself closed it.
			if [ "$(state_get "window_read_${AX_BUNDLE:-$APP_ID}")" = yes ] && [ "${closed:-no}" != yes ]; then
				return 1
			fi
			return 4
			;;
		*'ax: not found'*)
			if [ "$(state_get "window_read_${AX_BUNDLE:-$APP_ID}")" = yes ]; then
				return 1
			fi
			return 4
			;;
	esac
	return 1
}

# Succeeds when the dump $1 has an element whose name, title, description or value is $2 (exactly, or containing it with $3 = contains).
# A line without a rectangle (the last field) is an element that was not read, and counts for nothing.
dump_has() {
	printf '%s\n' "$1" | awk -F'\t' -v label="$2" -v mode="${3:-exact}" '
		$7 == "" { next }
		{
			for (i = 2; i <= 6; i++) {
				if (mode == "exact" && $i == label) found = 1
				if (mode == "contains" && index($i, label) > 0) found = 1
			}
		}
		END { exit !found }'
}

# Succeeds when the dump $1 has an element labelled $2 (as dump_has does) that was not read: a line without a rectangle.
dump_has_unread() {
	printf '%s\n' "$1" | awk -F'\t' -v label="$2" -v mode="${3:-exact}" '
		$7 != "" { next }
		{
			for (i = 2; i <= 6; i++) {
				if (mode == "exact" && $i == label) found = 1
				if (mode == "contains" && index($i, label) > 0) found = 1
			}
		}
		END { exit !found }'
}

# Keeps the dump $1 under the name $2 in the results, with the throwaway secrets and the throwaway recovery words blanked.
# Nothing is kept while MC_NO_SHOTS is set: the words may be on the screen, and a dump that was read before they were
# known cannot be blanked.
keep_dump() {
	local dump=$1
	if [ -n "${MC_NO_SHOTS:-}" ]; then
		return 0
	fi
	if [ -n "${S3_SECRET:-}" ]; then
		dump=${dump//"$S3_SECRET"/***}
	fi
	if [ -n "${SVC_PASSWORD:-}" ]; then
		dump=${dump//"$SVC_PASSWORD"/***}
	fi
	printf '%s\n' "$dump" | awk -F'\t' -v OFS='\t' -v words="$(state_get words | tr '\n' ' ')" '
		BEGIN { n = split(words, list, " "); for (i = 1; i <= n; i++) blank[list[i]] = 1 }
		{
			for (f = 1; f <= NF; f++) {
				count = split($f, tokens, " ")
				out = ""
				for (t = 1; t <= count; t++) out = out (t > 1 ? " " : "") (tokens[t] in blank ? "***" : tokens[t])
				$f = out
			}
			print
		}' >"$MC_OUT/ax/$2.txt"
}

# Waits up to $2 seconds (30 by default) for an element labelled $1 (exactly, or containing it with $3 = contains).
# AX_DUMP=dumpall in front of the call reads every window of the app instead of the front one.
wait_for() {
	local label=$1 seconds=${2:-30} mode=${3:-exact} end dump='' status
	end=$(( $(date +%s) + seconds ))
	while :; do
		status=0
		dump=$(ax "${AX_DUMP:-dump}") || status=$?
		if [ "$status" -eq 3 ]; then
			DETAIL='System Events refused the window read'
			return 3
		fi
		if [ "$status" -eq 0 ] && dump_has "$dump" "$label" "$mode"; then
			return 0
		fi
		if [ "$(date +%s)" -ge "$end" ]; then
			break
		fi
		sleep 1
	done
	keep_dump "$dump" "missing-$(printf '%s' "$label" | tr -c 'A-Za-z0-9' '-')"
	shot "missing"
	DETAIL="\"$label\" did not appear within ${seconds}s"
	if [ "$status" -ne 0 ]; then
		DETAIL="$DETAIL, and the last read failed: $(ax_error)"
	fi
	if [ "$status" -eq 4 ]; then
		return 4
	fi
	return 1
}

# Succeeds when an element labelled $1 is on the window right now.
is_shown() {
	local dump
	dump=$(ax "${AX_DUMP:-dump}") || return 1
	dump_has "$dump" "$1" "${2:-exact}"
}

# Waits up to $2 seconds (30 by default) for the element labelled $1 to leave the window: a dump that was read and lacks
# it. A read that fails is not a label that is gone, and one that keeps failing fails the wait.
wait_gone() {
	local end dump status
	end=$(( $(date +%s) + ${2:-30} ))
	while :; do
		status=0
		dump=$(ax "${AX_DUMP:-dump}") || status=$?
		if [ "$status" -eq 3 ]; then
			DETAIL='System Events refused the window read'
			return 3
		fi
		# An element that was not read is not one that is gone.
		if [ "$status" -eq 0 ] && ! dump_has "$dump" "$1" "${3:-exact}" && ! dump_has_unread "$dump" "$1" "${3:-exact}"; then
			return 0
		fi
		if [ "$(date +%s)" -ge "$end" ]; then
			if [ "$status" -ne 0 ]; then
				DETAIL="the window could not be read for ${2:-30}s: $(ax_error)"
			else
				DETAIL="\"$1\" was still there after ${2:-30}s"
			fi
			return 1
		fi
		sleep 1
	done
}

# Prints the status line under the list in the dump $1, such as "3 archives, 130 MB", or nothing while it is not shown.
dump_status() {
	printf '%s\n' "$1" | awk -F'\t' '
		$7 == "" { next }
		$1 == "AXStaticText" {
			for (i = 2; i <= 6; i++) if ($i ~ /^[0-9]+ archives?, /) { print $i; exit }
		}'
}

# Prints how many archives the status line under the list says there are, or nothing while it is not shown.
archive_total() {
	local dump line
	dump=$(ax dump) || return 0
	line=$(dump_status "$dump")
	printf '%s' "${line%% *}"
}

# Presses the button labelled $1.
press() {
	ax press "$1" >/dev/null
}

# Opens Settings from its gear and selects its page $1 in the sidebar: Account, Storage or App.
open_settings() {
	press 'Settings' || return $?
	settings_page "$1"
}

# Selects the page $1 of the open Settings (Account, Storage or App) by its tab, which Radix shows as a radio button; only the
# selected page is in the window.
settings_page() {
	wait_for "$1" 30 || return $?
	press "$1"
}

# Types $1 into the focused field.
type_text() {
	ax type "$1" >/dev/null
}

# Presses the key $1: tab, return or escape.
press_key() {
	ax key "$1" >/dev/null
}

# Presses the key combination $1, written like cmd+v.
press_chord() {
	ax chord "$1" >/dev/null
}

# Waits up to $1 seconds for the app to be the one in the foreground.
wait_front() {
	local ticks=0 front
	while [ "$ticks" -lt "$1" ]; do
		run_limited 20 osascript -e 'tell application "System Events" to get bundle identifier of first application process whose frontmost is true' || true
		front=$(tr -d '\n' <"$LIMITED_OUT")
		rm -f "$LIMITED_OUT" "$LIMITED_ERR"
		if [ "$front" = "$APP_ID" ]; then
			return 0
		fi
		sleep 1
		ticks=$((ticks + 1))
	done
	return 1
}

# Brings the app to the front and confirms it is there, since a click on a window of an app that is not in front can
# do nothing but bring it forward.
ensure_front() {
	ax front >/dev/null || return $?
	wait_front 10 || {
		DETAIL='the app would not come to the front'
		return 1
	}
}

# Clicks with the mouse at the middle of the element labelled $1, which also focuses a field whose label wraps it.
click_label() {
	local rect x y w h status=0
	rect=$(ax rect "$1") || status=$?
	if [ "$status" -ne 0 ]; then
		DETAIL="\"$1\" is not on the window"
		return "$status"
	fi
	click_rect "$rect"
}

# Clicks at the middle of the rectangle $1, written "x y w h", after bringing the app to the front.
click_rect() {
	local x y w h
	ensure_front || return $?
	read -r x y w h <<<"$1"
	cliclick "c:$((x + w / 2)),$((y + h / 2))"
}

# Prints "x y w h", the role and the text of the list row of the archive $1: a row is one leaf whose text starts with the
# name and goes on with its date, size and kind; the name alone in the Transfers popover is narrower and is not it.
row_of() {
	ax row "$1"
}

# Clicks the list row of the archive $1.
click_row() {
	local out
	out=$(row_of "$1") || {
		DETAIL="no list row of \"$1\" is readable: $(ax_error)"
		unseen
		return $?
	}
	click_rect "${out%%$'\t'*}"
}

# Reads the address of the account service, the mail catcher and the throwaway account of this run from service.env, which
# service.sh wrote: SVC_URL, SVC_MAIL_API, SVC_EMAIL and SVC_PASSWORD.
service_env() {
	# shellcheck source=/dev/null
	source "$MC_WORK/service.env"
}

# Points the Sign in screen at the account service of this run through "Own server": the toggle, the address, "Use this
# server", and the line that names it. A Mac that already uses it is left as it is. The line that says the certificate is
# not valid is a finding of its own.
use_own_server() {
	local dump end url_seen=no
	service_env
	dump=$(ax dump) || return $?
	if dump_has "$dump" "Using your own server: $SVC_URL" || dump_has "$dump" "Using your own server: ${SVC_URL#https://}"; then
		return 0
	fi
	if ! dump_has "$dump" 'Server address'; then
		press 'Own server' || return $?
		wait_for 'Server address' 15 || return $?
	fi
	click_label 'Server address' || return $?
	type_text "$SVC_URL" || return $?
	press 'Use this server' || return $?
	end=$(( $(date +%s) + 45 ))
	while [ "$(date +%s)" -lt "$end" ]; do
		dump=$(ax dump) || dump=''
		if dump_has "$dump" 'Using your own server' contains; then
			url_seen=yes
			break
		fi
		if dump_has "$dump" "The server's certificate is not valid."; then
			shot own-server-certificate
			DETAIL="the app refuses the certificate of $SVC_URL although the System keychain trusts its authority"
			return 1
		fi
		sleep 1
	done
	if [ "$url_seen" != yes ]; then
		shot own-server-missing
		DETAIL="after Use this server the line \"Using your own server\" did not appear within 45 s"
		return 1
	fi
	if ! dump_has "$dump" "${SVC_URL#https://}" contains; then
		DETAIL="the Own server line does not name the service ${SVC_URL#https://}"
		return 1
	fi
}

# Waits up to $3 seconds for the code mailed to $1 after the time $2 (seconds since the epoch), and prints it.
mailed_code() {
	local end code
	end=$(( $(date +%s) + $3 ))
	while :; do
		if code=$("$HERE/mail-code.sh" "$1" "$2" 2>/dev/null); then
			printf '%s\n' "$code"
			return 0
		fi
		if [ "$(date +%s)" -ge "$end" ]; then
			return 1
		fi
		sleep 2
	done
}

# Types the code mailed to $1 after the time $2 into the Code field and goes on: the step may move on by itself once the
# last digit is typed, and Continue is pressed when it does not. $3 is what the next screen shows.
enter_mailed_code() {
	local code
	code=$(mailed_code "$1" "$2" 90) || {
		DETAIL="no mail with a code reached $1 within 90 s"
		return 1
	}
	click_label 'Code' || return $?
	type_text "$code" || return $?
	if ! wait_for "$3" 8; then
		press 'Continue' || return $?
		wait_for "$3" 60 || return $?
	fi
}

# Fills the four connection fields with the throwaway storage, the first of which has the focus after a click.
fill_connection() {
	click_label 'S3 address' || return $?
	type_text "$S3_ADDR" && press_key tab && type_text "$S3_BUCKET" && press_key tab &&
		type_text "$S3_KEY" && press_key tab && type_text "$S3_SECRET"
}

# Opens a Finder window on the folder $1, drags its item $2 into the app's window and waits for the dialog titled $3;
# $4 = all selects everything in the window first, so that all of it is dragged together, and $5 is how many items Finder
# must then say are selected, or nothing is dragged and the answer is 4.
# The Finder window is closed again, since it would cover the first rows of the list.
drag_into_app() {
	local row app_window fx fy fw fh wx wy ww wh status=0 selected
	cat >"$MC_WORK/finder.applescript" <<'APPLESCRIPT'
on run argv
	tell application "Finder"
		activate
		set w to make new Finder window to (POSIX file (item 1 of argv) as alias)
		set bounds of w to {40, 60, 560, 380}
		set current view of w to list view
	end tell
end run
APPLESCRIPT
	run_limited 30 osascript "$MC_WORK/finder.applescript" "$1" || status=$?
	if [ "$status" -ne 0 ]; then
		DETAIL="Finder would not open the folder: $(cat "$LIMITED_ERR")"
		classify "$DETAIL"
		return $?
	fi
	sleep 2
	# A drag whose end was lost stays in the air over the app's window and then blocks Finder: it is cancelled with Escape,
	# and the drag tried once more.
	for _ in 1 2; do
		row=$(AX_BUNDLE=com.apple.finder ax rect "$2") || {
			DETAIL="$2 is not in the Finder window the driver can read"
			close_finder_windows
			return 4
		}
		app_window=$(ax window) || return $?
		read -r fx fy fw fh <<<"$row"
		read -r wx wy ww wh <<<"$app_window"
		if [ "${4:-}" = all ]; then
			AX_BUNDLE=com.apple.finder ax chord cmd+a >/dev/null || true
			sleep 1
			run_limited 20 osascript -e 'tell application "Finder" to count of (get selection)' || true
			selected=$(tr -d '\n' <"$LIMITED_OUT")
			rm -f "$LIMITED_OUT" "$LIMITED_ERR"
			if [ "$selected" != "${5:-}" ]; then
				DETAIL="Finder says ${selected:-nothing} items are selected, not ${5:-the number expected}"
				close_finder_windows
				return 4
			fi
		fi
		cliclick -w 60 "dd:$((fx + fw / 2)),$((fy + fh / 2))" "dm:$((fx + fw / 2 + 12)),$((fy + fh / 2 + 12))" \
			"dm:$((wx + ww - 160)),$((wy + wh - 160))" "w:600" "du:$((wx + ww - 160)),$((wy + wh - 160))"
		status=0
		wait_for "$3" 30 || status=$?
		if [ "$status" -eq 0 ] || [ "$status" -eq 3 ]; then
			break
		fi
		shot "drag-lost-$2"
		fact "drag_retry_$2" "the first drag of $2 did not land and was cancelled with Escape; it was tried once more"
		AX_BUNDLE=com.apple.finder ax key escape >/dev/null || true
		sleep 2
	done
	if [ "$status" -eq 0 ]; then
		shot "dialog-$2"
	elif [ "$status" -ne 3 ]; then
		DETAIL="no \"$3\" dialog after dragging $2 in: the drag did not reach the app"
		if worked_before gui.upload || drag_lands; then
			status=1
		else
			DETAIL="$DETAIL, and a drag between two Finder windows does not land either"
			status=4
		fi
	fi
	close_finder_windows
	return "$status"
}

# Succeeds when this driver's drag lands somewhere else than in the app: a file dragged from one Finder window into
# another must arrive in the other's folder. Tried once; with it proved, a drag that does not reach the app is the app's.
drag_lands() {
	local row fx fy fw fh
	case $(state_get drag_proof) in
		yes) return 0 ;;
		no) return 1 ;;
	esac
	mkdir -p "$MC_WORK/drag-a" "$MC_WORK/drag-b"
	rm -f "$MC_WORK/drag-a/probe.txt" "$MC_WORK/drag-b/probe.txt"
	printf 'probe\n' >"$MC_WORK/drag-a/probe.txt"
	cat >"$MC_WORK/finder-pair.applescript" <<'APPLESCRIPT'
on run argv
	tell application "Finder"
		activate
		-- The window with the file is made last: it is the front one, which is the one the driver reads.
		set b to make new Finder window to (POSIX file (item 2 of argv) as alias)
		set bounds of b to {480, 60, 900, 340}
		set current view of b to list view
		set a to make new Finder window to (POSIX file (item 1 of argv) as alias)
		set bounds of a to {40, 60, 440, 340}
		set current view of a to list view
	end tell
end run
APPLESCRIPT
	state_set drag_proof no
	run_limited 30 osascript "$MC_WORK/finder-pair.applescript" "$MC_WORK/drag-a" "$MC_WORK/drag-b" || {
		close_finder_windows
		return 1
	}
	sleep 2
	row=$(AX_BUNDLE=com.apple.finder ax rect probe.txt) || {
		close_finder_windows
		return 1
	}
	read -r fx fy fw fh <<<"$row"
	cliclick -w 40 "dd:$((fx + fw / 2)),$((fy + fh / 2))" "dm:$((fx + fw / 2 + 12)),$((fy + fh / 2 + 12))" \
		"dm:690,250" "w:300" "du:690,250"
	wait_while 10 ! test -f "$MC_WORK/drag-b/probe.txt"
	close_finder_windows
	if [ -f "$MC_WORK/drag-b/probe.txt" ]; then
		state_set drag_proof yes
		return 0
	fi
	return 1
}

# Closes every Finder window.
close_finder_windows() {
	run_limited 30 osascript -e 'tell application "Finder" to close every window' || true
}

# Prints the width of the app's menu bar item, or nothing when it cannot be read.
tray_width() {
	local rect x y w h
	rect=$(ax tray) || return 0
	read -r x y w h <<<"$rect"
	printf '%s' "$w"
}

# Prints the percent the menu bar item shows beside its icon, nothing when it shows none, and fails when the item could
# not be read at all, which is not the same as showing none. The first readings are kept in the results.
tray_percent() {
	local info
	info=$(ax trayinfo) || return 1
	# The last field is the rectangle: a line without it is an item that was not read.
	if [ -z "$(printf '%s\n' "$info" | awk -F'\t' 'NF >= 7 && $7 != "" { print "read" }')" ]; then
		return 1
	fi
	if [ "$(wc -l <"$MC_OUT/ax/tray.txt" 2>/dev/null || echo 0)" -lt 60 ]; then
		printf '%s\n' "$info" >>"$MC_OUT/ax/tray.txt"
	fi
	printf '%s\n' "$info" | awk -F'\t' '
		{ for (i = 2; i <= 6; i++) if (match($i, /[0-9]+%/)) { print substr($i, RSTART, RLENGTH - 1); exit } }'
}

# Prints the 24 recovery words, one per line, read from the words screen: a number then its word, in order.
read_words() {
	local dump
	dump=$(ax dump) || return $?
	printf '%s\n' "$dump" | awk -F'\t' '
		$1 == "AXStaticText" {
			text = $5 != "" ? $5 : ($2 != "" ? $2 : ($3 != "" ? $3 : $4))
			count = split(text, parts, " ")
			for (i = 1; i <= count; i++) tokens[++total] = parts[i]
		}
		END {
			next_number = 1
			for (i = 1; i < total && next_number <= 24; i++) {
				if (tokens[i] == next_number && tokens[i + 1] ~ /^[a-z]+$/) {
					words[next_number++] = tokens[i + 1]
					i++
				}
			}
			if (next_number != 25) exit 1
			for (i = 1; i <= 24; i++) print words[i]
		}'
}

# Waits up to $1 seconds for the app to show at least one window.
wait_for_window() {
	local ticks=0 count
	while [ "$ticks" -lt "$1" ]; do
		count=$(ax windows 2>/dev/null || echo 0)
		if [ "${count:-0}" -ge 1 ]; then
			return 0
		fi
		sleep 1
		ticks=$((ticks + 1))
	done
	DETAIL="no window after $1 s"
	return 1
}

# Records the step $1 from the code of the command that follows: 0 passed, 3 and 4 not seen, anything else failed.
# The detail is what the command put in DETAIL and the code is left in STEP_STATUS; the first refusal makes every later
# step not seen, and so does anything a script sets GUI_BLOCKED to. An app whose process is gone is a failure, never
# a step that was not seen.
run_step() {
	local id=$1 status=0
	shift
	STEP_STATUS=0
	if app_vanished && [ -z "${VANISHED:-}" ]; then
		VANISHED=1
		GUI_BLOCKED='not reached: the app is no longer running'
		STEP_STATUS=1
		record "$id" failed "the app's process $(state_get app_pid) is gone: it crashed or quit before this step"
		return 0
	fi
	if [ -n "${GUI_BLOCKED:-}" ]; then
		STEP_STATUS=4
		record "$id" not_seen "$GUI_BLOCKED"
		return 0
	fi
	DETAIL=''
	"$@" || status=$?
	if [ "$status" -ne 0 ] && [ -z "$DETAIL" ]; then
		DETAIL=$(ax_error)
	fi
	if app_vanished; then
		VANISHED=1
		GUI_BLOCKED='not reached: the app is no longer running'
		status=99
		DETAIL="the app's process $(state_get app_pid) is gone: it crashed or quit during this step. $DETAIL"
	fi
	# shellcheck disable=SC2034
	STEP_STATUS=$status
	case $status in
		0) record "$id" passed "$DETAIL" ;;
		3)
			record "$id" not_seen "macOS refused to let the script drive windows: $DETAIL"
			GUI_BLOCKED="not reached: macOS refused to let the script drive windows"
			;;
		4) record "$id" not_seen "the driver could not do it: $DETAIL" ;;
		*) record "$id" failed "$DETAIL" ;;
	esac
}

# Runs the step $1 as run_step does, and when it did not pass makes every step after it not seen ("not reached: $1 did not
# pass"). What a pass leads to is for the caller to do, from STEP_STATUS.
run_gate() {
	run_step "$@"
	if [ "$STEP_STATUS" -ne 0 ]; then
		GUI_BLOCKED="not reached: $1 did not pass"
	fi
}
