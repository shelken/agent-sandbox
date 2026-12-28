# 路线图

当前：**P1.2 已实现，待跨机验收**（追踪 [#21](https://github.com/shelken/agent-sandbox/issues/21)）；P0 已完成（[#1](https://github.com/shelken/agent-sandbox/issues/1)）

## P0：统一运行时与无 Nix Apple Silicon 闭环

- [x] P0.1：Debian slim 镜像与官方 `mise`（[#14](https://github.com/shelken/agent-sandbox/pull/14)）
- [x] P0.2：统一 `Config`、共享 `mise` 层、不可变配置快照（[#15](https://github.com/shelken/agent-sandbox/pull/15)）
- [x] P0.3：Apple Silicon 独立 CLI、双路径验收、移除旧 Nix 路径（[#16](https://github.com/shelken/agent-sandbox/pull/16)、[#17](https://github.com/shelken/agent-sandbox/pull/17)）
- [x] P0.4：宿主 `sb` CLI 从 Python 迁至单文件 Rust，移除仓库 Nix flake（[#18](https://github.com/shelken/agent-sandbox/pull/18)）

## P1：接入另一台机器（[#21](https://github.com/shelken/agent-sandbox/issues/21)）

- [x] P1.1：多架构 Guest 镜像（`linux/arm64` + `linux/amd64`）与不可变 multi-arch 摘要锁定（[#22](https://github.com/shelken/agent-sandbox/pull/22)、[#23](https://github.com/shelken/agent-sandbox/pull/23)）
- [x] P1.2a：SSH 只读探活（不可达 / 未部署 / 异常 / 可接单），派发前检查协议与任务所需工具（[#25](https://github.com/shelken/agent-sandbox/pull/25)）
- [x] P1.2b：`sb up --node` 与交互式派发确认后按需补齐 `mise`、`sb`、`msb` 和 PR 所需的 `gh`，校验 SHA-256 并执行远端 `sb doctor`，首次任务再启动 VM
- [ ] P1.3：远端零落盘运行时下发（本机规则、无凭据通用快照、`git`/`gh`/`msb` 内存凭据）
- [ ] P1.4：跨机验收 `report` 与 `pr`，核对并发、VM 生命周期与凭据残留

## 执行上下文挂载

- [x] `shared_paths` 为所有上下文共享宿主路径，重复路径按只读优先合并
- [x] 自动挂载 Git 主工作区和关联工作区，按 `worktree_root` 创建并挂载每个仓库的工作区父目录

## P2：自动分发（待讨论）

- [ ] 按能力与容量自动选机，保留手动指定
- [ ] 断线核实接单状态，避免重复执行

## 架构索引

- [ADR 0001](docs/adr/0001-unified-runtime-and-optional-nix-enhancement.md)：统一运行时与可选 Nix 增强
- [ADR 0002](docs/adr/0002-debian-slim-guest-with-shared-mise-layer.md)：Debian slim 镜像与共享 `mise` 层
- [ADR 0003](docs/adr/0003-immutable-versioned-config-snapshots.md)：不可变版本化配置快照
- [ADR 0004](docs/adr/0004-remote-node-zero-persisted-secrets.md)：远端运行节点零持久化凭据与本机单源规则下发
