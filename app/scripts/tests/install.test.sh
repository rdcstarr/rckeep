#!/usr/bin/env bash
# Tests app/install.sh with every macOS command it calls replaced by a stub, one test per situation it must handle.
# Runs on Linux and on macOS under /bin/bash 3.2.
# Usage: app/scripts/tests/install.test.sh   (INSTALL_SH=<file> tests another copy of the script)
set -uo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
INSTALL_SH="${INSTALL_SH:-$HERE/../../install.sh}"
APP_ID='com.rckeep.desktop'
VERSION='9.9.9'
DEFAULT_URL="https://github.com/rdcstarr/rckeep/releases/download/v$VERSION/Rckeep_universal.app.tar.gz"
# macOS's tar must not add AppleDouble files to the fixtures.
export COPYFILE_DISABLE=1

FIX="$(mktemp -d)"
SB=''
trap 'chmod -R u+rwx "$FIX" 2>/dev/null; rm -rf "$FIX"' EXIT

# ---------------------------------------------------------------- fixtures

# Prints the SHA-256 of a file, with sha256sum on Linux and shasum on macOS.
sha_of() {
	local sum
	if command -v sha256sum >/dev/null 2>&1; then
		sum=$(sha256sum "$1")
	else
		sum=$(/usr/bin/shasum -a 256 "$1")
	fi
	echo "${sum%% *}"
}

# Builds a fake app bundle at $1/Rckeep.app with identifier $2, a marker $3 and an executable named $4.
make_app() {
	local dir="$1/Rckeep.app"
	mkdir -p "$dir/Contents/MacOS"
	printf 'CFBundleIdentifier=%s\n' "$2" >"$dir/Contents/Info.plist"
	printf '%s\n' "$3" >"$dir/Contents/marker"
	printf '#!/bin/sh\n' >"$dir/Contents/MacOS/$4"
}

# Packs a fake bundle into the tarball $1 and records its sum in $1.sha.
make_tarball() {
	local name="$1" id="$2" marker="$3" dir
	dir="$FIX/src-$name"
	make_app "$dir" "$id" "$marker" rckeep
	tar -czf "$FIX/$name.tar.gz" -C "$dir" Rckeep.app
	sha_of "$FIX/$name.tar.gz" >"$FIX/$name.sha"
}

# Writes the stub $1 into the fixture bin folder from stdin.
stub() {
	{
		printf '#!/usr/bin/env bash\n'
		# shellcheck disable=SC2016
		printf 'echo "%s $*" >>"$STUB_LOG/calls"\n' "$1"
		cat
	} >"$FIX/bin/$1"
	chmod +x "$FIX/bin/$1"
}

# Writes every stub; each reads its behaviour from the files of $STUB_STATE.
make_stubs() {
	mkdir -p "$FIX/bin"
	stub uname <<'EOF'
cat "$STUB_STATE/uname" 2>/dev/null || echo Darwin
EOF
	stub sw_vers <<'EOF'
cat "$STUB_STATE/macos" 2>/dev/null || echo 14.5
EOF
	stub lsappinfo <<'EOF'
if [ "$1 $2" = "find bundleid=com.rckeep.desktop" ] && [ -f "$STUB_STATE/running_asn" ]; then
	echo 'ASN:0x0-0x1234:'
fi
EOF
	stub pgrep <<'EOF'
if [ "$1" = -x ] && grep -qx "$2" "$STUB_STATE/running_procs" 2>/dev/null; then
	echo 4242
	exit 0
fi
exit 1
EOF
	stub defaults <<'EOF'
[ "$1" = read ] && [ "$3" = CFBundleIdentifier ] && [ -f "$2.plist" ] || exit 1
sed -n 's/^CFBundleIdentifier=//p' "$2.plist"
EOF
	stub shasum <<'EOF'
if command -v sha256sum >/dev/null 2>&1; then
	sha256sum "$3"
else
	/usr/bin/shasum -a 256 "$3"
fi
EOF
	stub xattr <<'EOF'
[ ! -f "$STUB_STATE/xattr_fail" ]
EOF
	stub open <<'EOF'
[ ! -f "$STUB_STATE/open_fail" ]
EOF
	stub security <<'EOF'
exit 1
EOF
	stub curl <<'EOF'
out=''
while [ $# -gt 0 ]; do
	[ "$1" = -o ] && { out=$2; shift; }
	shift
done
tarball=$(cat "$STUB_STATE/tarball")
case $(cat "$STUB_STATE/curl_mode" 2>/dev/null || echo ok) in
	ok) cp "$tarball" "$out" ;;
	fail) exit 22 ;;
	partial) head -c 50 "$tarball" >"$out"; exit 18 ;;
	short) head -c 50 "$tarball" >"$out" ;;
	slow) : >"$STUB_STATE/curl_started"; sleep 2; cp "$tarball" "$out" ;;
	starts_app) : >"$STUB_STATE/running_asn"; cp "$tarball" "$out" ;;
