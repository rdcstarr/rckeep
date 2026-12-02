#!/usr/bin/env bash
# Drives the checks that need archives in the library, through System Events and cliclick, against the throwaway storage
# drive.sh connected: the green button (beta 14.1), Cmd+V into the Secret Key field (9.1), an upload of a small file, of a
# folder and of a large zip with the percent beside the menu bar icon and the question Cmd+Q and the menu bar's Quit
# ask while the zip is held in flight (9.2), Finder's icons in the list (12.1), the download of the folder and of the zip,
# the delete with its confirmation, and logging out then signing in again to the same storage (7.1, 18.1).
# What macOS refuses to let a script do is recorded as not seen; a step whose expected result is wrong fails.
# Usage: app/scripts/mac-checks/flows.sh   (after drive.sh, TAG in the environment)
set -euo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
# shellcheck source=lib.sh
source "$HERE/lib.sh"
# shellcheck source=gui.sh
source "$HERE/gui.sh"
require_tag

app=$(state_get app)
product=$(defaults read "$app/Contents/Info" CFBundleName)
# The files to upload.
FLOWS="$MC_WORK/flows"
# The Keychain service the app keeps its connection under, and what the delete alert says under its title.
KEYCHAIN_SERVICE=Rckeep
DELETE_TEXT='It is removed from the storage on every Mac and cannot be brought back.'
# How far each part of the flow got, which the steps after it depend on.
note_ok=no
tree_ok=no
dragged=no
large_ok=no
frozen=no
held_note=''
hold_ready=no
panel_seen=no
question_rect=''
hold_before=0
hold_name=''
library_kept=no
kept_before=no
percent_seen=no
logged_out=no
icons_ready=no
total_before=0
large_before=0
tray_idle=''
listed_before=''
names_before=''

STEPS='beta.14.1.green-button-disabled beta.14.1.no-zoom-on-double-click beta.9.1.paste-secret
	beta.7.1.upload-small beta.7.1.upload-folder beta.7.1.drag-large beta.9.2.tray-percent
	beta.7.1.upload-large beta.9.2.tray-percent-clears beta.12.1.icon-folder
	beta.12.1.icon-zip beta.12.1.icon-pdf beta.7.1.download-folder beta.7.1.download-zip beta.7.1.delete-asks
	beta.7.1.delete-removes beta.18.1.log-out beta.18.1.keychain-cleared beta.7.1.sign-in-again beta.7.1.join-with-words
	beta.9.1.reopen beta.6.4.cancelled-waiting-releases-awake beta.9.1.tray-reopens-anywhere beta.9.2.tray-quit-asks beta.9.2.cmd-q-asks
	beta.9.2.quit-confirmed'

# Records every step as not seen, for a reason that is not the app's.
skip_all() {
	local id
	for id in $STEPS; do
		record "$id" not_seen "$1"
	done
	exit 0
}

# Lets the app's rclone go if a step slowed or held it, and records as failed every step this script stopped before.
finish() {
	local status=$? id
	stop_throttle "$app"
	if [ "$frozen" = yes ]; then
		signal_rclone CONT "$app"
	fi
	if [ "$status" -ne 0 ]; then
		for id in $STEPS; do
			if ! grep -q "\"id\":\"$id\"" "$MC_OUT/results.jsonl" 2>/dev/null; then
				record "$id" failed "the script stopped with exit $status before this step"
			fi
		done
	fi
}
# A step that timed out is ended with TERM; exiting on it lets finish run, so nothing stays slowed and every step is listed.
trap 'exit 143' TERM INT
trap finish EXIT

if ! ax_allowed; then
	skip_all 'System Events may not drive windows on this runner (see the probe)'
fi
if [ "$(state_get gui_connected)" != yes ]; then
	skip_all 'no storage was connected through the window, so there is no library to drive'
fi
if ! command -v cliclick >/dev/null 2>&1; then
	skip_all 'cliclick is not installed on this runner'
fi
if [ ! -f "$MC_WORK/s3.env" ]; then
	skip_all 'the throwaway storage was not started'
fi
set -a
# shellcheck source=/dev/null
source "$MC_WORK/s3.env"
set +a

# Prints the SHA-256 and the path of every file under the folder $1, sorted by path.
sums_of() {
	(cd "$1" && find . -type f -exec shasum -a 256 {} + | LC_ALL=C sort -k2)
}

# Makes the files to upload: a small file, a folder of a few levels, and a zip of 200 MB of random bytes that compression cannot shrink, two of 300 MB in a folder of their own for the queue check, two of 60 MB to hold in the quit checks and a folder of 40 files of 5 MB to quit over.
make_fixtures() {
	local name
	rm -rf "$FLOWS" "$MC_WORK/flows-src"
	mkdir -p "$FLOWS/mc-tree/sub/deeper" "$MC_WORK/flows-src" || return 1
	printf '%%PDF-1.4\nthrowaway\n' >"$FLOWS/mc-note.pdf" || return 1
	dd if=/dev/urandom of="$FLOWS/mc-tree/blob.bin" bs=1048576 count=24 2>/dev/null || return 1
	printf 'one\n' >"$FLOWS/mc-tree/sub/note.txt" || return 1
	dd if=/dev/urandom of="$FLOWS/mc-tree/sub/deeper/data.bin" bs=1048576 count=3 2>/dev/null || return 1
	mkdir -p "$FLOWS/mc-quit-tree" || return 1
	for name in $(seq 1 40); do
		dd if=/dev/urandom of="$FLOWS/mc-quit-tree/file-$name.bin" bs=1048576 count=5 2>/dev/null || return 1
	done
	mkdir -p "$MC_WORK/queue" || return 1
	for name in mc-queue-1 mc-queue-2; do
		dd if=/dev/urandom of="$MC_WORK/queue/$name.bin" bs=1048576 count=300 2>/dev/null || return 1
	done
	for name in mc-hold-tray mc-hold-chord; do
		dd if=/dev/urandom of="$FLOWS/$name.bin" bs=1048576 count=60 2>/dev/null || return 1
	done
	dd if=/dev/urandom of="$MC_WORK/flows-src/blob.bin" bs=1048576 count=200 2>/dev/null || return 1
	(cd "$MC_WORK/flows-src" && zip -0 -q "$FLOWS/mc-big.zip" blob.bin) || return 1
	rm -rf "$MC_WORK/flows-src"
	sums_of "$FLOWS/mc-tree" >"$MC_WORK/tree.sums"
}
make_fixtures || skip_all 'the files to upload could not be made on this runner'

# Keeps what the app shows now, every window of it, under the name $1, for whoever reads the artifacts.
diag() {
	local dump
	if ! dump=$(ax dumpall 2>/dev/null); then
		printf '%s\n' "dumpall failed: $(ax_error)" >>"$MC_OUT/ax/diag-errors.txt"
		dump=$(ax dump 2>/dev/null) || return 0
	fi
	keep_dump "$dump" "$1"
}

# Keeps every line of the front window that has the text $1 anywhere, under the name $2.
diag_find() {
	local found
	found=$(ax find "$1" 2>/dev/null) || return 0
	keep_dump "$found" "$2"
}

# Empties the Transfers popover of finished rows, so that what it says next is about the transfer started next.
clear_transfers() {
	if ! is_shown 'Clear list' && is_shown 'Transfers'; then
		press 'Transfers' || true
		wait_while 5 ! is_shown 'Clear list'
	fi
	if is_shown 'Clear list'; then
		press 'Clear list' || true
	fi
	return 0
}

# Prints the status line under the list, such as "3 archives, 130 MB", or nothing while it is not shown.
status_line() {
	local dump
	dump=$(ax dump) || return 0
	dump_status "$dump"
}

# Drags the item $1 of the staging folder into the app and answers its dialog, titled $2; $3 = asis uploads a folder as
# it is; $4 = slow slows the upload down from the moment it starts, since the storage is local and takes it in seconds,
# slower does it ten times more.
begin_upload() {
	clear_transfers
	total_before=$(archive_total)
	total_before=${total_before:-0}
	drag_into_app "$FLOWS" "$1" "$2" || return $?
	if [ "${3:-}" = asis ]; then
		# The name field ends in ".zip" while the folder is to be zipped, which tells whether the radio took.
		if is_shown '.zip'; then
			click_label 'As it is' || return $?
			wait_gone '.zip' 15 || {
				DETAIL='"As it is" was clicked but the name field still ends in .zip: the folder would be zipped'
				return 1
			}
		else
			click_label 'As it is' || return $?
		fi
	fi
	wait_gone 'Checking the name…' 30 || return $?
	press 'Upload' || return $?
	if [ "${4:-}" = slow ]; then
		throttle_rclone "$app"
	elif [ "${4:-}" = slower ]; then
		throttle_rclone "$app" 0.01
	fi
	wait_gone "$2" 30 || {
		DETAIL="the \"$2\" dialog did not close after Upload"
		return 1
	}
}

