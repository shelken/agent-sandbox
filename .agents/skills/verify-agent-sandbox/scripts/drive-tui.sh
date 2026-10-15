#!/usr/bin/env bash
# 验证 omp TUI 能否在 guest 内启动: 经 sb wrapper 的 exec -t 分配 PTY,
# 运行 SECONDS_TO_RUN 秒后超时截断 (exit 124 为正常)
set -euo pipefail

REPO_DIR="$(cd "$(dirname "$0")/../../../.." && pwd)"
SECONDS_TO_RUN="${1:-60}"
SB="$REPO_DIR/result/bin/sb-default"
[ -x "$SB" ] || { echo "先构建: nix build .#sb-default --accept-flake-config" >&2; exit 1; }

# guest 内工作目录 (宿主 ~/Code 挂在 /workspace)
WORKDIR="${2:-/workspace/active/agent-sandbox}"

TIMEOUT_BIN="$(command -v timeout || command -v gtimeout || true)"
[ -n "$TIMEOUT_BIN" ] || { echo "需要 timeout 或 gtimeout (coreutils)" >&2; exit 1; }

# PTY 由 script(1) 提供, -t 由 wrapper 透传给 msb exec
exec "$TIMEOUT_BIN" "$SECONDS_TO_RUN" script -q /dev/null \
  "$SB" exec -t bash -c "cd '$WORKDIR' && exec omp"