esac
EOF
	# Fails the moves whose destination matches the glob in mv_fail_dest: the first one, or all with mv_fail_all.
	# After a move that really happened it signals its parent, as the lines of mv_signals say: "<kind> <n> <SIG[,SIG]>"
	# sends the signals after the n-th move of that kind, which is place (the new app into Applications), aside (an old
	# app into the work folder) or restore (an old app back). The parent handles them when this stub ends.
	stub mv <<'EOF'
if [ -f "$STUB_STATE/mv_fail_dest" ]; then
	pattern=$(cat "$STUB_STATE/mv_fail_dest")
	# shellcheck disable=SC2254
	case $2 in
		$pattern)
			count=$(( $(cat "$STUB_STATE/mv_count" 2>/dev/null || echo 0) + 1 ))
			echo "$count" >"$STUB_STATE/mv_count"
			if [ -f "$STUB_STATE/mv_fail_all" ] || [ "$count" -eq 1 ]; then
				exit 1
			fi
			;;
	esac
fi
case $1 in
	*/new/*) kind=place ;;
	*/old/*) kind=restore ;;
	*) case $2 in */old/*) kind=aside ;; *) kind=other ;; esac ;;
esac
/bin/mv "$@"
status=$?
if [ -f "$STUB_STATE/mv_signals" ]; then
	number=$(( $(cat "$STUB_STATE/mv_count_$kind" 2>/dev/null || echo 0) + 1 ))
	echo "$number" >"$STUB_STATE/mv_count_$kind"
	for signal in $(sed -n "s/^$kind $number //p" "$STUB_STATE/mv_signals" | tr ',' ' '); do
		kill -"$signal" "$PPID"
		sleep 0.1
	done
fi
exit "$status"
EOF
}

# Stamps the script like the release job does, with the sum $1.
stamped() {
	sed -e "s/@VERSION@/$VERSION/" -e "s/@SHA256@/$1/" "$INSTALL_SH"
}

# ---------------------------------------------------------------- one sandbox per test

# Creates a clean Applications folder, home and stub state, serving the good tarball.
new_sandbox() {
	SB="$(mktemp -d "$FIX/sb.XXXXXX")"
	mkdir -p "$SB/apps" "$SB/home" "$SB/state" "$SB/log"
	: >"$SB/log/calls"
	echo "$FIX/good.tar.gz" >"$SB/state/tarball"
	stamped "$(cat "$FIX/good.sha")" >"$SB/install.sh"
}

# Puts an installed app called $1 (without .app) in Applications, marked $2, with an executable named $3.
put_app() {
	local dir="$SB/apps/$1.app"
	mkdir -p "$dir/Contents/MacOS"
	printf 'CFBundleIdentifier=%s\n' "${4:-$APP_ID}" >"$dir/Contents/Info.plist"
	printf '%s\n' "$2" >"$dir/Contents/marker"
	printf '#!/bin/sh\n' >"$dir/Contents/MacOS/$3"
}

# Runs script $1 (default: the stamped one) the way `curl | bash` does, with the stubs first on PATH.
run_install() {
	local script="${1:-$SB/install.sh}"
	PATH="$FIX/bin:$PATH" HOME="$SB/home" STUB_STATE="$SB/state" STUB_LOG="$SB/log" \
		RCKEEP_INSTALL_SELFTEST=redirect-everything RCKEEP_APPLICATIONS="$SB/apps" \
		"$BASH" <"$script" >"$SB/stdout" 2>"$SB/stderr"
	STATUS=$?
}

# Prints a fingerprint of every file and folder under $1.
tree_state() {
	(cd "$1" && find . -mindepth 1 | sort && find . -type f -exec cksum {} + | sort)
}

# ---------------------------------------------------------------- assertions

# Ends the test with a message, naming the case a loop of cases is in.
fail() {
	printf '    %s%s\n' "${CASE:+[$CASE] }" "$*"
	exit 1
}

# Asserts the last run exited with a failure.
assert_refused() {
	[ "$STATUS" -ne 0 ] || fail "expected a failing exit, got $STATUS"
}

# Asserts the last run exited with success.
assert_succeeded() {
	[ "$STATUS" -eq 0 ] || fail "expected exit 0, got $STATUS"
}

# Asserts file $1 of the last run contains the text $2.
assert_says() {
	grep -qF -- "$2" "$SB/$1" || fail "$1 does not say: $2"
}

# Asserts the stub $1 was called.
assert_called() {
	grep -q "^$1 " "$SB/log/calls" || fail "$1 was never called"
}

# Asserts the stub $1 was never called.
assert_not_called() {
	if grep -q "^$1 " "$SB/log/calls"; then
		fail "$1 was called: $(grep "^$1 " "$SB/log/calls" | head -1)"
	fi
}

# Asserts what is in Applications is exactly the list $*, hidden leftovers included.
assert_apps() {
	local have want="$*"
	have=$(find "$SB/apps" -mindepth 1 -maxdepth 1 | sed 's|.*/||' | sort | tr '\n' ' ')
	have=${have% }
	[ "$have" = "$want" ] || fail "Applications holds [$have], expected [$want]"
}

