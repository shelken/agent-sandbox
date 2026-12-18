#!/bin/sh
set -eu
umask 077

bin="$HOME/.local/share/sb/bin"
mkdir -p "$bin"
work=$(mktemp -d "$bin/.bootstrap.XXXXXXXX")
trap 'rm -rf "$work"' EXIT
cd "$work"

download() {
  curl -qfsSL --proto '=https' --proto-redir '=https' --connect-timeout 10 -o "$2" "$1"
}

verify() {
  if command -v sha256sum >/dev/null; then
    actual=$(sha256sum "$1")
  else
    actual=$(shasum -a 256 "$1")
  fi
  if [ "${actual%% *}" != "$2" ]; then
    echo "$1 SHA-256 校验失败" >&2
    exit 1
  fi
}

export MISE_SHIMS_DIR="$HOME/.local/share/sb/shims"
export MISE_NO_CONFIG=1 MISE_AUTO_INSTALL=false MISE_LOCKFILE=false

while [ "$#" -gt 0 ]; do
  tool=$1 version=$2 url=$3 digest=$4
  shift 4
  if command -v "$tool" >/dev/null; then
    continue
  fi
  replace=false
  if [ -L "$bin/$tool" ] && [ ! -e "$bin/$tool" ]; then
    installs="${MISE_DATA_DIR:-$HOME/.local/share/mise}/installs"
    case "$(readlink "$bin/$tool")" in
      "$installs/http-sb-node-$tool-"*/*/"$tool") replace=true ;;
    esac
  fi
  if ! "$replace" && { [ -e "$bin/$tool" ] || [ -L "$bin/$tool" ]; }; then
    echo "$bin/$tool 已存在但不可用，请检查后重试" >&2
    exit 1
  fi

  if [ "$url" = stdin ]; then
    file=sb.tar.gz
    cat > "$file"
  else
    file=${url##*/}
    if [ "$tool" = sb ]; then
      download "$url.sha256" checksum
      read -r digest name < checksum
      [ "$name" = "$file" ] || { echo "sb 校验文件名不匹配" >&2; exit 1; }
    fi
    download "$url" "$file"
  fi
  verify "$file" "$digest"

  if [ "$tool" = mise ]; then
    chmod 755 "$file"
    "./$file" --version >/dev/null
    ln "$file" "$bin/mise"
    continue
  fi

  spec="http:sb-node-$tool-${digest}[url=file://$work/$file,checksum=sha256:$digest]@$version"
  mise install "$spec" </dev/null
  root=$(mise where "$spec" </dev/null)
  if [ "$tool" = gh ]; then
    root="$root/bin"
  fi
  [ -x "$root/$tool" ] || { echo "安装包中找不到 $tool" >&2; exit 1; }
  "$root/$tool" --version >/dev/null
  case "$tool" in
    sb) "$root/sb" _node probe --help >/dev/null ;;
    gh) "$root/gh" pr create --help >/dev/null ;;
    msb) "$root/msb" inspect --help >/dev/null ;;
  esac
  if "$replace"; then
    ln -s "$root/$tool" "$work/$tool"
    mv -f "$work/$tool" "$bin/$tool"
  else
    ln -s "$root/$tool" "$bin/$tool"
  fi
done