# Sees that the list has a row of exactly the archive $1 and that its text, which goes on with the date and the size,
# ends with $2 as its kind.
check_row() {
	local out text
	out=$(row_of "$1") || {
		DETAIL="the list has no row of exactly \"$1\" after the upload: $(ax_error)"
		diag "no-row-$1"
		diag_find "$1" "find-$1"
		unseen
		return $?
	}
	if [ "$library_kept" = no ]; then
		library_kept=yes
		diag library-after-upload
	fi
	text=${out#*$'\t'}
	text=${text#*$'\t'}
	case $text in
		*"$2")  ;;
		*)
			DETAIL="the row of $1 reads '$text', which does not end with $2 as its kind"
			diag_find "$1" "find-$1"
			return 1
			;;
	esac
}

# Waits up to $3 seconds for the upload of $1 to end verified and for the list to count it ($2 archives were listed
# before), then sees its row: the exact name and $4 as its kind.
wait_uploaded() {
	local end dump line total verified opened=no status
	end=$(( $(date +%s) + $3 ))
	while :; do
		status=0
		dump=$(read_dump) || status=$?
		if [ "$status" -eq 3 ]; then
			DETAIL='System Events refused the window read'
			return 3
		fi
		if [ "$status" -eq 0 ]; then
			if dump_has "$dump" 'Failed' contains; then
				keep_dump "$dump" "upload-failed-$1"
				DETAIL="the upload of $1 failed"
				return 1
			fi
			if dump_has "$dump" 'Cancelled'; then
				keep_dump "$dump" "upload-cancelled-$1"
				DETAIL="the upload of $1 was cancelled"
				return 1
			fi
			line=$(dump_status "$dump")
			total=${line%% *}
			verified=no
			if dump_has "$dump" 'Uploaded and verified'; then
				verified=yes
			fi
			if [ "${total:-0}" -gt "$2" ]; then
				if [ "$verified" = yes ]; then
					shot "uploaded-$1"
					check_row "$1" "$4" || return $?
					DETAIL="$1 was reported as uploaded and verified, the list counts $total archives and its row says $4"
					return 0
				fi
				# The list counts the archive, so the transfer ended; the popover that says so may have closed.
				if [ "$opened" = no ]; then
					press 'Transfers' || true
					opened=yes
				fi
			fi
		fi
		if [ "$(date +%s)" -ge "$end" ]; then
			break
		fi
		sleep 2
	done
	shot "not-uploaded-$1"
	if [ "$status" -ne 0 ]; then
		DETAIL="the window could not be read at the end of $3 s: $(ax_error)"
	elif [ "${total:-0}" -gt "$2" ]; then
		DETAIL="the list counts $1 but the transfers never said \"Uploaded and verified\""
	else
		DETAIL="$1 was not reported as uploaded and verified within $3 s (the list says '${line:-nothing}')"
	fi
	return 1
}

# Sees that the window has no usable green button.
gui_green_button() {
	local buttons
	buttons=$(ax green) || return $?
	shot green-button
	if printf '%s\n' "$buttons" | grep -q ' true$'; then
		DETAIL="the window offers an enabled button: $(printf '%s' "$buttons" | tr '\n' ',')"
		return 1
	fi
	DETAIL="the zoom button is disabled: $(printf '%s' "$buttons" | tr '\n' ',')"
}

# Double-clicks the toolbar, where macOS would zoom a window that could be zoomed, and sees the window keep its place and size.
gui_no_zoom() {
	local before after wx wy ww wh ticks=0
	before=$(ax window) || return $?
	read -r wx wy ww wh <<<"$before"
	ensure_front || return $?
	cliclick "dc:$((wx + 280)),$((wy + 26))"
	while [ "$ticks" -lt 6 ]; do
		sleep 0.5
		after=$(ax window) || return $?
		if [ "$after" != "$before" ]; then
			DETAIL="a double click on the toolbar changed the window from '$before' to '$after'"
			return 1
		fi
		ticks=$((ticks + 1))
	done
	DETAIL="the window stayed at '$before' after a double click on the toolbar"
}

# Types something into the Secret Key field of the settings, then pastes: what the paste added must show.
paste_into_secret() {
	wait_for 'Show the secret key' 30 || return $?
	press 'Show the secret key' || return $?
	click_label 'Secret Key' || return $?
	type_text 'mc-typed-' || return $?
	if ! wait_for 'mc-typed-' 10 contains; then
		DETAIL='what is typed into the Secret Key field cannot be read back, so a paste could not be told'
		return 4
	fi
	press_chord cmd+v || return $?
	if wait_for "$1" 10 contains; then
		DETAIL='Cmd+V pasted the pasteboard into the Secret Key field'
		return 0
	fi
	DETAIL='Cmd+V pasted nothing into the Secret Key field: it holds only what was typed'
	return 1
}

# Puts a throwaway string on the pasteboard and pastes it into the Secret Key field of the settings with Cmd+V.
gui_paste_secret() {
	local decoy status=0
	decoy="mc-pasted-$(openssl rand -hex 6)"
	printf '%s' "$decoy" | pbcopy
	if [ "$(pbpaste)" != "$decoy" ]; then
		DETAIL='the pasteboard could not be filled'
		return 4
	fi
	open_settings Storage || return $?
	paste_into_secret "$decoy" || status=$?
	press 'Close' >/dev/null 2>&1 || press_key escape || true
	printf '' | pbcopy
	return "$status"
}

# Uploads the small file and sees it verified.
gui_upload_small() {
	begin_upload mc-note.pdf 'Upload a file' || return $?
	wait_uploaded mc-note.pdf "$total_before" 120 'PDF document' || return $?
	note_ok=yes
}

# Uploads the folder as it is, sees it verified and listed as a folder, and sees the original untouched.
gui_upload_folder() {
	begin_upload mc-tree 'Upload a folder' asis || return $?
	wait_uploaded mc-tree "$total_before" 240 'Folder' || return $?
	if [ "$(sums_of "$FLOWS/mc-tree")" != "$(cat "$MC_WORK/tree.sums")" ]; then
		DETAIL='mc-tree was uploaded and verified, but the original folder on this Mac changed'
		return 1
	fi
	tree_ok=yes
	DETAIL="$DETAIL; the original folder is as it was"
}

# Holds the transfer where it is by stopping the rclone that moves its bytes, so that what is asked meanwhile is about a
# transfer that cannot end, and says in held_note whether that worked; the app's own process and window go on.
freeze_transfer() {
	stop_throttle "$app"
	signal_rclone STOP "$app"
	if rclone_held "$app"; then
		frozen=yes
		held_note='the transfer was held'
	else
		frozen=no
		held_note='no stopped rclone could be found, so the transfer was not held'
	fi
}

# Lets the transfer go on.
release_transfer() {
	stop_throttle "$app"
	signal_rclone CONT "$app"
	frozen=no
}

# Starts the large zip uploading, slowed down, noting how wide the menu bar item is before anything runs.
gui_drag_large() {
	tray_idle=$(tray_width)
	begin_upload mc-big.zip 'Upload a file' '' slow || return $?
	large_before=$total_before
	dragged=yes
	DETAIL='the large zip was dragged in and its upload started, slowed down'
}

# Sees the overall percent appear beside the menu bar icon while the zip uploads and rise above the first one read, with
# the upload slowed down until it has, then holds the transfer there.
gui_tray_percent() {
	local end percent='' width wide=no reads=0 status first='' kb0 kb1
	if [ "$dragged" != yes ]; then
		DETAIL='no upload is running'
		return 4
	fi
	kb0=$(bucket_kb)
	end=$(( $(date +%s) + 150 ))
	while [ "$(date +%s)" -lt "$end" ]; do
		status=0
		percent=$(tray_percent) || status=$?
		if [ "$status" -eq 0 ]; then
			reads=$((reads + 1))
			if [ -n "$percent" ] && [ -z "$first" ]; then
				first=$percent
			fi
			if [ -n "$percent" ] && [ "$percent" -gt "$first" ]; then
				break
			fi
		fi
		width=$(tray_width)
		if [ -n "$tray_idle" ] && [ "${width:-0}" -gt $((tray_idle + 8)) ]; then
			wide=yes
		fi
		sleep 1
	done
	freeze_transfer
	kb1=$(bucket_kb)
	if [ -n "$percent" ] && [ "$percent" -gt "$first" ]; then
		percent_seen=yes
		shot tray-percent
		DETAIL="the menu bar item showed ${first:-0}% at first and $percent% later while the zip uploaded ($held_note)"
		return 0
	fi
	if [ "$reads" -eq 0 ]; then
		DETAIL="the menu bar item could not be read: $(ax_error)"
		if worked_before beta.9.1.tray-item; then
			return 1
		fi
		return 4
	fi
	if [ -n "$first" ]; then
		DETAIL="the menu bar item showed $first% and never rose in 150 s of upload (the storage went from $kb0 to $kb1 kB; $held_note)"
		return 1
	fi
	if [ "$wide" = yes ]; then
		DETAIL="the menu bar item grew wider than its idle $tray_idle (a title is drawn), but System Events does not expose its text ($held_note)"
		return 4
	fi
	DETAIL="no percent, not even 0%, and no wider item appeared beside the menu bar icon while the zip uploaded ($held_note)"
	return 1
}

