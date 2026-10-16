---
status: accepted
date: 2026-10-16
---

# omp 状态卷独占与只读配置共享

宿主与 guest 通过 virtiofs 同时访问 `agent.db` 时，guest 关闭 SQLite 连接会删除宿主仍在使用的 WAL/SHM，实际数据库因此发生表损坏。每台 VM 因而独占一个 ext4 命名卷承载数据库、session、记忆、凭据、缓存与 Linux 插件，只有配置、agent 定义、extension 源码和 skills 从宿主只读接入；该决策取代宿主与 guest 共享同一个 `~/.omp` 目录的旧做法。

## Considered Options

- **宿主与 guest 共享同一个 `~/.omp` 目录**: 跨内核并发写 SQLite WAL 无法协调锁与文件生命周期，实测报 `SQLITE_IOERR_VNODE`（6922）并损坏表。
- **每次销毁 VM 时重新初始化环境**: 丢失既有 session、记忆与插件状态，开发体验断裂。

## Consequences

- 命名卷须先以 `msb volume create sb-default-omp --kind disk --size 8G` 创建；`down`、`rm` 与重建 VM 都不删除该卷，删除卷是独立的数据销毁操作。
- 每台机器使用独立卷名；宿主不打开卷内数据库，其他 VM 不同时挂载同一可写卷。
- guest 的凭据通过自身登录或显式 `omp auth import` 管理，不自动复制 OAuth 登录；Linux 插件在 guest 内安装并随卷保留。
- session 迁移走 `omp session pack`、目标环境 `unpack --cwd`、源环境 `moved --to`，不双向同步正在写入的 JSONL。
- 宿主保留原始 `models.yml`，nix-config 结构化派生 `models.microsandbox.yml` 只替换 loopback `baseUrl` 主机名，guest 只读挂载派生文件。
- 挂载与并发边界由 `bun scripts/verify-omp-isolation.ts` 验证，证据落在 `artifacts/verify/omp-isolation.json`。

参考：[SQLite WAL 使用约束](https://www.sqlite.org/wal.html)、[msb 持久卷](https://docs.microsandbox.dev/sandboxes/volumes)。
