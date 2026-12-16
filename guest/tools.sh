#!/usr/bin/env bash
set -euo pipefail

export MISE_SYSTEM_CONFIG_FILE="${MISE_SYSTEM_CONFIG_FILE:-${BASH_SOURCE[0]%/*}/mise.toml}"
base="${SB_DATA_DIR:-/var/lib/sb}/mise"
shared="${SB_MISE_LAYER:-$base}"
export SB_MISE_DATA_DIR="${SB_MISE_DATA_DIR:-$shared/data}"
export SB_MISE_CACHE_DIR="${SB_MISE_CACHE_DIR:-$shared/cache}"
export MISE_GLOBAL_CONFIG_FILE="${MISE_GLOBAL_CONFIG_FILE:-$base/config.toml}"
export MISE_DATA_DIR="${MISE_DATA_DIR:-$SB_MISE_DATA_DIR}"
export MISE_DOWNLOADS_DIR="${MISE_DOWNLOADS_DIR:-$SB_MISE_DATA_DIR/downloads}"
export MISE_CACHE_DIR="${MISE_CACHE_DIR:-$base/cache}"
export MISE_SHIMS_DIR="${MISE_SHIMS_DIR:-$base/shims}"
export MISE_STATE_DIR="${MISE_STATE_DIR:-$base/state}"
export MISE_AUTO_INSTALL=0

offline() {
  MISE_OFFLINE=1 mise -C / -q "$@"
}

if [[ $# == 0 ]]; then
  declared=$(offline config ls --json)
  active=$(offline ls --current --json)
  jq -nr --argjson declared "$declared" --argjson active "$active" '
    ([$declared[].tools[]] | unique) - [$active | to_entries[] | select(any(.value[]; .installed)) | .key] | .[]'
  exit 0
fi

if [[ "$1" == mise ]]; then
  mkdir -p "$MISE_DOWNLOADS_DIR" "$SB_MISE_CACHE_DIR"
  MISE_CACHE_DIR="$SB_MISE_CACHE_DIR" exec mise "${@:2}"
fi

activate_tools() {
  local dirs
  dirs=$(offline bin-paths)
  if [[ -n "$dirs" ]]; then
    export PATH="$PATH:${dirs//$'\n'/:}"
  fi
}

activate_tools
if command -v -- "$1" >/dev/null; then
  exec -- "$@"
fi

declared=$(offline config ls --json)
tool=$(offline registry --json | jq -r --arg cmd "$1" --argjson declared "$declared" '
  [$declared[].tools[]] as $tools |
  if $tools | index($cmd) then $cmd
  else first(.[] | select(.bins | index($cmd)) | .short | select(IN($tools[]))) // empty end')
if [[ -z "$tool" ]]; then
  echo "sb: 找不到命令 $1，mise 清单未声明提供该命令的工具" >&2
  exit 127
fi
if [[ ! -t 0 ]]; then
  echo "sb: 缺少 $tool，请先执行 sb run mise -C / install $tool" >&2
  exit 1
fi
read -r -p "沙箱缺少 $tool。用 mise 安装并继续？[y/N] " answer
[[ "$answer" == [yY] ]] || exit 1
mkdir -p "$MISE_DOWNLOADS_DIR" "$SB_MISE_CACHE_DIR"
MISE_CACHE_DIR="$SB_MISE_CACHE_DIR" mise -C / install -- "$tool"
activate_tools
exec -- "$@"