# Starts a small upload slowed down and holds it, so that there is a transfer to quit over; once.
ensure_held_transfer() {
	if [ "$hold_ready" = yes ]; then
		return 0
	fi
	hold_name=mc-hold-$1.bin
	begin_upload "$hold_name" 'Upload a file' '' slow || return $?
	hold_before=$total_before
	wait_while 30 ! caffeinating "$app"
	freeze_transfer
	hold_ready=yes
}

# Keeps what the app and the system say about its end: crash reports and the last lines of its log.
capture_crash() {
	mkdir -p "$MC_OUT/crash"
	find "$HOME/Library/Logs/DiagnosticReports" -maxdepth 1 -name 'rckeep*' -mmin -15 -exec cp {} "$MC_OUT/crash/" \; 2>/dev/null || true
	run_limited 60 log show --last 3m --style compact --predicate 'process BEGINSWITH[c] "rckeep"' || true
	tail -n 60 "$LIMITED_OUT" >"$MC_OUT/ax/app-log.txt" 2>/dev/null || true
	rm -f "$LIMITED_OUT" "$LIMITED_ERR"
}

# The process that shows a question of an app that has no window to hang it from (a CFUserNotification), and its bundle.
ALERT_OWNER=UserNotificationCenter
ALERT_BUNDLE=com.apple.UserNotificationCenter

# Prints every window on screen as the window server knows it, "x y w h layer process-id owner" per line, and fails when
# the window server cannot be asked. The list does not depend on accessibility.
screen_windows() {
	local status=0
	run_limited 30 osascript -l JavaScript "$HERE/cg-windows.js" || status=$?
	if [ "$status" -eq 0 ]; then
		cat "$LIMITED_OUT"
		cp "$LIMITED_OUT" "$MC_OUT/ax/screen-windows.txt"
	fi
	rm -f "$LIMITED_OUT" "$LIMITED_ERR"
	return "$status"
}

# Prints "x y w h" of every window of the question's process that is of a question's size, 200 to 400 points wide and
# 150 to 350 high, and, with the file $1 given, is not on its list of windows. Fails when the list cannot be read, which
# is not the same as an empty answer.
question_windows() {
	local list
	list=$(screen_windows) || return 1
	if [ -n "${1:-}" ]; then
		list=$(printf '%s\n' "$list" | grep -vxF -f "$1" || true)
	fi
	printf '%s\n' "$list" | awk -v owner="$ALERT_OWNER" 'index($0, owner) > 0 && $3 >= 200 && $3 <= 400 && $4 >= 150 && $4 <= 350 { print $1, $2, $3, $4 }'
}

# Whether the dump $1 of the question's process is the app's question: its title, "Quit <product>?", is in it.
is_our_question() {
	dump_has "$1" "Quit $product?"
}

# Answers the app's question with Keep open, through System Events of the process that shows it and, when that cannot
# press it, with a click where the button is; the rectangle of the question is $1, "x y w h". Only called once its title
# was read, so that a question of somebody else is never answered.
dismiss_question() {
	local x y w h
	if AX_BUNDLE=$ALERT_BUNDLE ax pressall 'Keep open' >/dev/null 2>&1; then
		return 0
	fi
	read -r x y w h <<<"$1"
	cliclick "c:$((x + w * 27 / 100)),$((y + h - 30))"
}

# Presses the Quit button of the app's question by a click where it is, the right one of its two buttons; the rectangle of
# the question is $1, "x y w h". Only called once the title of the question was read.
dismiss_quit() {
	local x y w h
	read -r x y w h <<<"$1"
	cliclick "c:$((x + w * 73 / 100)),$((y + h - 30))"
}

# Closes the app's question left over from a step before, so that the next one is the only one. A window of the
# question's process that is not the app's question (its title is not in what System Events reads) is left alone.
clear_leftover_question() {
	local rect list dump ticks=0
	while [ "$ticks" -lt 10 ]; do
		list=$(question_windows) || return 0
		rect=$(printf '%s\n' "$list" | head -n 1)
		if [ -z "$rect" ]; then
			return 0
		fi
		dump=$(AX_BUNDLE=$ALERT_BUNDLE ax dumpall 2>/dev/null) || return 0
		if ! is_our_question "$dump"; then
			return 0
		fi
		dismiss_question "$rect"
		sleep 1
		ticks=$((ticks + 1))
	done
}

# Waits up to 30 seconds for the new question windows (not on the list $1) to be gone, which needs lists that were read.
wait_question_gone() {
	local ticks=0 reads=0 now
	while [ "$ticks" -lt 30 ]; do
		if now=$(question_windows "$1"); then
			reads=$((reads + 1))
			if [ -z "$now" ]; then
				return 0
			fi
		fi
		sleep 1
		ticks=$((ticks + 1))
	done
	if [ "$reads" -eq 0 ]; then
		DETAIL='the window server could not be asked whether the question went'
	else
		DETAIL='the question stayed on screen after Keep open'
	fi
	return 1
}

# Asks to quit the way $1 says, chord (Cmd+Q) or tray (the menu bar item's Quit), and waits for the app's question: a new
# window of the process that shows it (not on the list of windows in the file $2), read as "Quit <product>?" with both
# its buttons. Leaves the rectangle of the question in question_rect. An unreadable
# question is not seen, never passed.
raise_quit_question() {
	local rect x y w h items='' ticks=0 end alert list status=0 dump ours unreadable other
	if [ "$1" = chord ]; then
		press_chord cmd+q || return $?
	else
		rect=$(ax tray) || {
			DETAIL="no menu bar item is readable for the app: $(ax_error)"
			unseen
			return $?
		}
		read -r x y w h <<<"$rect"
		cliclick "rc:$((x + w / 2)),$((y + h / 2))"
		while [ "$ticks" -lt 10 ] && ! printf '%s\n' "$items" | grep -qx "Quit $product"; do
			items=$(ax trayitems 2>/dev/null) || items=''
			ticks=$((ticks + 1))
			sleep 1
		done
		ax trayclick "Quit $product" >/dev/null || {
			press_key escape || true
			DETAIL="the menu bar item's menu offers no \"Quit $product\" the driver can press: $(printf '%s' "$items" | tr '\n' '|')"
			unseen
			return $?
		}
	fi
	end=$(( $(date +%s) + 45 ))
	alert=''
	ours=no
	unreadable=no
	other=no
	while [ "$(date +%s)" -lt "$end" ]; do
		status=0
		list=$(question_windows "$2") || status=$?
		alert=$(printf '%s\n' "$list" | head -n 1)
		if [ -n "$alert" ]; then
			if dump=$(AX_BUNDLE=$ALERT_BUNDLE ax dumpall 2>/dev/null); then
				if is_our_question "$dump"; then
					ours=yes
					break
				fi
				other=yes
			else
				unreadable=yes
			fi
		fi
		if app_vanished; then
			break
		fi
		sleep 1
	done
	if [ "$ours" != yes ]; then
		if [ -z "$alert" ] && [ "$status" -ne 0 ]; then
			DETAIL='the window server could not be asked for the windows on screen'
			return 4
		fi
		shot no-quit-question
		keep_dump "$(cat "$MC_OUT/ax/screen-windows.txt" 2>/dev/null)" "screen-windows-$1"
		if [ "$other" = yes ]; then
			DETAIL="the quit was asked and new windows of $ALERT_OWNER came, none of them \"Quit $product?\""
			return 1
		fi
		if [ "$unreadable" = yes ]; then
			DETAIL="a new window of $ALERT_OWNER came after the quit, but System Events cannot read it (see the screenshot), so it is not known to be the app's question and it is left alone"
			return 4
		fi
		DETAIL="the quit was asked and no new window of $ALERT_OWNER came within 45 s"
		if app_vanished; then
			capture_crash
			if grep -q 'App termination approved' "$MC_OUT/ax/app-log.txt" 2>/dev/null; then
				DETAIL="$DETAIL; the system log shows the app delegate approved the termination at once (applicationShouldTerminate: YES)"
			fi
		fi
		return 1
	fi
	shot quit-question
	diag_alert "$1"
	if ! dump_has "$dump" 'Keep open' || ! dump_has "$dump" 'Quit'; then
		DETAIL="the question \"Quit $product?\" is read but a button is missing: Keep open and Quit are both needed"
		return 1
	fi
	question_rect=$alert
}

