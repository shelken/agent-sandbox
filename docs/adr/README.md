# ADR 索引

| 编号 | 标题 | 状态 |
|---|---|---|
| [0001](0001-scope-mac-first.md) | 第一期范围:本地 mac 单 VM,homelab/k8s 缓议 | 已接受 |
| [0002](0002-runtime-microsandbox.md) | 运行时选 microsandbox(libkrun 系微 VM) | 已接受 |
| [0003](0003-base-ubuntu-nix-closure.md) | 基底:ubuntu OCI + nix closure 卷挂 /nix/store | 已被 0012 取代 |
| [0004](0004-ssh-msb-serve.md) | SSH:msb ssh serve, guest 内不装 sshd | 已接受 |
| [0005](0005-agent-location.md) | agent 进程跑在 VM 内,宿主只做入口 | 已接受 |
| [0006](0006-state-split.md) | 状态分层:agent 状态挂宿主,缓存留 VM 磁盘 | 已接受(部分被 0012 修正) |
| [0007](0007-network-default-open.md) | 网络默认开放,白名单作为覆盖层能力 | 已接受 |
| [0008](0008-secrets-sops-msb-proxy.md) | secrets:sops + msb secret proxy(占位符注入) | 方向已接受,未实施 |
| [0009](0009-repo-standalone.md) | 独立仓库,预置配置以 nix-config 为唯一源 | 已接受 |
| [0010](0010-darwin-build-platform.md) | 本地构建 derivation 一律 darwin 平台 | 已接受 |
| [0011](0011-agent-cli-source.md) | agent CLI 与预置配置进 VM 的路径(混合) | 已被 0012 取代 |
| [0012](0012-content-layer-host-store.md) | 内容层:直挂宿主 store + nix-config,不自建 closure | 已接受 |
