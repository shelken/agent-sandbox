#!/usr/bin/env bash
set -euo pipefail

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
root="$work/agent-sandbox"
lib="$root/libexec"
mkdir -p "$root/bin" "$lib/bin" "$lib/py"

fetch() {
  curl -fsSL --retry 3 "$1" -o "$2"
  printf '%s  %s\n' "$3" "$2" | shasum -a 256 -c -
}

fetch 'https://github.com/astral-sh/python-build-standalone/releases/download/20261215/cpython-3.13.18%2B20261215-aarch64-apple-darwin-install_only_stripped.tar.gz' \
  "$work/python.tar.gz" d48c41b0e03bb060c3a87e18b00e4b1947671fb0286fa6c9066e1637f40c82c8
tar -xzf "$work/python.tar.gz" -C "$lib"

fetch https://github.com/mikefarah/yq/releases/download/v4.54.1/yq_darwin_arm64 \
  "$lib/bin/yq" fee511a181bd8b3e6b7da98842b41973bfac8cd3bcd341ed29a584620b5b2844
fetch https://raw.githubusercontent.com/mikefarah/yq/v4.54.1/LICENSE \
  "$lib/yq-LICENSE" 697db34dabb21562fe84487a2ccd031fbd45382b89c2cbdec8ef31682c486040
chmod +x "$lib/bin/yq"

install -m 755 packaging/sb "$root/bin/sb"
cp -R py/sb "$lib/py/"
cp -R guest "$lib/"
COPYFILE_DISABLE=1 tar --exclude '__pycache__' -czf agent-sandbox-darwin-arm64.tar.gz -C "$work" agent-sandbox
