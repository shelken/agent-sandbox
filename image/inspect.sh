#!/usr/bin/env bash
set -euo pipefail

archive=$1
cd "$RUNNER_TEMP"
skopeo copy --quiet --format oci "docker-archive:$archive" oci:guest:ci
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
  echo '### Store paths by unpacked bytes'
  echo '```'
  du -sb "$root"/nix/store/* | sort -nr | sed 's|bundle/rootfs/nix/store/[^-]*-||'
  echo '```'
  echo '### Layers (compressed bytes, digest)'
  echo '```'
  jq -r '.layers[] | [.size, .digest] | @tsv' manifest.json
  echo '```'
} | tee -a "$GITHUB_STEP_SUMMARY"

# Git needs /dev/null; the unpacked image has no VM-provided devices.
touch "$root/dev/null"
sudo chroot "$root" /usr/bin/env -i "$(jq -r '.config.Env[] | select(startswith("PATH="))' config.json)" HOME=/root /bin/sh -ec '
  for tool in bash git bwrap ip iptables flock jq awk grep sed find; do
    command -v "$tool"
  done
  mise --version
  missing=$(mise ls --missing --json)
  echo "$missing" | jq -e "type == \"object\""
  for tool in node pi; do
    if command -v "$tool"; then exit 1; fi
  done
  git init -q /tmp/project
  git -C /tmp/project status
'
