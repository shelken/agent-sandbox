#!/bin/sh
set -eu

export PATH="$HOME/.nix-profile/bin:/etc/profiles/per-user/${USER:-$(id -un)}/bin:/run/current-system/sw/bin:/nix/var/nix/profiles/default/bin:$HOME/.local/share/mise/shims:$HOME/.local/bin:/opt/homebrew/bin:$PATH"

os="$(uname -s 2>/dev/null || echo unknown)"
arch="$(uname -m 2>/dev/null || echo unknown)"
printf 'os=%s\narch=%s\n' "$os" "$arch"
for cmd in sb msb mise git gh curl; do
  printf '%s=%s\n' "$cmd" "$(command -v "$cmd" 2>/dev/null || true)"
done
if [ "$os" = "Linux" ]; then
  if [ ! -e /dev/kvm ]; then
    echo 'kvm=missing'
  elif [ -r /dev/kvm ] && [ -w /dev/kvm ]; then
    echo 'kvm=ok'
  else
    echo 'kvm=no_perm'
  fi
else
  echo 'kvm=na'
fi
