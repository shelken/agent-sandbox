#!/bin/sh
set -eu
nix="$HOME/.nix-profile/bin:/etc/profiles/per-user/${USER:-$(id -un)}/bin:/run/current-system/sw/bin:/nix/var/nix/profiles/default/bin"
bin="$HOME/.local/share/sb/bin"
export MISE_AUTO_INSTALL=false SB_NODE_NIX_PATH="$nix"
export PATH="$nix:$HOME/.local/bin:/opt/homebrew/bin:/usr/local/bin:$PATH:$bin"

if [ "$1" = seed ]; then
  digest=$2
  shift 2
  umask 077
  work=$(mktemp -d "$HOME/.sb-XXXXXX")
  trap 'rm -rf "$work"' EXIT
  archive="$work/sb.tar.gz"
  cat > "$archive"
  if command -v sha256sum >/dev/null; then
    actual=$(sha256sum "$archive")
  else
    actual=$(shasum -a 256 "$archive")
  fi
  [ "${actual%% *}" = "$digest" ] || { echo 'sb SHA-256 校验失败' >&2; exit 1; }
  tar -xzf "$archive" -C "$work" sb
  "$work/sb" _node bootstrap --archive "$archive" "$@"
  exit 0
fi

shims=${MISE_SHIMS_DIR:-${MISE_DATA_DIR:-$HOME/.local/share/mise}/shims}
resolve() {
  exe=$(PATH=$nix command -v "$1" || mise which "$1" </dev/null 2>/dev/null || command -v "$1" || :)
  if [ "$exe" = "$shims/$1" ]; then exe="$bin/$1"; fi
  [ -x "$exe" ] && printf '%s' "$exe"
}
sb=$(resolve sb || :)
if [ -x "$sb" ]; then
  exec "$sb" "$@"
fi

[ "$1" = _node ] && [ "$2" = probe ] || { echo '找不到远端 sb' >&2; exit 1; }
os=$(uname -s)
kvm=ok
if [ "$os" = Linux ]; then
  if [ ! -e /dev/kvm ]; then kvm=missing
  elif [ ! -r /dev/kvm ] || [ ! -w /dev/kvm ]; then kvm=denied
  fi
fi
printf 'sb-host %s %s %s' "$os" "$(uname -m)" "$kvm"
for tool in git msb gh; do
  if ! resolve "$tool" >/dev/null; then
    printf ' %s' "$tool"
  fi
done
printf '\n'