# Clicks the menu bar item at several places across its width, with the window closed and a transfer held, so that its
# percent is drawn beside the icon, and sees the window come back from each of them. The window is back when it ends.
gui_tray_reopens_anywhere() {
	local status=0
	ensure_held_transfer tray || return $?
	click_across_tray || status=$?
	if ! wait_for_window 1; then
		open "$app"
		wait_for_window 15 || true
	fi
	DETAIL=$across_detail
	return "$status"
}

# The clicks of gui_tray_reopens_anywhere; says in across_detail what came of them. Nothing passes unless the percent is
# drawn and the window was seen closed before the click.
click_across_tray() {
	local part rect x y w h ticks count dead='' tried=''
	for part in 8 30 50 70 92; do
		if [ -z "$(tray_percent)" ]; then
			across_detail="no percent is drawn beside the icon, so there is no wider item to click ($held_note)"
			return 4
		fi
		ax close >/dev/null || {
			across_detail="the window could not be closed: $(ax_error)"
			return 4
		}
		ticks=0
		count=''
		while [ "$ticks" -lt 10 ] && [ "$count" != 0 ]; do
			sleep 1
			count=$(ax windows 2>/dev/null) || count=''
			ticks=$((ticks + 1))
		done
		if [ -z "$count" ]; then
			across_detail="the windows of the app could not be counted: $(ax_error)"
			return 4
		fi
		if [ "$count" != 0 ]; then
			across_detail="the window count is '$count' ten seconds after the close button"
			return 1
		fi
		rect=$(ax tray) || {
			across_detail="no menu bar item is readable for the app: $(ax_error)"
			return 4
		}
		read -r x y w h <<<"$rect"
		tried="$tried $part%"
		cliclick "c:$((x + w * part / 100)),$((y + h / 2))"
		if ! wait_for_window 8; then
			dead="$dead $part%"
			open "$app"
			if ! wait_for_window 15; then
				across_detail="a click at$dead of the item's width showed no window, and neither did opening the app again"
				return 1
			fi
		fi
	done
	if [ -n "$dead" ]; then
		across_detail="with the percent beside the icon ($w points wide), a click at$dead of its width showed no window (of$tried)"
		return 1
	fi
	across_detail="with the percent beside the icon ($w points wide) and the window seen closed before each, a click at each of$tried of its width showed the window again"
}

# Asks to quit the way $1 says, chord (Cmd+Q) or tray (the menu bar item's Quit), over a held transfer. The question
# must be a window that was not on screen before, of the process that shows it, with its title and both buttons read
# through System Events; an unreadable one is not seen, never passed. Keep open is answered, the transfer is let go, and
# it must end "Uploaded and verified": a Keep open that quit or cancelled fails. An app that quit is started again.
ask_to_quit() {
	local pid alert baseline
	ensure_held_transfer "$1" || return $?
	if ! caffeinating "$app"; then
		if [ "$frozen" = yes ]; then
			DETAIL='the transfer is held but no longer keeps the Mac awake: it is not running'
			diag held-not-running
			return 1
		fi
		DETAIL="the transfer is not running and could not be held ($held_note)"
		return 4
	fi
	clear_leftover_question
	baseline=$(mktemp "$MC_WORK/screen.XXXXXX")
	screen_windows >"$baseline" || {
		DETAIL="the window server could not be asked for the windows on screen: $(cat "$LIMITED_ERR" 2>/dev/null)"
		return 4
	}
	pid=$(app_pid "$app")
	raise_quit_question "$1" "$baseline" || return $?
	alert=$question_rect
	AX_BUNDLE=$ALERT_BUNDLE ax pressall 'Keep open' >/dev/null || dismiss_question "$alert"
	wait_question_gone "$baseline" || return 1
	rm -f "$baseline"
	if [ "$(app_pid "$app")" != "$pid" ]; then
		DETAIL='the app is gone although Keep open was pressed'
		return 1
	fi
	if ! caffeinating "$app"; then
		DETAIL='the transfer no longer holds the Mac awake after Keep open'
		return 1
	fi
	release_transfer
	wait_uploaded "$hold_name" "$hold_before" 240 'BIN file' || {
		DETAIL="after Keep open the transfer did not end well: $DETAIL"
		hold_ready=no
		return 1
	}
	hold_ready=no
	DETAIL="the app put a question window of $ALERT_OWNER on screen, read as \"Quit $product?\" with Keep open and Quit; Keep open closed it, the app stayed (process $pid), and the transfer ended uploaded and verified once let go"
}

# Keeps what System Events reads of the question's process, under the name quit-alert-$1.
diag_alert() {
	local dump
	dump=$(AX_BUNDLE=$ALERT_BUNDLE ax dumpall 2>/dev/null) || {
		printf 'the question could not be read: %s\n' "$(ax_error)" >>"$MC_OUT/ax/diag-errors.txt"
		return 0
	}
	keep_dump "$dump" "quit-alert-$1"
}

# Presses Cmd+Q while a transfer is held.
gui_cmd_q() {
	ask_to_quit chord
}

# Sets the run right after a quit step: an app that quit is started again and may be driven again by the next step.
recover_app() {
	local pid
	if app_vanished; then
		open "$app"
		pid=$(wait_for_app 30 "$app")
		state_set app_pid "$pid"
		VANISHED=''
		GUI_BLOCKED=''
		hold_ready=no
		frozen=no
		wait_for_window 60 || true
		return 0
	fi
	release_transfer
	hold_ready=no
}

# Waits up to $2 seconds for one upload to end verified and the list to count one archive more than $1; no name is
# looked for, since which of the two files came first is not known.
wait_one_uploaded() {
	local end dump line total status
	end=$(( $(date +%s) + $2 ))
	while :; do
		status=0
		dump=$(read_dump) || status=$?
		if [ "$status" -eq 0 ]; then
			if dump_has "$dump" 'Failed' contains || dump_has "$dump" 'Cancelled'; then
				DETAIL='the transfer failed or was cancelled'
				return 1
			fi
			line=$(dump_status "$dump")
			total=${line%% *}
			if [ "${total:-0}" -gt "$1" ] && dump_has "$dump" 'Uploaded and verified'; then
				return 0
			fi
		fi
		if [ "$(date +%s)" -ge "$end" ]; then
			DETAIL="no transfer ended uploaded and verified within $2 s (the list says '${line:-nothing}')"
			return 1
		fi
		sleep 2
	done
}

