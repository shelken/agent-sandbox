# 路线图

当前：**P0 已完成**，下一步进入 **P1**（待讨论）；P0 追踪 [#1](https://github.com/shelken/agent-sandbox/issues/1)

## P0：统一运行时与无 Nix Apple Silicon 闭环

- [x] P0.1：Debian slim 镜像与官方 `mise`（[#14](https://github.com/shelken/agent-sandbox/pull/14)）
- [x] P0.2：统一 `Config`、共享 `mise` 层、不可变配置快照（[#15](https://github.com/shelken/agent-sandbox/pull/15)）
- [x] P0.3：Apple Silicon 独立 CLI、双路径验收、移除旧 Nix 路径（[#16](https://github.com/shelken/agent-sandbox/pull/16)、[#17](https://github.com/shelken/agent-sandbox/pull/17)）
- [x] P0.4：宿主 `sb` CLI 从 Python 迁至单文件 Rust，移除仓库 Nix flake（[#18](https://github.com/shelken/agent-sandbox/pull/18)）

## P1：接入另一台机器（待讨论）

- [ ] SSH 探活节点，区分未部署、异常、可接单
- [ ] 用户授权后启用远端节点

## P2：自动分发（待讨论）

- [ ] 按能力与容量自动选机，保留手动指定
- [ ] 断线核实接单状态，避免重复执行

## 架构索引

- [ADR 0001](docs/adr/0001-unified-runtime-and-optional-nix-enhancement.md)：统一运行时与可选 Nix 增强
- [ADR 0002](docs/adr/0002-debian-slim-guest-with-shared-mise-layer.md)：Debian slim 镜像与共享 `mise` 层
- [ADR 0003](docs/adr/0003-immutable-versioned-config-snapshots.md)：不可变版本化配置快照
