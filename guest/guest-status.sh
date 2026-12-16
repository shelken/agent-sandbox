#!/usr/bin/env bash
set -euo pipefail

if ! command -v mise >/dev/null; then
  echo mise
  exit 0
fi

missing_json="$(mise ls --missing --json)"
jq -r 'keys[]' <<< "$missing_json"