# One transfer runs, a second waits, the second is cancelled, the first ends: nothing may hold the Mac awake any more.
gui_queue_awake() {
	local status before dump waiting other
	if [ "$hold_ready" = yes ]; then
		release_transfer
	fi
	clear_transfers
	before=$(archive_total)
	before=${before:-0}
	# Both files are dropped together, so that the second dialog follows the first at once: with one drop each the first
	# transfer, on a local storage, is over before the second starts.
	drag_into_app "$MC_WORK/queue" mc-queue-1.bin 'Upload a file' all 2 || return $?
	if ! wait_for '1 of 2' 15; then
		DETAIL='two files were selected in Finder and dropped, but the dialog does not say "1 of 2"'
		skip_dialogs
		return 1
	fi
	wait_gone 'Checking the name…' 30 || {
		status=$?
		skip_dialogs
		return "$status"
	}
	press 'Upload' || {
		status=$?
		skip_dialogs
		return "$status"
	}
	throttle_rclone "$app"
	wait_for '2 of 2' 30 || {
		DETAIL='the second dialog of the two files did not follow the first'
		skip_dialogs
		release_transfer
		return 1
	}
	wait_gone 'Checking the name…' 30 || {
		status=$?
		skip_dialogs
		release_transfer
		return "$status"
	}
	press 'Upload' || {
		status=$?
		skip_dialogs
		release_transfer
		return "$status"
	}
	wait_gone '2 of 2' 30 || {
		status=$?
		skip_dialogs
		release_transfer
		return "$status"
	}
	if ! wait_for 'Waiting' 30; then
		diag queue-not-waiting
		status=0
		dump=$(read_dump) || status=$?
		if [ "$status" -ne 0 ]; then
			DETAIL="the window could not be read to tell whether a transfer waits: $(ax_error)"
			release_transfer
			return 4
		fi
		if dump_has "$dump" 'Uploaded and verified'; then
			DETAIL='the first transfer was over before the second was started, so no transfer waited'
			release_transfer
			return 4
		fi
		release_transfer
		if caffeinating "$app"; then
			DETAIL='the first transfer still runs and holds the Mac awake, yet the second is not shown waiting: the app does not queue'
			return 1
		fi
		DETAIL='neither a waiting transfer nor a finished one is shown, and nothing holds the Mac awake'
		return 4
	fi
	# From here the first transfer is held, so that it cannot end while the second is being cancelled.
	freeze_transfer
	shot queue-waiting
	dump=$(read_dump) || {
		DETAIL="the transfers could not be read before the cancel: $(ax_error)"
		release_transfer
		return 4
	}
	waiting=$(printf '%s\n' "$dump" | awk -F'\t' '
		$7 == "" { next }
		$1 == "AXStaticText" && $2 == "Waiting" { print previous; exit }
		$1 == "AXStaticText" { previous = $2 }')
	case $waiting in
		mc-queue-1.bin) other=mc-queue-2.bin ;;
		mc-queue-2.bin) other=mc-queue-1.bin ;;
		*)
			DETAIL="the waiting row names '$waiting', not one of the two files"
			release_transfer
			return 4
			;;
	esac
	# The rows of the Transfers popover are in the order of the queue: the waiting one is the last, and so is its Cancel.
	ax presslast 'Cancel' >/dev/null || {
		status=$?
		release_transfer
		return "$status"
	}
	if ! wait_for 'Cancelled' 30; then
		release_transfer
		DETAIL='the waiting transfer was cancelled but its row does not say so'
		return 1
	fi
	if ! caffeinating "$app"; then
		release_transfer
		DETAIL='cancelling the waiting transfer let the Mac sleep while the first transfer still runs'
		return 1
	fi
	# The cancelled row says "Cancelled" too, which would pass for the first transfer's end: it goes before the first goes on.
	press 'Clear list' || {
		status=$?
		release_transfer
		DETAIL="the cancelled row could not be cleared: $DETAIL"
		return "$status"
	}
	wait_gone 'Cancelled' 15 || {
		status=$?
		release_transfer
		return "$status"
	}
	release_transfer
	wait_one_uploaded "$before" 240 || {
		DETAIL="the first transfer did not end well after the second was cancelled: $DETAIL"
		return 1
	}
	# The one that waited is the one that is gone, and the one that ran is the one that is listed.
	row_of "$other" >/dev/null || {
		DETAIL="$other, the transfer that was running, is not in the list: the cancel hit the wrong one"
		unseen
		return $?
	}
	if row_of "$waiting" >/dev/null 2>&1; then
		DETAIL="$waiting, the transfer that was cancelled while it waited, is in the list"
		return 1
	fi
	wait_while 15 caffeinating "$app"
	if caffeinating "$app"; then
		DETAIL='15 s after the last transfer ended a caffeinate of the app still holds the Mac awake'
		return 1
	fi
	DETAIL="$other ran, $waiting waited and was cancelled, $other ended verified and is listed, $waiting is not, and no caffeinate of the app is left"
}

# Presses Skip on every upload dialog still open, so that a step that stops early leaves none behind.
skip_dialogs() {
	local ticks=0
	while [ "$ticks" -lt 3 ] && is_shown 'Skip'; do
		press 'Skip' || true
		sleep 1
		ticks=$((ticks + 1))
	done
}

# Sees the window come back when the app is opened again with its window closed, with no second process.
gui_reopen() {
	local pid count ticks=0 shown
	pid=$(app_pid "$app")
	ax close >/dev/null || return $?
	while [ "$ticks" -lt 10 ]; do
		shown=$(ax windows 2>/dev/null) || shown=''
		if [ "$shown" = 0 ]; then
			break
		fi
		sleep 1
		ticks=$((ticks + 1))
	done
	if [ "$shown" != 0 ]; then
		DETAIL="the window count is '$shown' ten seconds after the close button, so there is nothing to open again"
		return 1
	fi
	closed=yes
	open "$app"
	wait_for_window 30 || {
		closed=no
		DETAIL="opening the app again with its window closed did not show the window: $DETAIL"
		return 1
	}
	closed=no
	wait_front 10 || {
		DETAIL='the window came back but the app is not in front'
		return 1
	}
	count=$(pgrep -f "$app/Contents/MacOS/$(defaults read "$app/Contents/Info" CFBundleExecutable)\$" | grep -c . || true)
	if [ "$count" -ne 1 ] || [ "$(app_pid "$app")" != "$pid" ]; then
		DETAIL="opening the app again left $count processes of it, the first being $(app_pid "$app") (it was $pid)"
		return 1
	fi
	shot reopened-by-open
	DETAIL="with the window closed, opening the app again showed the window in front, and it is still the one process $pid"
}

# Quits from the menu bar and presses Quit in the question while a folder of many files uploads: the app ends, nothing of
# it keeps running, the storage is back at its earlier size (what was written is removed, which an upload that has no
# manifest yet would not show in the list), and after a new start the library has the earlier archives and not the
# cancelled one.
gui_quit_confirmed() {
	local pid baseline names='' name line_before line_after ticks=0 kb_before kb_grown kb_after
	line_before=$(status_line)
	if [ -z "$line_before" ]; then
		DETAIL='the list is not on screen, so what it holds before the quit cannot be noted'
		unseen
		return $?
	fi
	for name in mc-folder.zip mc-note.pdf mc-tree mc-big.zip; do
		if row_of "$name" >/dev/null 2>&1; then
			names="$names $name"
		fi
	done
	kb_before=$(bucket_kb)
	begin_upload mc-quit-tree 'Upload a folder' asis slower || return $?
	# Several of its files must be in the storage before Quit, or the cleanup has nothing to show.
	kb_grown=$kb_before
	while [ "$ticks" -lt 120 ] && [ "$kb_grown" -lt $((kb_before + 20000)) ]; do
		sleep 1
		kb_grown=$(bucket_kb)
		ticks=$((ticks + 1))
	done
	if [ "$kb_grown" -lt $((kb_before + 20000)) ]; then
		DETAIL="the storage grew from $kb_before to $kb_grown kB in 120 s, less than four of the files, so there is nothing for Quit to clean up"
		release_transfer
		return 4
	fi
	# Held from here: the folder must not be able to finish while the question opens.
	freeze_transfer
	if [ "$frozen" != yes ]; then
		DETAIL="the upload could not be held ($held_note), so it might end before Quit is pressed"
		release_transfer
		return 4
	fi
	if ! caffeinating "$app"; then
		DETAIL='the upload was over before the quit was asked, so there was no transfer to cancel'
		release_transfer
		return 4
	fi
	clear_leftover_question
	baseline=$(mktemp "$MC_WORK/screen.XXXXXX")
	screen_windows >"$baseline" || {
		DETAIL='the window server could not be asked for the windows on screen'
		release_transfer
		return 4
	}
	pid=$(app_pid "$app")
	raise_quit_question tray "$baseline" || {
		ticks=$?
		release_transfer
		return "$ticks"
	}
	AX_BUNDLE=$ALERT_BUNDLE ax pressall 'Quit' >/dev/null || dismiss_quit "$question_rect"
	# At once: the cleanup after Quit has 15 s, and a held or slowed rclone would not finish it.
	release_transfer
	wait_while 20 kill -0 "$pid"
	if kill -0 "$pid" 2>/dev/null; then
		DETAIL="the app (process $pid) was still running 20 s after Quit was pressed in the question"
		return 1
	fi
	ticks=0
	while [ "$ticks" -lt 10 ] && { pgrep -f "caffeinate -i -w $pid" >/dev/null 2>&1 || pgrep -f "$app/Contents/MacOS/rclone" >/dev/null 2>&1; }; do
		sleep 1
		ticks=$((ticks + 1))
	done
	if pgrep -f "caffeinate -i -w $pid" >/dev/null 2>&1; then
		DETAIL='a caffeinate of the app was left running after it ended'
		recover_app
		return 1
	fi
	if pgrep -f "$app/Contents/MacOS/rclone" >/dev/null 2>&1; then
		DETAIL='an rclone of the app was left running after it ended'
		recover_app
		return 1
	fi
	kb_after=$(bucket_kb)
	recover_app
	if [ "$kb_after" -gt $((kb_before + 1024)) ]; then
		DETAIL="the storage held $kb_before kB before the upload, $kb_grown kB at Quit and still $kb_after kB after the app ended: the cancelled upload was not removed"
		return 1
	fi
	if ! wait_for 'Settings' 90; then
		DETAIL="after opening the app again its library is not shown: $DETAIL"
		return 1
	fi
	ticks=0
	while [ "$ticks" -lt 30 ]; do
		line_after=$(status_line)
		if [ -n "$line_after" ]; then
			break
		fi
		sleep 2
		ticks=$((ticks + 1))
	done
	for name in $names; do
		if ! row_of "$name" >/dev/null 2>&1; then
			DETAIL="after the quit and a new start $name is no longer listed"
			return 1
		fi
	done
	if row_of mc-quit-tree >/dev/null 2>&1; then
		DETAIL='the folder that was cancelled by the quit is listed after a new start'
		return 1
	fi
	if [ "$line_after" != "$line_before" ]; then
		DETAIL="the list said '$line_before' before the quit and says '${line_after:-nothing}' after a new start"
		return 1
	fi
	DETAIL="the process ended within 20 s of Quit and nothing of it was left running; the storage went $kb_before, $kb_grown at Quit, $kb_after kB after the end, and a new start lists '$line_after' as before, without the cancelled folder"
}

