#!/usr/bin/env bash
set -euo pipefail

mode=${1:?usage: image/publish.sh arch <arm64|amd64> | index <digest1> <digest2> [...]}
shift

cd "$RUNNER_TEMP"
image="ghcr.io/$GITHUB_REPOSITORY/guest"
tag="sha-$GITHUB_SHA"

case "$mode" in
  arch)
    arch=${1:?missing arch}
    export REGISTRY_AUTH_FILE="$RUNNER_TEMP/ghcr-auth.json"
    trap 'rm -f "$REGISTRY_AUTH_FILE"' EXIT
    printf '%s' "$GHCR_TOKEN" | skopeo login --username "$GITHUB_ACTOR" --password-stdin ghcr.io
    unset GHCR_TOKEN

    skopeo copy --preserve-digests --digestfile "guest-${arch}.digest" oci:guest:ci "docker://$image:${tag}-${arch}"
    digest=$(<"guest-${arch}.digest")
    [[ "$digest" == "$(jq -er '.manifests[0].digest' guest/index.json)" ]]
    printf '%s\n' "$digest" > "digest-${arch}.txt"
    echo "## GHCR · ${tag}-${arch}" | tee -a "$GITHUB_STEP_SUMMARY"
    echo "\`$image@$digest\`" | tee -a "$GITHUB_STEP_SUMMARY"
    ;;
  index)
    if [[ "$#" -lt 2 ]]; then
      echo "index mode requires at least two arch digests" >&2
      exit 1
    fi
    export DOCKER_CONFIG="$RUNNER_TEMP/docker-config"
    mkdir -p "$DOCKER_CONFIG"
    trap 'rm -rf "$DOCKER_CONFIG"' EXIT
    printf '%s' "$GHCR_TOKEN" | docker login ghcr.io --username "$GITHUB_ACTOR" --password-stdin
    unset GHCR_TOKEN

    sources=()
    for d in "$@"; do
      sources+=("$image@$d")
    done
    docker buildx imagetools create -t "$image:$tag" "${sources[@]}"

    skopeo inspect --no-creds --raw "docker://$image:$tag" > index.json
    index_digest="sha256:$(sha256sum index.json | awk '{print $1}')"
    jq -e '
      (.manifests | length) == 2 and
      any(.manifests[]; .platform.os == "linux" and .platform.architecture == "arm64") and
      any(.manifests[]; .platform.os == "linux" and .platform.architecture == "amd64")
    ' index.json >/dev/null
    skopeo inspect --no-creds --raw "docker://$image@$index_digest" >/dev/null

    {
      echo "## GHCR Multi-Arch · $tag"
      echo "\`$image@$index_digest\`"
      echo '匿名读取 multi-arch manifest（linux/arm64 + linux/amd64）成功。通过独立 PR 更新 CLI 固定的镜像摘要。'
    } | tee -a "$GITHUB_STEP_SUMMARY"
    ;;
  *)
    echo "unknown mode: $mode" >&2
    exit 1
    ;;
esac
