#!/usr/bin/env bash
set -euo pipefail

source_ref=${1:?usage: image/inspect.sh <source-ref> [arch]}
arch=${2:-arm64}
case "$arch" in
  arm64) ld_path=/lib/ld-linux-aarch64.so.1 ;;
  amd64) ld_path=/lib64/ld-linux-x86-64.so.2 ;;
  *) echo "unsupported arch: $arch" >&2; exit 1 ;;
esac

cd "$RUNNER_TEMP"
rm -rf guest bundle config.json manifest.json
skopeo copy --quiet --format oci --dest-compress "$source_ref" oci:guest:ci
skopeo inspect --config oci:guest:ci > config.json
skopeo inspect --raw oci:guest:ci > manifest.json
jq -e --arg arch "$arch" '.os == "linux" and .architecture == $arch' config.json
jq -e '.mediaType == "application/vnd.oci.image.manifest.v1+json" and
  (.layers | length > 0 and all(.mediaType | endswith("+gzip")))' manifest.json

umoci unpack --rootless --image guest:ci bundle
root=bundle/rootfs
{
  echo "## Linux ${arch} Guest"
  jq -r '"Compressed layers: \([.layers[].size] | add) bytes (\(.layers | length) layers)"' manifest.json
  echo '### Installed deb packages by size (KiB)'
  echo '```'
  dpkg-query --admindir="$root/var/lib/dpkg" -W -f='${Installed-Size}\t${Package}\n' |
    sort -nr
  echo '```'
  echo '### Layers (compressed bytes, digest)'
  echo '```'
  jq -r '.layers[] | [.size, .digest] | @tsv' manifest.json
  echo '```'
} | tee -a "$GITHUB_STEP_SUMMARY"

# Git needs /dev/null; the unpacked image has no VM-provided devices.
touch "$root/dev/null"
sudo chroot "$root" /usr/bin/env -i "$(jq -r '.config.Env[] | select(startswith("PATH="))' config.json)" HOME=/root LD_PATH="$ld_path" /bin/sh -ec '
  test -d /var/run
  mkdir /var/run/netns
  test -d /var/run/netns
  test -r "$LD_PATH"
  test -x "$LD_PATH"
  test -s /etc/ssl/certs/ca-certificates.crt
  test "$(id -un 1000)" = sandbox
  test "$(id -gn 1000)" = sandbox
  for tool in bash git bwrap ip iptables flock jq awk grep sed find curl xz unzip ssh mise; do
    command -v "$tool"
  done
  bwrap --version
  iptables --version
  mise --version
  mise ls --missing --json | jq -e "type == \"object\""
  for tool in node pi; do
    if command -v "$tool" >/dev/null 2>&1; then
      echo "unexpected tool: $tool" >&2
      exit 1
    fi
  done
  git init -q /tmp/project
  git -C /tmp/project status
'