# Asserts the app $1 in Applications carries the marker $2.
assert_marker() {
	local have
	have=$(cat "$SB/apps/$1.app/Contents/marker" 2>/dev/null || echo missing)
	[ "$have" = "$2" ] || fail "$1.app is marked $have, expected $2"
}

# Asserts that nothing at all was touched since the fingerprints $1 (Applications) and $2 (home) were taken.
assert_untouched() {
	[ "$(tree_state "$SB/apps")" = "$1" ] || fail 'Applications changed'
	[ "$(tree_state "$SB/home")" = "$2" ] || fail 'the home folder changed'
}

# ---------------------------------------------------------------- scenarios: One command installs the app

test_first_install() {
	run_install
	assert_succeeded
	assert_apps Rckeep.app
	assert_marker Rckeep new
	assert_says log/calls "curl -fsSL --connect-timeout 30 --proto =https --proto-redir =https -o $SB/apps/.rckeep-install."
	assert_says log/calls "$DEFAULT_URL"
	assert_says log/calls "shasum -a 256 $SB/apps/.rckeep-install."
	assert_says log/calls 'xattr -dr com.apple.quarantine'
	assert_says log/calls "open $SB/apps/Rckeep.app"
	local cleared opened
	cleared=$(grep -n '^xattr ' "$SB/log/calls" | head -1 | cut -d: -f1)
	opened=$(grep -n '^open ' "$SB/log/calls" | head -1 | cut -d: -f1)
	[ "$cleared" -lt "$opened" ] || fail 'the quarantine mark was cleared after the app was opened'
	assert_says stdout 'Rckeep 9.9.9 is installed.'
}

test_reinstall_keeps_the_setup() {
	put_app Rckeep old rckeep
	mkdir -p "$SB/home/Library/Application Support/$APP_ID"
	echo '{"theme":"dark"}' >"$SB/home/Library/Application Support/$APP_ID/settings.json"
	local home_before
	home_before=$(tree_state "$SB/home")
	run_install
	assert_succeeded
	assert_apps Rckeep.app
	assert_marker Rckeep new
	[ "$(tree_state "$SB/home")" = "$home_before" ] || fail 'the home folder changed'
	assert_not_called security
	assert_says log/calls "open $SB/apps/Rckeep.app"
}

test_an_app_that_is_not_rckeep_is_left_alone() {
	put_app Other other other com.example.other
	run_install
	assert_succeeded
	assert_apps Other.app Rckeep.app
	assert_marker Other other
	assert_marker Rckeep new
}

# ---------------------------------------------------------------- signals during the swap

# Puts the installed app of scenario $1 in Applications: one (Rckeep.app), link (Rckeep.app a relative symbolic link,
# which dangles once moved) or first (none).
put_scenario() {
	case $1 in
		one) put_app Rckeep old-rckeep rckeep ;;
		link)
			mkdir -p "$SB/target/Real.app/Contents/MacOS"
			printf 'CFBundleIdentifier=%s\n' "$APP_ID" >"$SB/target/Real.app/Contents/Info.plist"
			echo old-rckeep >"$SB/target/Real.app/Contents/marker"
			ln -s ../target/Real.app "$SB/apps/Rckeep.app"
			;;
	esac
}

