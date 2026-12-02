#!/usr/bin/env bash
# Drives the running app through System Events and cliclick against a throwaway storage from `rclone serve s3`: the app
# opens on Sign in and is pointed at the account service of service.sh through "Own server", an account is made with a
# mailed code, its recovery words are read off the window and retyped, and the storage is added. Then settings (version
# and update line), a folder dragged in from Finder and uploaded, caffeinate while it transfers (beta 6.4), closing the
# window with the upload running and the Dock policy that follows it (beta 9.2, 14.1), the menu bar item, its menu and
# reopening from it (beta 9.1).
# The recovery words are never written to a screenshot, a dump or a log: nothing is photographed or kept while they are
# on the screen (MC_NO_SHOTS), and what is kept afterwards has them blanked.
# What macOS refuses to let a script do is recorded as not seen; a step whose expected result is wrong fails.
# Usage: app/scripts/mac-checks/drive.sh   (after launch.sh, TAG in the environment)
set -euo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
# shellcheck source=lib.sh
source "$HERE/lib.sh"
# shellcheck source=gui.sh
source "$HERE/gui.sh"
require_tag

app=$(state_get app)
product=$(defaults read "$app/Contents/Info" CFBundleName)
version=${TAG#v}
latest=$(state_get latest)
latest=${latest#v}
uploaded=no
# Whether the window was seen to close (its count at 0), and to come back, which the steps after it depend on.
closed=no
reopened=no

STEPS='gui.window gui.sign-in gui.own-server gui.create-account gui.words-shown gui.words-confirmed gui.storage-added
	gui.settings gui.settings-signed-in gui.upload beta.6.4.caffeinate-held gui.close-window
	beta.9.2.close-keeps-transfer beta.9.2.percent-closed beta.14.1.dock-while-hidden beta.9.1.tray-item beta.9.1.tray-reopens
	beta.14.1.dock-while-shown gui.upload-done beta.6.4.caffeinate-released beta.9.1.tray-menu'

# Records every step as not seen, for a reason that is not the app's.
skip_all() {
	local id
	for id in $STEPS; do
		record "$id" not_seen "$1"
	done
	exit 0
}

if ! ax_allowed; then
	skip_all 'System Events may not drive windows on this runner (see the probe)'
fi
if ! command -v cliclick >/dev/null 2>&1; then
	HOMEBREW_NO_AUTO_UPDATE=1 HOMEBREW_NO_INSTALL_CLEANUP=1 brew install cliclick >/dev/null 2>&1 || true
fi
if ! command -v cliclick >/dev/null 2>&1; then
	skip_all 'cliclick could not be installed on this runner'
fi
if ! "$HERE/s3.sh" start; then
	skip_all 'the throwaway storage did not start'
fi
set -a
# shellcheck source=/dev/null
source "$MC_WORK/s3.env"
set +a
# An upload that was slowed down must not stay slow, nor held, when this script ends.
trap 'exit 143' TERM INT
trap 'stop_throttle "$app"' EXIT

# Sees a Mac with nothing saved open on Sign in.
gui_sign_in() {
	wait_for 'Sign in to Rckeep' 60 || return $?
	shot sign-in
	DETAIL='the app opened on "Sign in to Rckeep"'
}

# Points Sign in at the account service of service.sh through Own server and sees the line that names it.
gui_own_server() {
	use_own_server || return $?
	shot own-server
	DETAIL="after Use this server the Own server line names the service at ${SVC_URL#https://}, which the System keychain trusts"
}

# Creates the throwaway account: the address, the password twice, and the code mailed to the catcher, up to the words screen.
gui_create_account() {
	local since
	press 'Create account' || return $?
	wait_for 'Create your account' 15 || return $?
	click_label 'Email' || return $?
	type_text "$SVC_EMAIL" || return $?
	click_label 'Password' || return $?
	type_text "$SVC_PASSWORD" || return $?
	click_label 'Repeat password' || return $?
	type_text "$SVC_PASSWORD" || return $?
	shot create-account
	since=$(( $(date -u +%s) - 1 ))
	press 'Continue' || return $?
	wait_for 'Check your email' 60 || return $?
	shot check-your-email
	enter_mailed_code "$SVC_EMAIL" "$since" "Your account's recovery words" || return $?
	shot words-hidden
	DETAIL='the address and a password typed twice led to a mailed code, which opened the words screen'
}

# Shows the 24 words and reads them off the window. Nothing is photographed or kept from here to the end of the retyping.
gui_words_shown() {
	local words count
	MC_NO_SHOTS=yes
	press 'Show words' || return $?
	sleep 1
	words=$(read_words) || {
		DETAIL='the 24 words could not be read from the window'
		return 4
	}
	count=$(printf '%s\n' "$words" | grep -c .)
	if [ "$count" -ne 24 ]; then
		DETAIL="$count words were read, not 24"
		return 1
	fi
	state_set words "$words"
	DETAIL='Show words showed 24 words, read off the window (no picture of them is kept)'
}

# Retypes the three words the check asks for and sees the account made.
gui_words_confirmed() {
	local words dump numbers n word
	words=$(state_get words)
	if [ -z "$words" ]; then
		DETAIL='the words were not read'
		return 4
	fi
	press 'Continue' || return $?
	wait_for 'Check your words' 30 || return $?
	MC_NO_SHOTS=
	dump=$(ax dump) || return $?
	numbers=$(printf '%s\n' "$dump" | grep -o 'Word #[0-9]*' | sed 's/Word #//' | sort -u)
	if [ "$(printf '%s\n' "$numbers" | grep -c .)" -ne 3 ]; then
		DETAIL='the check did not ask for three words'
		return 1
	fi
	shot retype
	# The words typed into the fields are on the screen until the next one is: no picture, not even of a failing wait.
	MC_NO_SHOTS=yes
	for n in $numbers; do
		word=$(printf '%s\n' "$words" | sed -n "$((n))p")
		click_label "Word #$n" || return $?
		type_text "$word" || return $?
	done
	press 'Create my account' || return $?
	wait_for 'Add your storage' 90 || return $?
	MC_NO_SHOTS=
	shot add-storage
	DETAIL='three of the words retyped created the account and led to Add your storage'
}

# Adds the throwaway storage: the four fields, the test, and Save.
gui_storage_added() {
	click_label 'S3 address' || return $?
	fill_connection || return $?
	wait_for 'The connection works. Save to use it.' 90 || return $?
	shot storage-tested
	press 'Save' || return $?
	wait_for 'No archives' 90 || return $?
	shot library
	DETAIL='the four fields were tested, Save put the storage in the account and the library opened, empty'
}

# Sees the Settings of a signed-in Mac: the email and Log out on the Account page, the address and bucket on the Storage
# page, which stay as they are when typed into, and the version and the update line on the App page.
gui_settings_signed_in() {
	local dump
	service_env
	press 'Settings' || return $?
	wait_for "$SVC_EMAIL" 30 || return $?
	dump=$(ax dump) || return $?
	shot settings-signed-in
	if ! dump_has "$dump" 'Log out'; then
		press 'Close' >/dev/null 2>&1 || true
		DETAIL='the Account page of a signed-in Mac must offer Log out'
		return 1
	fi
	settings_page Storage || return $?
	wait_for 'S3 address' 30 || return $?
	click_label 'S3 address' || return $?
	type_text zz || return $?
	click_label 'Bucket' || return $?
	type_text zz || return $?
	sleep 1
	dump=$(ax dump) || return $?
	press 'Close' >/dev/null 2>&1 || true
	if dump_has "$dump" 'zz' contains || ! dump_has "$dump" "$S3_ADDR" contains || ! dump_has "$dump" "$S3_BUCKET" contains; then
		DETAIL='typing into the address or the bucket changed them: only the keys may change inside an account'
		return 1
	fi
	DETAIL="the Account page shows $SVC_EMAIL signed in with Log out, and typing into the address and the bucket on the Storage page changes nothing"
}

# Opens the settings on the App page and reads the version line and the update line.
gui_settings() {
	open_settings App || return $?
	wait_for "Version $version" 30 || return $?
	if version_lt "$version" "$latest"; then
		wait_for "Update to" 90 contains || return $?
		DETAIL="Version $version, and an update to $latest is offered"
	else
		wait_for 'You have the latest version.' 90 || return $?
		DETAIL="Version $version, and no update is offered"
	fi
	shot settings
	press 'Close' || return $?
	sleep 1
}

# Drags the folder to upload from a Finder window into the app's window, then starts the upload.
gui_upload() {
	mkdir -p "$MC_WORK/upload/mc-folder"
	dd if=/dev/urandom of="$MC_WORK/upload/mc-folder/blob" bs=1048576 count=96 2>/dev/null
	drag_into_app "$MC_WORK/upload" mc-folder 'Upload a folder' || return $?
	press 'Upload' || return $?
	uploaded=yes
	# The storage is on this machine and takes the folder in seconds; slowed down, the upload is still running when the
	# window is closed and the menu bar item is used, which is what those steps are about.
	throttle_rclone "$app"
	DETAIL='the folder was dragged in and its upload started, slowed down'
}

# Sees caffeinate start with the transfer.
gui_caffeinate_held() {
	local ticks=0
	if [ "$uploaded" != yes ]; then
		DETAIL='no upload is running'
		return 4
	fi
	while [ "$ticks" -lt 120 ]; do
		if caffeinating "$app"; then
			DETAIL="caffeinate -i -w $(app_pid "$app") was running during the transfer"
			return 0
		fi
		sleep 0.5
		ticks=$((ticks + 1))
	done
	DETAIL='no caffeinate process came with the transfer'
	return 1
}

# Presses the close button, whether or not an upload started, and waits for the app to show no window.
gui_close_window() {
	local ticks=0 count=''
	ax close >/dev/null || return $?
	while [ "$ticks" -lt 10 ]; do
		count=$(ax windows 2>/dev/null) || count=''
		if [ "$count" = 0 ]; then
			closed=yes
			DETAIL='the window count is 0 after the close button'
			return 0
		fi
		sleep 1
		ticks=$((ticks + 1))
	done
	DETAIL="the window count is '$count' ten seconds after the close button"
	return 1
}

# Sees the app and the transfer carry on with the window closed: the bytes in the storage keep growing.
gui_close_keeps_transfer() {
	local before after ticks=0
	if [ "$uploaded" != yes ]; then
		DETAIL='no upload is running'
		return 4
	fi
	if [ "$closed" != yes ]; then
		DETAIL='the window was not seen to close'
		return 4
	fi
	if [ -z "$(app_pid "$app")" ]; then
		DETAIL='the app quit when its window closed'
		return 1
	fi
	if ! caffeinating "$app"; then
		DETAIL='the transfer was over before the window closed'
		return 1
	fi
	shot window-closed
	before=$(bucket_kb)
	while [ "$ticks" -lt 60 ]; do
		sleep 1
		after=$(bucket_kb)
		if [ "$after" -gt "$before" ]; then
			DETAIL="with the window closed the storage grew from $before to $after kB and the app is still running"
			return 0
		fi
		ticks=$((ticks + 1))
	done
	DETAIL="with the window closed the storage did not grow in 60 s ($before kB) while the app still held the Mac awake for the transfer"
	return 1
}

# Sees the percent beside the menu bar icon rise with the window closed.
gui_percent_closed() {
	local first='' now start reads=0 held_reads=0 status elapsed
	if [ "$uploaded" != yes ] || [ "$closed" != yes ]; then
		DETAIL='no upload is running with the window closed'
		return 4
	fi
	start=$(date +%s)
	while [ "$(( $(date +%s) - start ))" -lt 90 ]; do
		status=0
		now=$(tray_percent) || status=$?
		if [ "$status" -eq 0 ]; then
			reads=$((reads + 1))
			# Every reading made while the upload holds the Mac awake counts, one that shows no percent included.
			if caffeinating "$app"; then
				held_reads=$((held_reads + 1))
			fi
			if [ -n "$now" ]; then
				if [ -z "$first" ]; then
					first=$now
					if [ "$first" -ge 100 ]; then
						DETAIL='the first reading was 100%, so there is nothing left to rise'
						return 4
					fi
				elif [ "$now" -gt "$first" ]; then
					DETAIL="with the window closed the percent beside the menu bar icon rose from $first% to $now%"
					return 0
				fi
			fi
		fi
		elapsed=$(( $(date +%s) - start ))
		# Several readings over ten seconds or more with the upload running, and no rise or no percent at all: that is the answer.
		if [ "$held_reads" -ge 3 ] && [ "$elapsed" -ge 10 ]; then
			if [ -z "$first" ]; then
				DETAIL="with the window closed and the upload running the menu bar item showed no percent in $held_reads readings over $elapsed s"
			else
				DETAIL="with the window closed and the upload running the percent beside the menu bar icon read $first% in $held_reads readings over $elapsed s and did not rise"
			fi
			return 1
		fi
		sleep 2
	done
	if [ "$reads" -eq 0 ]; then
		DETAIL="the menu bar item could not be read with the window closed: $(ax_error)"
		unseen
		return $?
	fi
	DETAIL='the upload was over, or too few readings were made while it ran, before the percent was seen to rise'
	return 4
}

# Sees the app leave the Dock with its window.
gui_dock_hidden() {
	local policy
	if [ "$closed" != yes ]; then
		DETAIL='the window was not seen to close'
		return 4
	fi
	policy=$(app_policy)
	if [ -z "$policy" ]; then
		DETAIL='lsappinfo does not list the app'
		return 4
	fi
	if [ "$policy" = Foreground ]; then
		DETAIL='the app is still a regular app with its window closed'
		return 1
	fi
	DETAIL="the app is $policy with its window closed"
}

# Finds the app's icon in the menu bar.
gui_tray_item() {
	local rect
	rect=$(ax tray) || {
		DETAIL="no menu bar item is readable for the app: $(ax_error)"
		unseen
		return $?
	}
	DETAIL="a menu bar item at $rect"
}

# Clicks the menu bar item and sees the window come back.
gui_tray_reopens() {
	local rect x y w h
	if [ "$closed" != yes ]; then
		DETAIL='the window was not seen to close, so there is nothing to reopen'
		return 4
	fi
	rect=$(ax tray) || {
		DETAIL="no menu bar item is readable for the app: $(ax_error)"
		unseen
		return $?
	}
	read -r x y w h <<<"$rect"
	cliclick "c:$((x + w / 2)),$((y + h / 2))"
	wait_for_window 15 || return 1
	reopened=yes
	shot reopened
	DETAIL='a click on the menu bar item showed the window again'
}

# Sees the app back in the Dock.
gui_dock_shown() {
	local ticks=0
	if [ "$reopened" != yes ]; then
		DETAIL='the window was not seen to come back'
		return 4
	fi
	while [ "$ticks" -lt 10 ]; do
		if [ "$(app_policy)" = Foreground ]; then
			DETAIL='a regular (Foreground) app again with its window shown'
			return 0
		fi
		sleep 1
		ticks=$((ticks + 1))
	done
	DETAIL="the app is '$(app_policy)' with its window shown"
	return 1
}

# Waits for the transfer to end well.
gui_upload_done() {
	local end dump
	if [ "$uploaded" != yes ]; then
		DETAIL='no upload was started'
		return 4
	fi
	stop_throttle "$app"
	end=$(( $(date +%s) + 240 ))
	while [ "$(date +%s)" -lt "$end" ]; do
		dump=$(ax dump) || return $?
		if dump_has "$dump" 'Uploaded and verified'; then
			shot uploaded
			DETAIL='uploaded and verified against the throwaway storage'
			return 0
		fi
		if dump_has "$dump" 'Failed' contains; then
			keep_dump "$dump" upload-failed
			DETAIL='the transfer failed'
			return 1
		fi
		sleep 2
	done
	DETAIL='the transfer did not end within 240 s'
	return 1
}

# Sees caffeinate go when the queue is empty.
gui_caffeinate_released() {
	local ticks=0
	if [ "$uploaded" != yes ]; then
		DETAIL='no upload was started'
		return 4
	fi
	while [ "$ticks" -lt 30 ]; do
		if ! caffeinating "$app"; then
			DETAIL='caffeinate ended with the transfer'
			return 0
		fi
		sleep 1
		ticks=$((ticks + 1))
	done
	DETAIL='caffeinate was still running 30 s after the transfer ended'
	return 1
}

# Right-clicks the menu bar item and reads its menu.
gui_tray_menu() {
	local rect x y w h items
	rect=$(ax tray) || {
		DETAIL="no menu bar item is readable for the app: $(ax_error)"
		unseen
		return $?
	}
	read -r x y w h <<<"$rect"
	cliclick "rc:$((x + w / 2)),$((y + h / 2))"
	sleep 1
	items=$(ax trayitems) || {
		DETAIL='the menu could not be read'
		return 4
	}
	shot tray-menu
	press_key escape
	if printf '%s\n' "$items" | grep -qx "Open $product" && printf '%s\n' "$items" | grep -qx "Quit $product"; then
		DETAIL="the menu offers Open $product and Quit $product"
		return 0
	fi
	DETAIL="the menu offers: $(printf '%s' "$items" | tr '\n' '|')"
	return 1
}

# Sees the app show a window at all, since System Events was allowed to look.
gui_window() {
	wait_for_window 60 || return 1
	DETAIL='the app shows a window'
}

run_step gui.window gui_window
if [ "$STEP_STATUS" -ne 0 ]; then
	GUI_BLOCKED='not reached: the app never showed a window'
fi
run_step gui.sign-in gui_sign_in
if [ "$STEP_STATUS" -ne 0 ] && [ -z "${GUI_BLOCKED:-}" ]; then
	GUI_BLOCKED='not reached: gui.sign-in did not find the start screen'
fi
if [ "$(state_get service)" != up ] && [ -z "${GUI_BLOCKED:-}" ]; then
	GUI_BLOCKED="not reached: the account service did not come up ($(state_get service))"
fi
run_gate gui.own-server gui_own_server
run_gate gui.create-account gui_create_account
run_gate gui.words-shown gui_words_shown
run_gate gui.words-confirmed gui_words_confirmed
run_gate gui.storage-added gui_storage_added
if [ "$STEP_STATUS" -eq 0 ]; then
	state_set gui_connected yes
fi
run_step gui.settings gui_settings
run_step gui.settings-signed-in gui_settings_signed_in
run_step gui.upload gui_upload
run_step beta.6.4.caffeinate-held gui_caffeinate_held
run_step gui.close-window gui_close_window
run_step beta.9.2.close-keeps-transfer gui_close_keeps_transfer
run_step beta.9.2.percent-closed gui_percent_closed
run_step beta.14.1.dock-while-hidden gui_dock_hidden
run_step beta.9.1.tray-item gui_tray_item
run_step beta.9.1.tray-reopens gui_tray_reopens
run_step beta.14.1.dock-while-shown gui_dock_shown
run_step gui.upload-done gui_upload_done
run_step beta.6.4.caffeinate-released gui_caffeinate_released
run_step beta.9.1.tray-menu gui_tray_menu
