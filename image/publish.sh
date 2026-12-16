#!/usr/bin/env bash
set -euo pipefail

cd "$RUNNER_TEMP"
image="ghcr.io/$GITHUB_REPOSITORY/guest"
tag="sha-$GITHUB_SHA"
export REGISTRY_AUTH_FILE="$RUNNER_TEMP/ghcr-auth.json"
trap 'rm -f "$REGISTRY_AUTH_FILE"' EXIT
printf '%s' "$GHCR_TOKEN" | skopeo login --username "$GITHUB_ACTOR" --password-stdin ghcr.io
unset GHCR_TOKEN

skopeo copy --preserve-digests --digestfile guest.digest oci:guest:ci "docker://$image:$tag"
digest=$(<guest.digest)
[[ "$digest" == "$(jq -er '.manifests[0].digest' guest/index.json)" ]]

{
  echo "## GHCR · $tag"
  echo "\`$image@$digest\`"
  if skopeo inspect --no-creds --raw "docker://$image@$digest" >/dev/null; then
    echo '匿名读取 manifest 成功。通过独立 PR 更新 CLI 固定的镜像摘要。'
  else
    echo '镜像已推送，匿名读取 manifest 失败。首次发布请在 GitHub Package settings 将可见性改为 Public，确认可匿名读取后再更新 CLI。'
  fi
} | tee -a "$GITHUB_STEP_SUMMARY"