# Prints the exit codes an installer may end with when the signals $1, a comma list, reach it: the one of whichever
# bash handles first, which is not the same in every bash.
code_of() {
	local codes='' signal
	for signal in $(echo "$1" | tr ',' ' '); do
		case $signal in
			HUP) codes="$codes 129" ;;
			INT) codes="$codes 130" ;;
			TERM) codes="$codes 143" ;;
		esac
	done
	echo "$codes"
}

# Runs scenario $1 with the mv stub signalling as the lines of $2 say, and checks that Applications is as it was and
# that what the installer says is true: the old app is "put back" only when one had been moved. The installer must exit
# with one of the codes in $3; the swap itself fails first when FAIL_PLACE is set.
signal_case() {
	local scenario=$1 plan=$2 code=$3 apps_before home_before
	new_sandbox
	put_scenario "$scenario"
	apps_before=$(tree_state "$SB/apps")
	home_before=$(tree_state "$SB/home")
	printf '%b' "$plan" >"$SB/state/mv_signals"
	if [ -n "${FAIL_PLACE:-}" ]; then
		echo "$SB/apps/Rckeep.app" >"$SB/state/mv_fail_dest"
	fi
	run_install
	case " $code " in
		*" $STATUS "*) ;;
		*) fail "expected exit $code, got $STATUS" ;;
	esac
	assert_untouched "$apps_before" "$home_before"
	assert_not_called open
	if [ "$scenario" = first ]; then
		assert_says stderr 'Nothing was installed.'
		if grep -q 'put back' "$SB/stderr"; then fail 'it says an old app was put back, and there was none'; fi
	else
		assert_says stderr 'The app that was installed before has been put back.'
	fi
	if [ "$scenario" = link ]; then
		[ -L "$SB/apps/Rckeep.app" ] || fail 'the symbolic link is gone'
		[ "$(readlink "$SB/apps/Rckeep.app")" = ../target/Real.app ] || fail 'the symbolic link points elsewhere'
		assert_marker Rckeep old-rckeep
	fi
	CASE=''
}

test_signal_while_an_old_app_is_moved_aside() {
	local scenario signals
	for scenario in one link; do
		for signals in TERM INT HUP TERM,INT; do
			CASE="$scenario, $signals"
			signal_case "$scenario" "aside 1 $signals\n" "$(code_of "$signals")"
		done
	done
}

test_signal_while_the_new_app_is_put_in_place() {
	local scenario signals
	for scenario in first one link; do
		for signals in TERM INT HUP TERM,INT; do
			CASE="$scenario, $signals"
			signal_case "$scenario" "place 1 $signals\n" "$(code_of "$signals")"
		done
	done
}

test_signal_while_the_old_app_is_put_back() {
	local scenario signals
	for scenario in one link; do
		for signals in TERM INT HUP TERM,INT; do
			CASE="$scenario, then $signals"
			signal_case "$scenario" "place 1 TERM\nrestore 1 $signals\n" 143
		done
	done
}

test_signal_while_the_old_app_is_put_back_after_a_failed_swap() {
	local scenario signals
	for scenario in one link; do
		for signals in TERM INT HUP TERM,INT; do
			CASE="$scenario, failed swap, then $signals"
			FAIL_PLACE=1 signal_case "$scenario" "restore 1 $signals\n" 1
		done
	done
}

# ---------------------------------------------------------------- scenarios: Nothing is installed where it cannot run safely

# Runs the install over an installed app and asserts it was refused with $1 in its message and nothing touched.
refused_over_installed_app() {
	put_app Rckeep old rckeep
	local apps_before home_before
	apps_before=$(tree_state "$SB/apps")
	home_before=$(tree_state "$SB/home")
	run_install
	assert_refused
	assert_says stderr "$1"
	assert_says stderr 'Nothing was changed.'
	assert_untouched "$apps_before" "$home_before"
	assert_not_called curl
	assert_not_called xattr
	assert_not_called open
}

test_running_found_by_identifier() {
	: >"$SB/state/running_asn"
	refused_over_installed_app 'Rckeep is running. Quit it'
}

test_running_as_a_rckeep_process() {
	echo rckeep >"$SB/state/running_procs"
	refused_over_installed_app 'Rckeep is running. Quit it'
}

