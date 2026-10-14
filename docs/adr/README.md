# ADR 索引

| 编号 | 标题 | 状态 |
|---|---|---|
| [0001](0001-scope-mac-first.md) | 第一期范围:本地 mac 单 VM,homelab/k8s 缓议 | 已接受 |
| [0002](0002-runtime-microsandbox.md) | 运行时选 microsandbox(libkrun 系微 VM) | 已接受 |
| [0003](0003-base-ubuntu-nix-closure.md) | 基底:ubuntu OCI + nix closure 卷挂 /nix/store | 已接受 |
| [0004](0004-ssh-msb-serve.md) | SSH:m sb ssh serve, guest 内不装 sshd | 已接受 |
| [0005](0005-agent-location.md) | agent 进程跑在 VM 内,宿主只做入口 | 已接受 |
| [0006](0006-state-split.md) | 状态分层:agent 状态挂宿主,缓存留 VM 磁盘 | 已接受 |
| [0007](0007-network-default-open.md) | 网络默认开放,白名单作为覆盖层能力 | 已接受 |
| [0009](0009-repo-standalone.md) | 独立仓库,预置配置以 nix-config 为唯一源 | 已接受 |
| [0010](0010-darwin-build-platform.md) | 本地构建 derivation 一律 darwin 平台 | 已接受 |
| [0011](0011-agent-cli-source.md) | agent CLI 走 llm-agents closure,配置/skills 走宿主挂载(混合) | 已接受 |
