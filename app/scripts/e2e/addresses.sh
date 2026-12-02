#!/usr/bin/env bash
# Prints every address a run with this id uses, one to a line: those of the Rust tests (the labels of tests/e2e/run.rs) and
# the window's. A service that lets only listed addresses register is given this list first.
# Usage: RCKEEP_E2E_EMAIL_PATTERN='e2e-%s@example.org' app/scripts/e2e/addresses.sh <run id>
# The run id is lower-case letters and digits; RCKEEP_E2E_RUN is the same id, given to the tests and to window.sh.
set -euo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
run=${1:?a run id}
pattern=${RCKEEP_E2E_EMAIL_PATTERN:?an address with %s where the run id goes}
if ! [[ $run =~ ^[a-z0-9]+$ ]] || [ "$(grep -o '%s' <<<"$pattern" | wc -l)" -ne 1 ]; then
	echo "the run id is lower-case letters and digits, and the pattern holds %s exactly once" >&2
	exit 2
fi

labels=$(sed -n '/^pub const LABELS/,/^\];/p' "$HERE/../../src-tauri/tests/e2e/run.rs" | grep -o '"[a-z-]*"' | tr -d '"')
for label in $labels window; do
	printf '%s\n' "${pattern/\%s/$run-$label}"
done
