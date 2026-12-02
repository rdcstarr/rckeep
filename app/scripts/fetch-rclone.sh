#!/usr/bin/env bash
# Installs the pinned rclone release as the Tauri sidecar app/src-tauri/binaries/rclone-<target-triple>.
# Usage: app/scripts/fetch-rclone.sh [target-triple]   (default: the host triple from `rustc -vV`)
# Triples: x86_64-unknown-linux-gnu, aarch64-apple-darwin, x86_64-apple-darwin,
#          universal-apple-darwin (needs `lipo`, so macOS only; builds the two mac binaries first).
set -euo pipefail

RCLONE_VERSION="1.76.0"

# SHA256 of each release zip, pinned here on purpose: nothing is trusted from the download server.
SHA_LINUX_AMD64="b00f00b3266c3764413afe599d3ec316f6f43b3e0ea8a0bc1d186d2133e46df7"
SHA_OSX_ARM64="e72dc90b70f4947a7b72b61bde4a4fbba5777b2874fb448951ffdde67ebd0ab7"
SHA_OSX_AMD64="4f5835733d52b818340f97b1fc0348a70461534d123363a183ca2b660219595a"

APP="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
OUT_DIR="$APP/src-tauri/binaries"
TMP_DIR="$(mktemp -d)"
trap 'rm -rf "$TMP_DIR"' EXIT

# Prints the SHA256 of a file, with sha256sum on Linux and shasum on macOS.
sha256_of() {
	if command -v sha256sum >/dev/null 2>&1; then
		sha256sum "$1" | cut -d' ' -f1
	else
		shasum -a 256 "$1" | cut -d' ' -f1
	fi
}

# Returns success when the installed binary for the triple already reports the pinned version.
is_installed() {
	local bin="$OUT_DIR/rclone-$1"
	[ -x "$bin" ] && "$bin" version 2>/dev/null | head -n1 | grep -qx "rclone v$RCLONE_VERSION"
}

# Downloads, verifies and installs the single-architecture binary for the triple.
fetch_single() {
	local triple="$1" platform sha
	case "$triple" in
	x86_64-unknown-linux-gnu) platform="linux-amd64" sha="$SHA_LINUX_AMD64" ;;
	aarch64-apple-darwin) platform="osx-arm64" sha="$SHA_OSX_ARM64" ;;
	x86_64-apple-darwin) platform="osx-amd64" sha="$SHA_OSX_AMD64" ;;
	*)
		echo "unsupported target triple: $triple" >&2
		exit 1
		;;
	esac

	if is_installed "$triple"; then
		echo "rclone v$RCLONE_VERSION already installed for $triple"
		return
	fi

	local name="rclone-v$RCLONE_VERSION-$platform"
	curl -fsSL -o "$TMP_DIR/$name.zip" "https://downloads.rclone.org/v$RCLONE_VERSION/$name.zip"
	if [ "$(sha256_of "$TMP_DIR/$name.zip")" != "$sha" ]; then
		echo "SHA256 mismatch for $name.zip" >&2
		exit 1
	fi

	unzip -q "$TMP_DIR/$name.zip" -d "$TMP_DIR"
	mkdir -p "$OUT_DIR"
	install -m 755 "$TMP_DIR/$name/rclone" "$OUT_DIR/rclone-$triple"
	echo "installed rclone v$RCLONE_VERSION for $triple"
}

# Joins the two macOS binaries into one universal binary with lipo.
fetch_universal() {
	if ! command -v lipo >/dev/null 2>&1; then
		echo "lipo not found: universal-apple-darwin can only be built on macOS" >&2
		exit 1
	fi

	fetch_single aarch64-apple-darwin
	fetch_single x86_64-apple-darwin

	if is_installed universal-apple-darwin; then
		echo "rclone v$RCLONE_VERSION already installed for universal-apple-darwin"
		return
	fi

	lipo -create -output "$OUT_DIR/rclone-universal-apple-darwin" \
		"$OUT_DIR/rclone-aarch64-apple-darwin" "$OUT_DIR/rclone-x86_64-apple-darwin"
	chmod 755 "$OUT_DIR/rclone-universal-apple-darwin"
	echo "installed rclone v$RCLONE_VERSION for universal-apple-darwin"
}

triple="${1:-$(rustc -vV | sed -n 's/^host: //p')}"

if [ "$triple" = "universal-apple-darwin" ]; then
	fetch_universal
else
	fetch_single "$triple"
fi
