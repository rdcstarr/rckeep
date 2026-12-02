#!/usr/bin/env bash
# Installs the release into Applications on a runner that has no Rckeep, by its own install.sh. Records where the app is.
# Usage: app/scripts/mac-checks/install-release.sh   (after fetch-release.sh)
set -euo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
# shellcheck source=lib.sh
source "$HERE/lib.sh"
require_tag

release="$MC_WORK/release"
bundle=$(state_get bundle)

if [ -e /Applications/Rckeep.app ]; then
	record install.clean failed "/Applications/Rckeep.app is already there, so this is not a first install"
	exit 1
fi
record install.clean passed "no Rckeep in Applications"

sum=$(shasum -a 256 "$release/$bundle")
sum=${sum%% *}
if grep -qF "'$sum'" "$release/install.sh" && grep -qF "'${TAG#v}'" "$release/install.sh"; then
	record install.stamp passed "install.sh carries version ${TAG#v} and the sum of $bundle"
else
	record install.stamp failed "install.sh is not stamped with version ${TAG#v} and the sum $sum of $bundle"
fi
status=0
bash <"$release/install.sh" >"$MC_OUT/install.log" 2>&1 || status=$?
if [ "$status" -ne 0 ]; then
	record install.run failed "install.sh exited $status: $(tail -n 3 "$MC_OUT/install.log")"
	exit 1
fi
state_set app /Applications/Rckeep.app
record install.run passed "install.sh exited 0 and left $(find /Applications -maxdepth 1 -name 'Rckeep*.app' | tr '\n' ' ')"
