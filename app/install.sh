#!/usr/bin/env bash
# Installs the latest Rckeep release into Applications, safely over whatever is already there.
# Usage: curl -fsSL https://get.rckeep.com | bash
#
# The release job stamps a copy of this file before attaching it to its release: the two assignments
# marked "stamped" below receive the release's version and the SHA-256 of its Rckeep_universal.app.tar.gz,
# so the copy installs exactly the bundle it was published with and refuses to run unstamped.
# The whole body is one function called on the last line, so a download cut short never reaches a command.
#
# Tests only: RCKEEP_INSTALL_SELFTEST=redirect-everything makes RCKEEP_APPLICATIONS and RCKEEP_URL replace the
# Applications folder and the download address; without that exact value both are ignored.
set -euo pipefail

# Installs or replaces Rckeep.app, or changes nothing and says why.
rckeep_install() {
	# Prints one progress line.
	say() {
		printf 'Rckeep: %s\n' "$*"
	}

	# Stops before anything was changed.
	refuse() {
		printf 'Rckeep: %s Nothing was changed.\n' "$*" >&2
		exit 1
	}

	# Stops because a step failed; the exit trap puts back whatever the swap had moved.
	die() {
		trap '' INT TERM HUP
		printf 'Rckeep: install failed: %s\n' "$*" >&2
		exit 1
	}

	# Prints the bundle identifier of the app at $1, or nothing when it has none.
	bundle_id_of() {
		defaults read "$1/Contents/Info" CFBundleIdentifier 2>/dev/null || true
	}

	# Succeeds when Rckeep runs.
	is_running() {
		local asn
		asn=$(lsappinfo find "bundleid=$bundle_id" 2>/dev/null || true)
		case $asn in
			*ASN:*) return 0 ;;
		esac
		pgrep -x rckeep >/dev/null 2>&1
	}

	# Succeeds when something, a dangling symbolic link included, is at the path $1.
	exists() {
		[ -e "$1" ] || [ -L "$1" ]
	}

	# Ignores further signals and exits with the code $1, so nothing can interrupt finish.
	on_signal() {
		trap '' INT TERM HUP
		exit "$1"
	}

	# Takes the new app out of Applications when it was already put there, and puts the moved-aside app back; fails
	# when it cannot be put back. Sets restored_old when it put the app back.
	put_back() {
		local failed=0
		# The new app leaves $work/new when it is moved, so that, and not a flag set after the move, says it was placed.
		if ! exists "$work/new/Rckeep.app"; then
			rm -rf "${apps:?}/Rckeep.app" || failed=1
		fi
		if exists "$work/old/Rckeep.app"; then
			if exists "$apps/Rckeep.app" || ! mv "$work/old/Rckeep.app" "$apps/Rckeep.app"; then
				failed=1
			else
				restored_old=1
			fi
		fi
		return "$failed"
	}

	# Runs on every way out: undoes an unfinished swap, then removes the work folder unless it still holds an app.
	finish() {
		local status=$?
		trap '' INT TERM HUP
		trap - EXIT
		if [ -n "$swapping" ]; then
			if put_back; then
				if [ -n "$restored_old" ]; then
					say 'The app that was installed before has been put back.' >&2
				else
					say 'Nothing was installed.' >&2
				fi
			else
				say "Could not put back the app that was installed before; it is kept in $work." >&2
				work=''
			fi
		fi
		if [ -n "$work" ] && ! rm -rf "$work"; then
			say "Could not remove $work; delete it by hand." >&2
		fi
		exit "$status"
	}

	local bundle_id='com.rckeep.desktop'
	local version='@VERSION@'  # stamped
	local sha256='@SHA256@'  # stamped
	local url=''
	apps='/Applications'
	work=''
	swapping=''
	restored_old=''

	trap finish EXIT
	trap 'on_signal 130' INT
	trap 'on_signal 143' TERM
	trap 'on_signal 129' HUP

	if [ "${RCKEEP_INSTALL_SELFTEST:-}" = 'redirect-everything' ]; then
		apps=${RCKEEP_APPLICATIONS:-$apps}
		url=${RCKEEP_URL:-}
	fi

	local os product major
	os=$(uname -s 2>/dev/null || echo unknown)
	if [ "$os" != 'Darwin' ]; then
		refuse "Rckeep installs on macOS 13 or later only, and this is $os."
	fi
	product=$(sw_vers -productVersion 2>/dev/null || true)
	major=${product%%.*}
	case $major in
		'' | *[!0-9]*) refuse 'The macOS version could not be read.' ;;
	esac
	if [ "$major" -lt 13 ]; then
		refuse "Rckeep needs macOS 13 or later, and this Mac has $product."
	fi

	case $version in
		'' | *[!0-9.]*) refuse 'This copy of the script was not made by a release.' ;;
	esac
	case $sha256 in
		'' | *[!0-9a-f]*) refuse 'This copy of the script was not made by a release.' ;;
	esac
	if [ "${#sha256}" -ne 64 ]; then
		refuse 'This copy of the script was not made by a release.'
	fi
	if [ -z "$url" ]; then
		url="https://github.com/rdcstarr/rckeep/releases/download/v$version/Rckeep_universal.app.tar.gz"
	fi

	if [ ! -d "$apps" ] || [ ! -w "$apps" ]; then
		refuse "This user cannot write to $apps."
	fi
	if is_running; then
		refuse 'Rckeep is running. Quit it from its menu bar icon, then run the command again.'
	fi

	local installed=''
	if exists "$apps/Rckeep.app"; then
		if [ "$(bundle_id_of "$apps/Rckeep.app")" != "$bundle_id" ]; then
			refuse "$apps/Rckeep.app is another app or an earlier version of Rckeep; move it to the Trash first."
		fi
		installed=1
	fi

	work=$(mktemp -d "$apps/.rckeep-install.XXXXXX") || refuse "This user cannot write to $apps."

	say "Downloading Rckeep $version..."
	curl -fsSL --connect-timeout 30 --proto '=https' --proto-redir '=https' \
		-o "$work/Rckeep.tar.gz" "$url" || die 'the download did not finish. Check the connection and run the command again.'

	say 'Checking the download...'
	local sum
	sum=$(shasum -a 256 "$work/Rckeep.tar.gz") || die 'the download could not be checked.'
	sum=${sum%% *}
	if [ "$sum" != "$sha256" ]; then
		die 'the download is not the one published with this release, so it was not installed.'
	fi

	mkdir "$work/new" "$work/old"
	tar -xzf "$work/Rckeep.tar.gz" -C "$work/new" || die 'the download could not be unpacked.'
	if [ ! -d "$work/new/Rckeep.app" ] || [ "$(bundle_id_of "$work/new/Rckeep.app")" != "$bundle_id" ]; then
		die 'the download does not hold Rckeep.'
	fi
	# curl and tar leave no quarantine mark; this makes sure of it.
	xattr -dr com.apple.quarantine "$work/new/Rckeep.app" 2>/dev/null || true

	# The app may have been started while the download ran.
	if is_running; then
		refuse 'Rckeep was started during the download. Quit it, then run the command again.'
	fi

	say 'Installing...'
	swapping=1
	if [ -n "$installed" ]; then
		mv "$apps/Rckeep.app" "$work/old/Rckeep.app" || die 'Rckeep.app could not be moved aside.'
	fi
	if exists "$apps/Rckeep.app"; then
		die "$apps/Rckeep.app is in the way."
	fi
	mv "$work/new/Rckeep.app" "$apps/Rckeep.app" || die 'the new app could not be put in place.'
	swapping=''

	say "Rckeep $version is installed."
	if ! open "$apps/Rckeep.app"; then
		say "Could not open it; open Rckeep from $apps."
	fi
}

rckeep_install
