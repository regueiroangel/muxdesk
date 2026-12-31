#!/usr/bin/env bash
# Draws the screens of the Rune interface to target/ui-shots/, without opening any window.
#
#   scripts/ui-shots.sh                       every picture
#   scripts/ui-shots.sh library narrow es     only the names with all these words
#
# DISPLAY and WAYLAND_DISPLAY are taken away on purpose: a Rune program that cannot draw
# off-screen opens a real window instead, and here it must fail.
set -euo pipefail
cd "$(dirname "$0")/.."
exec nice -n 19 env -u DISPLAY -u WAYLAND_DISPLAY -u WAYLAND_SOCKET \
    CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-4}" \
    cargo run --quiet --locked -p muxdesk-ui --example shots -- "$@"