test_running_with_nothing_installed() {
	: >"$SB/state/running_asn"
	run_install
	assert_refused
	assert_apps
	assert_not_called curl
}

test_applications_not_writable() {
	[ "$(id -u)" -ne 0 ] || exit 77
	put_app Rckeep old rckeep
	local apps_before
	apps_before=$(tree_state "$SB/apps")
	chmod 555 "$SB/apps"
	run_install
	chmod 755 "$SB/apps"
	assert_refused
	assert_says stderr "This user cannot write to $SB/apps."
	assert_says stderr 'Nothing was changed.'
	[ "$(tree_state "$SB/apps")" = "$apps_before" ] || fail 'Applications changed'
	assert_not_called curl
}

test_not_macos() {
	echo Linux >"$SB/state/uname"
	refused_over_installed_app 'Rckeep installs on macOS 13 or later only, and this is Linux.'
}

test_macos_12() {
	echo 12.7.4 >"$SB/state/macos"
	refused_over_installed_app 'Rckeep needs macOS 13 or later, and this Mac has 12.7.4.'
}

test_macos_10_15() {
	echo 10.15.7 >"$SB/state/macos"
	refused_over_installed_app 'Rckeep needs macOS 13 or later'
}

test_macos_version_unreadable() {
	echo '' >"$SB/state/macos"
	refused_over_installed_app 'The macOS version could not be read.'
}

test_macos_13_and_26_are_supported() {
	echo 13.0 >"$SB/state/macos"
	run_install
	assert_succeeded
	assert_marker Rckeep new
	rm -rf "$SB/apps/Rckeep.app"
	echo 26.0.1 >"$SB/state/macos"
	run_install
	assert_succeeded
	assert_marker Rckeep new
}

# ---------------------------------------------------------------- scenarios: Only the release's own bundle is installed

# Asserts the existing app is as it was, no work folder is left, and the app was not opened.
assert_left_as_it_was() {
	assert_refused
	assert_apps Rckeep.app
	assert_marker Rckeep old
	assert_not_called open
}

test_altered_download() {
	put_app Rckeep old rckeep
	echo "$FIX/altered.tar.gz" >"$SB/state/tarball"
	run_install
	assert_left_as_it_was
	assert_says stderr 'the download is not the one published with this release'
	assert_not_called xattr
}

test_altered_download_with_nothing_installed() {
	echo "$FIX/altered.tar.gz" >"$SB/state/tarball"
	run_install
	assert_refused
	assert_apps
}

test_download_fails() {
	put_app Rckeep old rckeep
	echo fail >"$SB/state/curl_mode"
	run_install
	assert_left_as_it_was
	assert_says stderr 'install failed: the download did not finish'
}

test_download_stops_halfway() {
	put_app Rckeep old rckeep
	echo partial >"$SB/state/curl_mode"
	run_install
	assert_left_as_it_was
	assert_says stderr 'install failed: the download did not finish'
}

test_download_is_incomplete_without_an_error() {
	put_app Rckeep old rckeep
	echo short >"$SB/state/curl_mode"
	run_install
	assert_left_as_it_was
	assert_says stderr 'install failed: the download is not the one published'
}

test_the_download_is_not_rckeep() {
	put_app Rckeep old rckeep
	echo "$FIX/foreign.tar.gz" >"$SB/state/tarball"
	stamped "$(cat "$FIX/foreign.sha")" >"$SB/install.sh"
	run_install
	assert_left_as_it_was
	assert_says stderr 'install failed: the download does not hold Rckeep.'
}

test_the_download_cannot_be_unpacked() {
	put_app Rckeep old rckeep
	echo "$FIX/garbage.tar.gz" >"$SB/state/tarball"
	stamped "$(cat "$FIX/garbage.sha")" >"$SB/install.sh"
	run_install
	assert_left_as_it_was
	assert_says stderr 'install failed: the download could not be unpacked.'
}

test_script_without_a_release_stamp() {
	put_app Rckeep old rckeep
	run_install "$INSTALL_SH"
	assert_left_as_it_was
	assert_says stderr 'This copy of the script was not made by a release.'
	assert_not_called curl
}

test_script_with_a_short_sum() {
	put_app Rckeep old rckeep
	stamped abc123 >"$SB/install.sh"
	run_install
	assert_left_as_it_was
	assert_says stderr 'This copy of the script was not made by a release.'
	assert_not_called curl
}

