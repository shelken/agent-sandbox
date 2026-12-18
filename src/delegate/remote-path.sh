#!/bin/sh
export MISE_AUTO_INSTALL=false
nix="$HOME/.nix-profile/bin:/etc/profiles/per-user/${USER:-$(id -un)}/bin:/run/current-system/sw/bin:/nix/var/nix/profiles/default/bin"
managed="$HOME/.local/share/sb/bin"
shims=${MISE_SHIMS_DIR:-${MISE_DATA_DIR:-$HOME/.local/share/mise}/shims}
other="$HOME/.local/bin:/opt/homebrew/bin:/usr/local/bin"

# SSH 可能继承失效的 shim，只加入 mise 实际选中的工具目录。
rest="$PATH:"
while [ -n "$rest" ]; do
  dir=${rest%%:*}
  rest=${rest#*:}
  case "${dir%/}" in
    ""|"$shims"|"$managed") continue ;;
  esac
  other="$other:$dir"
done

export PATH="$nix:$other:$managed"
if command -v mise >/dev/null 2>&1; then
  selected=
  for name in sb msb gh; do
    exe=$(mise which "$name" </dev/null 2>/dev/null) || continue
    [ -x "$exe" ] && selected="$selected:${exe%/*}"
  done
  PATH="$nix$selected:$other:$managed"
fi
