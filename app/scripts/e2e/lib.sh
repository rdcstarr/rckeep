#!/usr/bin/env bash
# Shared by the scripts that start the composed stack; sourced, never run.

E2E_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO="$(cd "$E2E_DIR/../../.." && pwd)"
API="$REPO/api"
# shellcheck disable=SC2034 # read by the scripts that source this file
APP="$REPO/app"

# Runs docker compose on the composed stack, which has its own project name, network and volumes.
# COMPOSE_ENV names the file of the secrets and ports of this run, and COMPOSE_EXTRA, when set, a file laid over both.
compose() {
	local files=(-f "$API/compose.yaml" -f "$API/compose.test.yaml")
	if [ -n "${COMPOSE_EXTRA:-}" ]; then
		files+=(-f "$COMPOSE_EXTRA")
	fi
	COMPOSE_PROJECT_NAME='' docker compose --project-name rckeep-test --env-file "$COMPOSE_ENV" "${files[@]}" "$@"
}