test_an_app_called_rckeep_that_is_not_rckeep() {
	put_app Rckeep other rckeep com.example.other
	run_install
	assert_refused
	assert_marker Rckeep other
	assert_says stderr 'is another app or an earlier version of Rckeep; move it to the Trash first.'
	assert_not_called curl
}

# ---------------------------------------------------------------- scenario: failing swap puts the old app back

test_swap_fails_and_the_old_app_is_put_back() {
	put_app Rckeep old rckeep
	echo "$SB/apps/Rckeep.app" >"$SB/state/mv_fail_dest"
	run_install
	assert_left_as_it_was
	assert_says stderr 'install failed: the new app could not be put in place.'
	assert_says stderr 'The app that was installed before has been put back.'
}

test_old_app_that_cannot_be_put_back_is_kept() {
	local kept marker
	put_app Rckeep old rckeep
	echo "$SB/apps/Rckeep.app" >"$SB/state/mv_fail_dest"
	: >"$SB/state/mv_fail_all"
	run_install
	assert_refused
	assert_says stderr 'Could not put back the app that was installed before; it is kept in'
	kept=''
	for marker in "$SB"/apps/.rckeep-install.*/old/Rckeep.app/Contents/marker; do
		[ -f "$marker" ] && kept=1
	done
	[ -n "$kept" ] || fail 'the old app was deleted with the work folder'
}

# ---------------------------------------------------------------- the rest of the promises

test_open_failing_leaves_it_installed() {
	touch "$SB/state/open_fail"
	run_install
	assert_succeeded
	assert_apps Rckeep.app
	assert_marker Rckeep new
	assert_says stdout "Could not open it; open Rckeep from $SB/apps."
}

test_quarantine_clearing_failing_is_not_fatal() {
	touch "$SB/state/xattr_fail"
	run_install
	assert_succeeded
	assert_marker Rckeep new
}

test_the_url_can_be_redirected_in_a_test() {
	RCKEEP_URL='https://example.invalid/x.tar.gz' PATH="$FIX/bin:$PATH" HOME="$SB/home" STUB_STATE="$SB/state" STUB_LOG="$SB/log" \
		RCKEEP_INSTALL_SELFTEST=redirect-everything RCKEEP_APPLICATIONS="$SB/apps" \
		"$BASH" <"$SB/install.sh" >"$SB/stdout" 2>"$SB/stderr"
	STATUS=$?
	assert_succeeded
	assert_says log/calls 'https://example.invalid/x.tar.gz'
}

test_overrides_without_the_exact_phrase_are_ignored() {
	# The default folder is what gets used instead, so the download is made to fail: nothing there can change.
	echo fail >"$SB/state/curl_mode"
	PATH="$FIX/bin:$PATH" HOME="$SB/home" STUB_STATE="$SB/state" STUB_LOG="$SB/log" \
		RCKEEP_INSTALL_SELFTEST=yes RCKEEP_APPLICATIONS="$SB/nonexistent" RCKEEP_URL=https://example.invalid/x \
		"$BASH" <"$SB/install.sh" >"$SB/stdout" 2>"$SB/stderr"
	STATUS=$?
	assert_refused
	if grep -q "$SB/nonexistent" "$SB/stderr" "$SB/log/calls"; then fail 'the override folder was used'; fi
	if grep -q example.invalid "$SB/log/calls"; then fail 'the override URL was used'; fi
	# Where there is no /Applications the real default is refused by name; where there is one, it is the one used.
	if ! grep -q '/Applications' "$SB/stderr" && ! grep -q -- '-o /Applications/.rckeep-install.' "$SB/log/calls"; then
		fail 'the real Applications folder was neither refused nor used'
	fi
	assert_apps
}

test_the_bundle_identifier_is_the_one_of_the_app() {
	local app_id script_id check_id
	app_id=$(sed -n 's/^[[:space:]]*"identifier":[[:space:]]*"\([^"]*\)".*/\1/p' "$HERE/../../src-tauri/tauri.conf.json")
	script_id=$(sed -n "s/^[[:space:]]*local bundle_id='\([^']*\)'.*/\1/p" "$INSTALL_SH")
	check_id=$(sed -n "s/^APP_ID='\([^']*\)'.*/\1/p" "$HERE/../mac-checks/lib.sh")
	[ -n "$app_id" ] || fail 'tauri.conf.json has no identifier'
	[ "$script_id" = "$app_id" ] || fail "install.sh looks for [$script_id], the app is [$app_id]"
	[ "$check_id" = "$app_id" ] || fail "the Mac checks look for [$check_id], the app is [$app_id]"
}

