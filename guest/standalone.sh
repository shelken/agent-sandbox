#!/usr/bin/env bash
set -euo pipefail

export HOME=/root
export PATH=/bin:/sbin:/usr/bin
export SB_CONTEXTS_DIR=/run/sb/contexts
export SB_DATA_DIR=/var/lib/sb

runtime=${BASH_SOURCE[0]%/*}
source "$runtime/plan.sh"
source "$runtime/netns.sh"
source "$runtime/registry.sh"
source "$runtime/layout.sh"
source "$runtime/launcher.sh"
