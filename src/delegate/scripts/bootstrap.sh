#!/bin/sh
set -eu

MISE_DARWIN_ARM64_VERSION=v2026.12.10
MISE_DARWIN_ARM64_SHA256=381a5f05f3ad9c93f36a7c89fd9cbfdb30842b9522ac90c9133552afe3b2390b
MISE_LINUX_ARM64_VERSION=v2026.12.10
MISE_LINUX_ARM64_SHA256=082f139671d9595461e7c26f2847b076c55b58823d539265da9aaa85a4e962ad
MISE_LINUX_X64_VERSION=v2026.12.10
MISE_LINUX_X64_SHA256=c8e14b5921c56735417a9d9b5e54f18d829f26905a142d3584a7dace80b21b98

export PATH="$HOME/.nix-profile/bin:/etc/profiles/per-user/${USER:-$(id -un)}/bin:/run/current-system/sw/bin:/nix/var/nix/profiles/default/bin:$HOME/.local/share/mise/shims:$HOME/.local/bin:/opt/homebrew/bin:$PATH"

platform="${1:?missing platform}"
install_mise="${2:?missing install_mise}"
shift 2

if [ "$install_mise" = "1" ]; then
  case "$platform" in
    darwin/arm64) ver="$MISE_DARWIN_ARM64_VERSION"; asset="macos-arm64"; sha="$MISE_DARWIN_ARM64_SHA256" ;;
    linux/arm64)  ver="$MISE_LINUX_ARM64_VERSION";  asset="linux-arm64-musl"; sha="$MISE_LINUX_ARM64_SHA256" ;;
    linux/x86_64) ver="$MISE_LINUX_X64_VERSION";    asset="linux-x64-musl";   sha="$MISE_LINUX_X64_SHA256" ;;
    *) echo "unsupported platform: $platform" >&2; exit 1 ;;
  esac

  tmp="$(mktemp "${TMPDIR:-/tmp}/sb-mise.XXXXXX")"
  trap 'rm -f "$tmp"' EXIT
  curl -fsSL -o "$tmp" "https://github.com/jdx/mise/releases/download/${ver}/mise-${ver}-${asset}"
  if command -v sha256sum >/dev/null 2>&1; then
    printf '%s  %s\n' "$sha" "$tmp" | sha256sum -c -
  elif command -v shasum >/dev/null 2>&1; then
    printf '%s  %s\n' "$sha" "$tmp" | shasum -a 256 -c -
  else
    echo "缺少 sha256sum/shasum，无法校验 mise 哈希" >&2
    exit 1
  fi
  mkdir -p "$HOME/.local/bin"
  cp "$tmp" "$HOME/.local/bin/mise"
  chmod 755 "$HOME/.local/bin/mise"
  rm -f "$tmp"
  trap - EXIT
fi

if [ "$#" -gt 0 ]; then
  MISE_MINIMUM_RELEASE_AGE=0 mise use -g "$@"
  mise reshim
fi