# ---------------------------------------------------------------- scenario: the app starts during the download

test_app_started_during_the_download() {
	put_app Rckeep old rckeep
	echo starts_app >"$SB/state/curl_mode"
	local apps_before home_before
	apps_before=$(tree_state "$SB/apps")
	home_before=$(tree_state "$SB/home")
	run_install
	assert_refused
	assert_says stderr 'Rckeep was started during the download.'
	assert_says stderr 'Nothing was changed.'
	assert_untouched "$apps_before" "$home_before"
	assert_not_called mv
	assert_not_called open
}

test_a_signal_cleans_up_and_leaves_the_old_app() {
	put_app Rckeep old rckeep
	echo slow >"$SB/state/curl_mode"
	PATH="$FIX/bin:$PATH" HOME="$SB/home" STUB_STATE="$SB/state" STUB_LOG="$SB/log" \
		RCKEEP_INSTALL_SELFTEST=redirect-everything RCKEEP_APPLICATIONS="$SB/apps" \
		"$BASH" <"$SB/install.sh" >"$SB/stdout" 2>"$SB/stderr" &
	local pid=$! waited=0
	while [ ! -f "$SB/state/curl_started" ] && [ "$waited" -lt 50 ]; do
		sleep 0.1
		waited=$((waited + 1))
	done
	kill -TERM "$pid"
	wait "$pid"
	STATUS=$?
	[ "$STATUS" -eq 143 ] || fail "expected exit 143, got $STATUS"
	assert_apps Rckeep.app
	assert_marker Rckeep old
	assert_not_called open
}

# ---------------------------------------------------------------- scenario: The command itself is cut off

test_cut_off_at_any_byte_runs_nothing() {
	put_app Rckeep old rckeep
	local apps_before home_before size length step
	apps_before=$(tree_state "$SB/apps")
	home_before=$(tree_state "$SB/home")
	size=$(wc -c <"$SB/install.sh" | tr -d ' ')
	step=$((size / 80))
	# Every byte near both ends (where the function closes and its call begins), a coarse sweep between.
	# A cut that only drops the final newline is the whole script, so the last length tried is size - 2.
	length=0
	while [ "$length" -le $((size - 2)) ]; do
		head -c "$length" "$SB/install.sh" >"$SB/cut.sh"
		run_install "$SB/cut.sh"
		[ ! -s "$SB/stdout" ] || fail "a script cut at $length bytes printed: $(head -1 "$SB/stdout")"
		[ ! -s "$SB/log/calls" ] || fail "a script cut at $length bytes called: $(head -1 "$SB/log/calls")"
		assert_untouched "$apps_before" "$home_before"
		if [ "$length" -lt 400 ] || [ "$length" -gt $((size - 120)) ]; then
			length=$((length + 1))
		else
			length=$((length + step))
		fi
	done
	# The whole script, minus the newline after its last word, is complete and does run.
	head -c $((size - 1)) "$SB/install.sh" >"$SB/cut.sh"
	run_install "$SB/cut.sh"
	assert_succeeded
}

# ---------------------------------------------------------------- runner

make_stubs
make_tarball good "$APP_ID" new
make_tarball altered "$APP_ID" altered
make_tarball foreign com.example.other new
echo 'this is not a tarball' >"$FIX/garbage.tar.gz"
sha_of "$FIX/garbage.tar.gz" >"$FIX/garbage.sha"

passed=0
failed=0
skipped=0
for name in $(declare -F | sed -n 's/^declare -f \(test_.*\)$/\1/p'); do
	new_sandbox
	( "$name" )
	code=$?
	if [ "$code" -eq 0 ]; then
		passed=$((passed + 1))
		echo "ok - $name"
	elif [ "$code" -eq 77 ]; then
		skipped=$((skipped + 1))
		echo "skipped - $name (needs a user that is not root)"
	else
		failed=$((failed + 1))
		echo "NOT OK - $name"
		for file in stdout stderr; do
			[ -s "$SB/$file" ] && sed "s/^/    $file: /" "$SB/$file"
		done
		sed 's/^/    call: /' "$SB/log/calls"
	fi
done
echo "$passed passed, $failed failed, $skipped skipped"
[ "$failed" -eq 0 ] && [ "$passed" -gt 0 ]
