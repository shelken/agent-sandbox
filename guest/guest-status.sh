#!/usr/bin/env bash
set -euo pipefail

if [[ -z "${SB_CONFIG_DIR:-}" && -f /run/sandbox-config/current/guest-env.sh ]]; then
  # shellcheck source=/dev/null
  source /run/sandbox-config/current/guest-env.sh
fi

missing_json="$(mise ls --missing --json)"
jq -r 'keys[]' <<< "$missing_json"
