#!/usr/bin/env bash
set -euo pipefail

export HOME=/root
export PATH=/bin:/sbin:/usr/bin
export SB_CONTEXTS_DIR=/run/sb/contexts
export SB_DATA_DIR=/var/lib/sb
mise_layer=/opt/sandbox-mise
export MISE_DATA_DIR="$mise_layer/data"
export MISE_DOWNLOADS_DIR="$MISE_DATA_DIR/downloads"
export MISE_CACHE_DIR="$mise_layer/cache"

runtime=${BASH_SOURCE[0]%/*}
if [[ $# == 0 ]]; then
  exec bwrap --unshare-all --die-with-parent --chdir / \
    --ro-bind /bin /bin --ro-bind /usr /usr --ro-bind /etc /etc --ro-bind /nix/store /nix/store \
    --dev /dev --proc /proc --tmpfs /tmp --dir "$HOME" \
    --ro-bind "$runtime/mise.toml" /run/mise.toml --ro-bind "$runtime/tools.sh" /run/tools.sh \
    --ro-bind "$mise_layer" "$mise_layer" \
    --ro-bind-try "$SB_DATA_DIR/mise" "$SB_DATA_DIR/mise" -- bash /run/tools.sh
fi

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
if [[ $# -ge 4 ]]; then
  LAYOUT_ARGS+=(--bind "$mise_layer" "$mise_layer")
  LAYOUT_ARGS+=(--ro-bind "$runtime/mise.toml" /run/mise.toml --ro-bind "$runtime/tools.sh" /run/tools.sh)
  set -- "$1" "$2" "$3" bash /run/tools.sh "${@:4}"
fi
source "$runtime/launcher.sh"
