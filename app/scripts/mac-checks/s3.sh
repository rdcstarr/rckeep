#!/usr/bin/env bash
# Starts or stops a throwaway S3 storage on this runner: the app's own rclone serving a local folder, with keys made for
# this run. The keys live in $MC_WORK/s3.env, which is never uploaded, and are masked in the log.
# Usage: app/scripts/mac-checks/s3.sh start|stop   (start after install-release.sh)
set -euo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
# shellcheck source=lib.sh
source "$HERE/lib.sh"

case ${1:-} in
	start)
		cp "$(state_get app)/Contents/MacOS/rclone" "$MC_WORK/rclone"
		key=$(openssl rand -hex 8)
		secret=$(openssl rand -hex 16)
		echo "::add-mask::$key"
		echo "::add-mask::$secret"
		mkdir -p "$MC_WORK/bucket/mc-bucket"
		umask 077
		printf 'S3_ADDR=http://127.0.0.1:18080\nS3_BUCKET=mc-bucket\nS3_KEY=%s\nS3_SECRET=%s\n' "$key" "$secret" >"$MC_WORK/s3.env"
		nohup "$MC_WORK/rclone" serve s3 "$MC_WORK/bucket" --addr 127.0.0.1:18080 --auth-key "$key,$secret" \
			>"$MC_WORK/s3.log" 2>&1 </dev/null &
		echo $! >"$MC_WORK/s3.pid"
		for _ in $(seq 1 30); do
			if [ "$(curl -s -o /dev/null -w '%{http_code}' http://127.0.0.1:18080/ || true)" != 000 ]; then
				echo "throwaway storage is up on 127.0.0.1:18080"
				exit 0
			fi
			sleep 1
		done
		echo "the throwaway storage did not come up" >&2
		exit 1
		;;
	stop)
		if [ -f "$MC_WORK/s3.pid" ]; then
			kill "$(cat "$MC_WORK/s3.pid")" 2>/dev/null || true
		fi
		;;
	*)
		echo "usage: s3.sh start|stop" >&2
		exit 1
		;;
esac
