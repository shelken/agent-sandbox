#!/usr/bin/env bash
set -euo pipefail

if [[ -z "${SB_DATA_DIR:-}" && -f "${SB_CONFIG_DIR:-/run/sandbox-config/current}/guest-env.sh" ]]; then
  # shellcheck source=/dev/null
  source "${SB_CONFIG_DIR:-/run/sandbox-config/current}/guest-env.sh"
fi

missing_json="$(mise ls --missing --json)"
jq -r 'keys[]' <<< "$missing_json"
