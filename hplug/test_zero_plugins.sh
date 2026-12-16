#!/bin/sh
# `hp` with no plugins must still generate a runner that compiles. `cargo check` only, so the
# built binaries stay as they are; the full runner is generated again afterwards.
cd "$(dirname "$0")" || exit 1
HP_ONLY=- python3 hp gen || exit 1
(cd .. && ${CARGO:-cargo} check --profile "${HP_PROFILE:-fast}" -j "${HP_JOBS:-4}" -p hplug-runner)
rc=$?
python3 hp gen
[ $rc -eq 0 ] && echo "PASS zero plugins" || echo "FAIL zero plugins"
exit $rc
