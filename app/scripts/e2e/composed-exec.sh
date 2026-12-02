#!/usr/bin/env bash
# What the tests ask of the composed stack beyond HTTP: the SQL on its database, or the deletion of an account.
# Usage: composed-exec.sh db                   (the SQL is read from the standard input; rows are printed bare)
#        composed-exec.sh delete <address>
# COMPOSE_ENV names the file of this run's secrets and ports, which composed.sh exports.
set -euo pipefail

# shellcheck source=lib.sh
source "$(dirname "${BASH_SOURCE[0]}")/lib.sh"

case ${1:-} in
	db)
		compose exec -T database psql --quiet --no-align --tuples-only --set ON_ERROR_STOP=1 --username rckeep --dbname rckeep
		;;
	delete)
		# An address that has no account is as good as deleted.
		if ! out=$(compose exec -T api php artisan account:delete "${2:?an address}" --force 2>&1); then
			case $out in
				*"No account has that address"*) ;;
				*)
					echo "$out" >&2
					exit 1
					;;
			esac
		fi
		;;
	*)
		echo "usage: composed-exec.sh db | delete <address>" >&2
		exit 2
		;;
esac
