#!/usr/bin/env bash
set -euo pipefail

export HOME=/root
export PATH=/bin:/sbin:/usr/bin
export SB_CONTEXTS_DIR=/run/sb/contexts
export SB_DATA_DIR=/var/lib/sb

runtime=${BASH_SOURCE[0]%/*}
export SB_CONFIG_MOUNT="$runtime/config"
export SB_CONFIG_DIR="$SB_CONFIG_MOUNT/current"
export XDG_CONFIG_HOME="$SB_DATA_DIR/xdg/config"
export XDG_DATA_HOME="$SB_DATA_DIR/xdg/data"
export XDG_CACHE_HOME="$SB_DATA_DIR/xdg/cache"
export XDG_STATE_HOME="$SB_DATA_DIR/xdg/state"
mkdir -p "$XDG_CONFIG_HOME" "$XDG_DATA_HOME" "$XDG_CACHE_HOME" "$XDG_STATE_HOME"
source "$runtime/plan.sh"
source "$runtime/netns.sh"
source "$runtime/registry.sh"
source "$runtime/layout.sh"
source "$runtime/launcher.sh"
