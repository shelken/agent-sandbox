#!/usr/bin/env bash
# Drive the omp TUI over a real PTY.
#
# `sb-default exec` runs the entrypoint without a TTY, so the TUI never renders.
# msb exec -t gives the guest a PTY, and host-side `script` gives that stream an outer
# PTY too, so the TUI's redraw output actually reaches stdout.
#
# Usage: drive-tui.sh [guest-workdir] [seconds]
#   guest-workdir  default /workspace/active/agent-sandbox
#   seconds        default 60 (TUI is killed after this)
#
# Prints the raw TUI stream to stdout. Redirect to a file to keep it as evidence.
set -euo pipefail

REPO_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../../../.." && pwd)"
SB="$REPO_DIR/result/bin/sb-default"
WORKDIR="${1:-/workspace/active/agent-sandbox}"
SECONDS_TO_RUN="${2:-60}"

[ -x "$SB" ] || { echo "missing $SB - run: nix build .#sb-default --accept-flake-config" >&2; exit 1; }

ENTRYPOINT="$(grep -m1 'ENTRYPOINT=' "$SB" | cut -d'"' -f2)"
[ -n "$ENTRYPOINT" ] || { echo "cannot read ENTRYPOINT from $SB" >&2; exit 1; }

exec timeout "$SECONDS_TO_RUN" script -q /dev/null \
  msb exec -t sb-default -- bash "$ENTRYPOINT" bash -c "cd '$WORKDIR' && omp"