# Chooses Quit in the menu bar item's menu while the transfer is held.
gui_tray_quit() {
	ask_to_quit tray
}

# Lets the held transfer go on and sees it end verified.
gui_upload_large() {
	if [ "$dragged" != yes ]; then
		DETAIL='no upload was started'
		return 4
	fi
	release_transfer
	wait_uploaded mc-big.zip "$large_before" 420 'ZIP archive' || return $?
	large_ok=yes
	DETAIL="$DETAIL, after it had been held"
}

# Sees the percent leave the menu bar item when the queue is empty, which needs a read that worked and showed none.
gui_tray_clears() {
	local ticks=0 percent='' status=0
	if [ "$percent_seen" != yes ]; then
		DETAIL='no percent was seen beside the icon'
		return 4
	fi
	while [ "$ticks" -lt 30 ]; do
		status=0
		percent=$(tray_percent) || status=$?
		if [ "$status" -eq 0 ] && [ -z "$percent" ]; then
			DETAIL='the menu bar item was read and shows no percent with the queue empty'
			return 0
		fi
		sleep 1
		ticks=$((ticks + 1))
	done
	if [ "$status" -ne 0 ]; then
		DETAIL="the menu bar item could not be read after the queue emptied: $(ax_error)"
		unseen
		return $?
	fi
	DETAIL="the menu bar item still shows $percent% 30 s after the queue emptied"
	return 1
}

# Draws what macOS shows for a folder, a zip and a pdf, once.
render_references() {
	local kind
	mkdir -p "$MC_WORK/icons"
	for kind in folder zip pdf; do
		if [ -s "$MC_WORK/icons/ref-$kind.png" ]; then
			continue
		fi
		run_limited 60 osascript -l JavaScript "$HERE/icon-reference.js" "$kind" 16 "$MC_WORK/icons/ref-$kind.png" || {
			DETAIL="macOS would not draw its $kind icon: $(cat "$LIMITED_ERR")"
			classify "$DETAIL"
			return $?
		}
		printf '%s drawn the %s way\n' "$kind" "$(cat "$LIMITED_OUT")" >>"$MC_OUT/ax/icon-references.txt"
		cp "$MC_WORK/icons/ref-$kind.png" "$MC_OUT/shots/icon-reference-$kind.png"
	done
}

# Brings the list into view as it will be photographed: no Finder window over it, no popover, the app in front.
prepare_icons() {
	clear_transfers
	ensure_front || return $?
	render_references || return $?
	icons_ready=yes
}

# Succeeds when the three distances $1 (to the icon the row should show), $2 (to the nearest other Finder icon) and
# $3 (to the app's flat drawing) show the row has Finder's own icon. Measured on a runner (macOS 26, 1x display): the
# right icon is 4.4 to 4.9 away, the nearest other Finder icon 8.8 to 35.1 (a zip and a pdf are alike), the flat drawing
# 26.3 to 42.5, and a wrong reference 35.1 to 67.6; the limits are about three times the right one.
icon_is_finders() {
	awk -v s="$1" -v o="$2" -v f="$3" 'BEGIN { exit !(s <= 15 && s * 1.5 < o && s * 2 < f) }'
}

