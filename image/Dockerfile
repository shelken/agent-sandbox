FROM debian:trixie-slim@sha256:8aa5a7bf5a1955bddbe7d74fcdd0b91ab30e74362a8b73af672b0481b35b44a0

ENV HOME=/root \
    PATH=/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin

LABEL org.opencontainers.image.source="https://github.com/shelken/agent-sandbox"

RUN set -eux; \
    DEBIAN_FRONTEND=noninteractive apt-get update; \
    DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends \
      bubblewrap \
      iproute2 \
      iptables \
      git \
      jq \
      gawk \
      ca-certificates \
      curl \
      xz-utils \
      unzip \
      openssh-client; \
    rm -rf /var/lib/apt/lists/*

# bwrap --unshare-user --uid 1000 --gid 1000 依赖 /etc/passwd 中存在 UID/GID 1000，避免 shell 提示符显示 I have no name!
RUN set -eux; \
    groupadd -g 1000 sandbox; \
    useradd -u 1000 -g 1000 -M -d /root -s /bin/bash sandbox

ARG TARGETARCH
ARG MISE_ARM64_VERSION=v2026.12.10
ARG MISE_ARM64_SHA256=082f139671d9595461e7c26f2847b076c55b58823d539265da9aaa85a4e962ad
ARG MISE_AMD64_VERSION=v2026.12.10
ARG MISE_AMD64_SHA256=c8e14b5921c56735417a9d9b5e54f18d829f26905a142d3584a7dace80b21b98

RUN set -eux; \
    case "${TARGETARCH:-}" in \
      arm64) mise_ver="${MISE_ARM64_VERSION}"; mise_arch="arm64"; mise_sha256="${MISE_ARM64_SHA256}" ;; \
      amd64) mise_ver="${MISE_AMD64_VERSION}"; mise_arch="x64"; mise_sha256="${MISE_AMD64_SHA256}" ;; \
      *) echo "unsupported TARGETARCH: ${TARGETARCH:-unset}" >&2; exit 1 ;; \
    esac; \
    curl -fsSL -o /tmp/mise \
      "https://github.com/jdx/mise/releases/download/${mise_ver}/mise-${mise_ver}-linux-${mise_arch}-musl"; \
    echo "${mise_sha256}  /tmp/mise" | sha256sum -c -; \
    install -Dm755 /tmp/mise /usr/local/bin/mise; \
    rm -f /tmp/mise
