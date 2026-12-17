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

ARG MISE_VERSION=v2026.12.10
ARG MISE_SHA256=082f139671d9595461e7c26f2847b076c55b58823d539265da9aaa85a4e962ad

RUN set -eux; \
    curl -fsSL -o /tmp/mise \
      "https://github.com/jdx/mise/releases/download/${MISE_VERSION}/mise-${MISE_VERSION}-linux-arm64-musl"; \
    echo "${MISE_SHA256}  /tmp/mise" | sha256sum -c -; \
    install -Dm755 /tmp/mise /usr/local/bin/mise; \
    rm -f /tmp/mise