# Cuts the icon of the list row of the archive $1 out of the screen and tells whether it is Finder's own for the kind $2,
# and, as a control, that a reference of another kind does not pass for it; $3 says whether the archive was uploaded.
gui_icon() {
	local out rect x y w h left crop scores same other flat others='' kind wrong third cscores csame cother cflat refs=''
	if [ "$3" != yes ]; then
		DETAIL="$1 was not uploaded, so its row is not in the list"
		return 4
	fi
	if ! command -v python3 >/dev/null 2>&1; then
		DETAIL='python3 is not on this runner, so the pictures cannot be compared'
		return 4
	fi
	if [ "$icons_ready" != yes ]; then
		prepare_icons || return $?
	fi
	out=$(row_of "$1") || {
		DETAIL="no list row of \"$1\" is readable: $(ax_error)"
		unseen
		return $?
	}
	rect=${out%%$'\t'*}
	read -r x y w h <<<"$rect"
	# The icon is 16 points wide and starts 16 points inside the row, which is one leaf across the list. The cut is 6 points
	# wider on the left and 4 on the right, to find the placement.
	left=$((x + 16))
	crop="$MC_OUT/shots/icon-$2.png"
	rm -f "$crop"
	screencapture -x -R"$((left - 6)),$((y + h / 2 - 12)),26,24" "$crop" 2>/dev/null || true
	if [ ! -s "$crop" ]; then
		DETAIL='the screen could not be captured on this runner'
		return 4
	fi
	for kind in folder zip pdf; do
		if [ "$kind" != "$2" ]; then
			others="$others $kind"
		fi
	done
	wrong=${others# }
	wrong=${wrong%% *}
	third=${others##* }
	for kind in $others; do
		refs="$refs $MC_WORK/icons/ref-$kind.png"
	done
	# shellcheck disable=SC2086
	scores=$(python3 -I "$HERE/icon-match.py" "$crop" 26 "$2" 16 "$MC_WORK/icons/ref-$2.png" $refs 2>&1) || {
		DETAIL="the pictures could not be compared: $scores"
		return 1
	}
	read -r same other flat <<<"$scores"
	# The control: the same picture against a reference of another kind must not pass, or the comparison tells nothing.
	cscores=$(python3 -I "$HERE/icon-match.py" "$crop" 26 "$wrong" 16 "$MC_WORK/icons/ref-$wrong.png" "$MC_WORK/icons/ref-$2.png" "$MC_WORK/icons/ref-$third.png" 2>&1) || {
		DETAIL="the control comparison failed: $cscores"
		return 1
	}
	read -r csame cother cflat <<<"$cscores"
	if icon_is_finders "$csame" "$cother" "$cflat"; then
		DETAIL="the $1 picture passes for Finder's $wrong icon (distances $csame, $cother, $cflat), so it is that icon or the comparison cannot tell them apart; for the $2 icon the distances are $same, $other, $flat"
		return 1
	fi
	if icon_is_finders "$same" "$other" "$flat"; then
		DETAIL="$1 shows Finder's $2 icon: distance $same to it, $other to Finder's other icons, $flat to the app's flat drawing; against Finder's $wrong icon as a wrong reference it is $csame (and so fails)"
		return 0
	fi
	DETAIL="$1 does not clearly show Finder's $2 icon: distance $same to it, $other to Finder's other icons, $flat to the app's flat drawing (shots/icon-$2.png)"
	return 1
}

# Waits up to $1 seconds for the download to end: "Downloaded", or the offer to unpack that follows a zip.
wait_downloaded() {
	local end dump status
	end=$(( $(date +%s) + $1 ))
	while :; do
		status=0
		dump=$(read_dump) || status=$?
		if [ "$status" -eq 3 ]; then
			DETAIL='System Events refused the window read'
			return 3
		fi
		if [ "$status" -eq 0 ]; then
			if dump_has "$dump" 'Failed' contains; then
				keep_dump "$dump" download-failed
				DETAIL='the download failed'
				return 1
			fi
			if dump_has "$dump" 'Downloaded' || dump_has "$dump" 'Not now'; then
				return 0
			fi
		fi
		if [ "$(date +%s)" -ge "$end" ]; then
			DETAIL="the download did not end within $1 s"
			return 1
		fi
		sleep 2
	done
}

# Prints "x y w h" of every window on screen that is not on the list $1 and is as big as the open panel, 500 by 300
# points or more. Fails when the window server cannot be asked.
new_panel_windows() {
	local list
	list=$(screen_windows) || return 1
	printf '%s\n' "$list" | grep -vxF -f "$1" | awk '$3 >= 500 && $4 >= 300 { print $1, $2, $3, $4 }' || true
}

# Waits up to $2 seconds for the panel windows (not on the list $1) to be there ($3 = yes) or gone ($3 = no), asking the
# window server only. Fails when it could not be asked at all.
wait_panel() {
	local end now reads=0 present
	end=$(( $(date +%s) + $2 ))
	while :; do
		if now=$(new_panel_windows "$1"); then
			reads=$((reads + 1))
			present=no
			if [ -n "$now" ]; then
				present=yes
			fi
			if [ "$present" = "$3" ]; then
				return 0
			fi
		fi
		if [ "$(date +%s)" -ge "$end" ]; then
			break
		fi
		sleep 1
	done
	if [ "$reads" -eq 0 ]; then
		return 3
	fi
	return 1
}

# Cancels a panel that was not answered, with Escape twice: once for a sheet inside it, once for the panel.
cancel_panel() {
	press_key escape || true
	sleep 1
	press_key escape || true
}

# Answers the folder panel with the folder $1 by keys alone, since reading it through System Events does not answer: the
# panel is looked for through the window server ($2 is its list of windows from before the press), then Cmd+Shift+G, the
# path, Return and Return, each with a screenshot. Nothing of the app's windows is read meanwhile. Where the keys landed
# is told by the disk, by the caller.
answer_panel_blind() {
	local status=0
	panel_seen=no
	wait_panel "$2" 45 yes || status=$?
	if [ "$status" -eq 0 ]; then
		panel_seen=yes
	else
		# Not seeing a window does not mean there is no panel (a sheet may not be one of its own): the keys go all the same,
		# and the disk says whether they landed.
		shot no-panel-window
		sleep 5
	fi
	shot panel-open
	ensure_front || return $?
	press_chord cmd+shift+g || return $?
	sleep 2
	shot panel-goto
	type_text "$1" || return $?
	sleep 1
	shot panel-path
	press_key return || return $?
	sleep 3
	shot panel-navigated
	press_key return || return $?
	if [ "$panel_seen" = yes ]; then
		status=0
		wait_panel "$2" 30 no || status=$?
		if [ "$status" -eq 1 ]; then
			shot panel-stuck
			cancel_panel
			DETAIL='the folder panel stayed open after the keys'
			return 1
		fi
	else
		sleep 5
	fi
}

# Selects the archive $1, presses Download, answers the folder panel with the folder $2 by keys and waits up to $3
# seconds for the end. The panel is never read through System Events.
download_archive() {
	local baseline status=0 end
	rm -rf "$2"
	mkdir -p "$2"
	clear_transfers
	click_row "$1" || return $?
	baseline=$(mktemp "$MC_WORK/screen.XXXXXX")
	screen_windows >"$baseline" || {
		DETAIL='the window server could not be asked for the windows on screen'
		return 4
	}
	press 'Download' || return $?
	answer_panel_blind "$2" "$baseline" || status=$?
	rm -f "$baseline"
	if [ "$status" -ne 0 ]; then
		return "$status"
	fi
	# The disk first: nothing of the app's windows is read until something has arrived, because a panel that is still open
	# would not answer.
	end=$(( $(date +%s) + $3 ))
	wait_while "$3" ! test -e "$2/$1"
	if [ ! -e "$2/$1" ]; then
		shot nothing-arrived
		cancel_panel
		DETAIL="nothing named $1 arrived in the chosen folder within $3 s of the keys (it holds: $(find "$2" -mindepth 1 -maxdepth 1 | tr '\n' ' '))"
		return 1
	fi
	# What is left of the limit $3, counted from the keys, is what the end of the download may take.
	wait_downloaded $(( end - $(date +%s) )) || {
		status=$?
		DETAIL="$DETAIL; in the chosen folder: $(find "$2" -mindepth 1 -maxdepth 1 | tr '\n' ' ')"
		return "$status"
	}
}

# Succeeds when every file and folder of $1 carries the mark of something that came from elsewhere.
all_marked() {
	local path
	while IFS= read -r -d '' path; do
		if ! xattr -p com.apple.quarantine "$path" >/dev/null 2>&1; then
			DETAIL="$path carries no com.apple.quarantine"
			return 1
		fi
	done < <(find "$1" -not -type l -print0)
}

# Downloads the folder and sees it come back as the original was.
gui_download_folder() {
	if [ "$tree_ok" != yes ]; then
		DETAIL='the folder was not uploaded'
		return 4
	fi
	download_archive mc-tree "$MC_WORK/dl-tree" 240 || return $?
	if [ ! -d "$MC_WORK/dl-tree/mc-tree" ]; then
		DETAIL="no mc-tree folder arrived in the chosen folder: $(find "$MC_WORK/dl-tree" -mindepth 1 -maxdepth 1 | tr '\n' ' ')"
		return 1
	fi
	sums_of "$MC_WORK/dl-tree/mc-tree" >"$MC_WORK/dl-tree.sums"
	if ! cmp -s "$MC_WORK/dl-tree.sums" "$MC_WORK/tree.sums"; then
		DETAIL="the downloaded folder differs from the original: $(diff "$MC_WORK/tree.sums" "$MC_WORK/dl-tree.sums" | head -n 3 | tr '\n' ' ')"
		return 1
	fi
	all_marked "$MC_WORK/dl-tree/mc-tree" || return $?
	DETAIL="mc-tree arrived, marked as come from elsewhere, in the chosen folder with its $(wc -l <"$MC_WORK/tree.sums" | tr -d ' ') files, byte for byte, and its row says Downloaded (the panel was answered by keys alone; the window server saw it: $panel_seen)"
}

# Downloads the zip, sees the offer to unpack it, and sees the file come back as the original was.
gui_download_zip() {
	if [ "$large_ok" != yes ]; then
		DETAIL='the large zip was not uploaded'
		return 4
	fi
	download_archive mc-big.zip "$MC_WORK/dl-zip" 400 || return $?
	if ! wait_for 'Not now' 15; then
		DETAIL='the app did not offer to unpack the downloaded zip'
		return 1
	fi
	press 'Not now' || return $?
	wait_gone 'Not now' 15 || return $?
	if ! cmp -s "$FLOWS/mc-big.zip" "$MC_WORK/dl-zip/mc-big.zip"; then
		DETAIL='the downloaded zip is not byte for byte the original'
		return 1
	fi
	all_marked "$MC_WORK/dl-zip/mc-big.zip" || return $?
	DETAIL="mc-big.zip arrived, marked as come from elsewhere, in the chosen folder byte for byte, its row says Downloaded and the app offered to unpack it (the panel was answered by keys alone; the window server saw it: $panel_seen)"
}

# Selects the zip and presses Delete, and waits for the confirmation.
ask_to_delete() {
	click_row mc-big.zip || return $?
	press 'Delete' || return $?
	wait_for "$DELETE_TEXT" 15 || return $?
	shot delete-question
	diag delete-question
}

# Asks to delete the zip, answers Cancel, and sees it stay.
gui_delete_asks() {
	local listed after kb
	if [ "$large_ok" != yes ]; then
		DETAIL='the large zip was not uploaded'
		return 4
	fi
	clear_transfers
	listed=$(archive_total)
	if [ -z "$listed" ]; then
		DETAIL='the list does not say how many archives it holds, so a delete could not be told from a failed read'
		unseen
		return $?
	fi
	kb=$(bucket_kb)
	ask_to_delete || return $?
	ax presslast 'Cancel' >/dev/null || return $?
	wait_gone "$DELETE_TEXT" 15 || return $?
	after=$(archive_total)
	if [ -z "$after" ]; then
		DETAIL='after Cancel the list does not say how many archives it holds'
		unseen
		return $?
	fi
	if [ "$after" != "$listed" ] || [ "$(bucket_kb)" -lt $((kb - 1024)) ]; then
		DETAIL="the archive was removed although the question was answered with Cancel (the list went from $listed to $after)"
		return 1
	fi
	DETAIL="Delete asked first; Cancel left the archive in the list ($listed) and in the storage"
}

# Asks to delete the zip again, confirms, and sees the list and the storage lose it.
gui_delete_removes() {
	local listed kb end now
	if [ "$large_ok" != yes ]; then
		DETAIL='the large zip was not uploaded'
		return 4
	fi
	listed=$(archive_total)
	if [ -z "$listed" ]; then
		DETAIL='the list does not say how many archives it holds'
		unseen
		return $?
	fi
	kb=$(bucket_kb)
	ask_to_delete || return $?
	ax presslast 'Delete' >/dev/null || return $?
	end=$(( $(date +%s) + 60 ))
	while [ "$(date +%s)" -lt "$end" ]; do
		now=$(archive_total)
		if [ -n "$now" ] && [ "$now" -lt "$listed" ]; then
			if [ "$(bucket_kb)" -gt $((kb - 150000)) ]; then
				DETAIL="the list dropped to $now archives, but the storage still holds $(bucket_kb) kB of the $kb kB it held"
				return 1
			fi
			DETAIL="the list dropped to $now archives and the storage from $kb kB to $(bucket_kb) kB"
			return 0
		fi
		sleep 2
	done
	DETAIL="the archive was still listed 60 s after Delete was confirmed ($listed archives)"
	return 1
}

# Notes what the library holds, its status line and the rows of the archives it can read, and whether the Keychain has the
# item of the connection, before the Mac logs out ($1 says how, for the messages).
note_library() {
	local name
	clear_transfers
	listed_before=$(status_line)
	if [ -z "$listed_before" ]; then
		DETAIL="the list is not on screen, so what it holds before $1 cannot be noted"
		unseen
		return $?
	fi
	names_before=''
	for name in mc-folder.zip mc-note.pdf mc-tree mc-big.zip; do
		if row_of "$name" >/dev/null 2>&1; then
			names_before="$names_before $name"
		fi
	done
	if [ -z "$names_before" ]; then
		DETAIL="the list says '$listed_before' but no row of an archive can be read from it"
		unseen
		return $?
	fi
	if security find-generic-password -s "$KEYCHAIN_SERVICE" >/dev/null 2>&1; then
		kept_before=yes
	fi
}

# Logs out from Settings: the question is asked first and Cancel keeps the account, then Log out ends it and the app is on
# Sign in with nothing saved.
gui_log_out() {
	note_library 'logging out' || return $?
	open_settings Account || return $?
	wait_for 'Log out' 30 || return $?
	press 'Log out' || return $?
	wait_for 'Log out of the account?' 20 || return $?
	if ! is_shown 'This Mac forgets the account, its session and its storages. Nothing changes in your buckets or on your other Macs.'; then
		DETAIL='the question does not say what logging out forgets and what it leaves'
		return 1
	fi
	shot log-out-question
	diag log-out-question
	ax presslast 'Cancel' >/dev/null || return $?
	wait_gone 'Log out of the account?' 15 || return $?
	if ! is_shown 'Log out'; then
		DETAIL='Cancel in the question closed Settings or the account: Log out is no longer offered'
		return 1
	fi
	press 'Log out' || return $?
	wait_for 'Log out of the account?' 20 || return $?
	ax presslast 'Log out' >/dev/null || return $?
	state_set gui_connected no
	logged_out=yes
	wait_for 'Sign in to Rckeep' 60 || return $?
	shot logged-out
	DETAIL='Log out asked first, Cancel kept the account, and confirming it led back to Sign in'
}

# Waits up to a minute for the status line of the library, takes the picture named $1, and sees the list as it was noted by
# note_library: the same line and a row for each of the same archives. $2 is how the detail says when it was looked at ("after
# signing in again"). The line it read is left in LIST_AFTER; fails, with the detail, when anything differs.
list_matches_before() {
	local missing='' name ticks=0
	LIST_AFTER=''
	while [ "$ticks" -lt 30 ]; do
		LIST_AFTER=$(status_line)
		if [ -n "$LIST_AFTER" ]; then
			break
		fi
		sleep 2
		ticks=$((ticks + 1))
	done
	shot "$1"
	for name in $names_before; do
		if ! row_of "$name" >/dev/null 2>&1; then
			missing="$missing $name"
		fi
	done
	if [ "$LIST_AFTER" != "$listed_before" ] || [ -n "$missing" ]; then
		DETAIL="$2 the list says '${LIST_AFTER:-nothing}' and lacks:${missing:- nothing}; before it said '$listed_before'"
		return 1
	fi
}

# Signs in again with the password and a mailed code on the Mac that logged out: the same archives open without any
# storage detail typed.
gui_sign_in_again() {
	local since
	if [ "$logged_out" != yes ]; then
		DETAIL='this Mac did not log out of the account'
		return 4
	fi
	service_env
	use_own_server || return $?
	click_label 'Email' || return $?
	press_chord cmd+a
	type_text "$SVC_EMAIL" || return $?
	click_label 'Password' || return $?
	type_text "$SVC_PASSWORD" || return $?
	since=$(( $(date -u +%s) - 1 ))
	press 'Sign in' || return $?
	wait_for 'Check your email' 60 || return $?
	shot check-your-email
	enter_mailed_code "$SVC_EMAIL" "$since" 'Settings' || return $?
	state_set gui_connected yes
	list_matches_before signed-in-again 'after signing in again' || return $?
	DETAIL="the password and a mailed code opened the account's storage with nothing typed about it: $LIST_AFTER ($names_before )"
}

# Says what the window cannot show of joining with the words: nothing joins with them but a second storage in an account
# that meets a bucket already holding an archive.
record_join_with_words() {
	record beta.7.1.join-with-words not_seen "an account keeps one storage and a Mac that signs in receives it: joining a bucket that holds an archive of other words needs a second storage in an account, and the window run has one throwaway account with one storage; the Rust tests cover it"
}

# Sees the Keychain item of the connection gone after Log out, which needs it to have been there before. The own
# server that was chosen stays in it, and the app deletes an item with nothing else in it once its own server is chosen again.
gui_keychain_cleared() {
	if [ "$logged_out" != yes ]; then
		DETAIL='this Mac did not log out'
		return 4
	fi
	if [ "$kept_before" != yes ]; then
		DETAIL="no Keychain item of service $KEYCHAIN_SERVICE was found before the Mac logged out, so its going could not be seen"
		return 4
	fi
	DETAIL='the Keychain item of the connection was there before the Mac logged out and is gone after it'
	if security find-generic-password -s "$KEYCHAIN_SERVICE" >/dev/null 2>&1; then
		if ! is_shown 'Use the Rckeep server'; then
			press 'Own server' || return $?
		fi
		press 'Use the Rckeep server' || return $?
		wait_for 'Using the Rckeep server' 45 contains || return $?
		if security find-generic-password -s "$KEYCHAIN_SERVICE" >/dev/null 2>&1; then
			DETAIL='the Keychain item is still there after Log out and with the Rckeep server chosen again: it holds more than a server'
			return 1
		fi
		DETAIL='after Log out the Keychain item held the chosen server alone: it is gone with the Rckeep server chosen again'
	fi
}

run_step beta.14.1.green-button-disabled gui_green_button
run_step beta.14.1.no-zoom-on-double-click gui_no_zoom
run_step beta.9.1.paste-secret gui_paste_secret
run_step beta.7.1.upload-small gui_upload_small
run_step beta.7.1.upload-folder gui_upload_folder
run_step beta.7.1.drag-large gui_drag_large
run_step beta.9.2.tray-percent gui_tray_percent
run_step beta.7.1.upload-large gui_upload_large
run_step beta.9.2.tray-percent-clears gui_tray_clears
run_step beta.12.1.icon-folder gui_icon mc-tree folder "$tree_ok"
run_step beta.12.1.icon-zip gui_icon mc-big.zip zip "$large_ok"
run_step beta.12.1.icon-pdf gui_icon mc-note.pdf pdf "$note_ok"
run_step beta.7.1.download-folder gui_download_folder
run_step beta.7.1.download-zip gui_download_zip
run_step beta.7.1.delete-asks gui_delete_asks
run_step beta.7.1.delete-removes gui_delete_removes
run_step beta.18.1.log-out gui_log_out
run_step beta.18.1.keychain-cleared gui_keychain_cleared
run_step beta.7.1.sign-in-again gui_sign_in_again
record_join_with_words
run_step beta.9.1.reopen gui_reopen
run_step beta.6.4.cancelled-waiting-releases-awake gui_queue_awake
run_step beta.9.1.tray-reopens-anywhere gui_tray_reopens_anywhere
run_step beta.9.2.tray-quit-asks gui_tray_quit
recover_app
run_step beta.9.2.cmd-q-asks gui_cmd_q
recover_app
run_step beta.9.2.quit-confirmed gui_quit_confirmed
