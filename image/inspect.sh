#!/usr/bin/env bash
set -euo pipefail

source_ref=${1:?usage: image/inspect.sh <source-ref>}
cd "$RUNNER_TEMP"
skopeo copy --quiet --format oci --dest-compress "$source_ref" oci:guest:ci
skopeo inspect --config oci:guest:ci > config.json
skopeo inspect --raw oci:guest:ci > manifest.json
jq -e '.os == "linux" and .architecture == "arm64"' config.json
jq -e '.mediaType == "application/vnd.oci.image.manifest.v1+json" and
  (.layers | length > 0 and all(.mediaType | endswith("+gzip")))' manifest.json

umoci unpack --rootless --image guest:ci bundle
root=bundle/rootfs
{
  echo '## Linux ARM64 Guest'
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
sudo chroot "$root" /usr/bin/env -i "$(jq -r '.config.Env[] | select(startswith("PATH="))' config.json)" HOME=/root /bin/sh -ec '
  test -d /var/run
  mkdir /var/run/netns
  test -d /var/run/netns
  test -r /lib/ld-linux-aarch64.so.1
  test -x /lib/ld-linux-aarch64.so.1
  test -s /etc/ssl/certs/ca-certificates.crt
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
