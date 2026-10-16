---
status: accepted
date: 2026-10-16
---

# 统一 sandbox 持久化根目录

以 `~/Data/sandboxes` 作为宿主的 sandbox 数据根目录，microsandbox 使用其下的 `msb` 子目录，缓存单独放入 XDG Cache。入口由 nix-config 的 `home/base/gui/dev/ai/microsandbox/default.nix` 生成为 `~/.microsandbox/config.json`，用 `config.home.homeDirectory` 写入绝对路径。该位置独立于源码仓库、应用私有默认目录和缓存，便于检查、迁移与统一备份。

## Considered Options

- **沿用 `~/.microsandbox` 默认根目录**: 数据散在主目录的隐藏目录里，不利于统一备份与磁盘管理。
- **使用更长的目录名（如 `~/Data/sandboxes/microsandbox`）**: macOS 的 Unix socket 路径上限为 104 字节，实测启动时直接报 socket path too long。
- **为目录组织再造一套运行时或卷注册表**: 与 msb 原生能力重复。

## Consequences

- 保留 msb 原生布局：`db/` 管理数据库、`sandboxes/` VM 根盘与运行状态、`volumes/<机器名>-<用途>/disk.raw` 持久卷、`snapshots/` 快照、`secrets/` 秘密数据。
- 每台机器在 `machines/<name>.yaml` 中显式声明持久化卷名与 guest 挂载点，使用独占的 disk 类型 ext4 卷；创建时明确类型与容量，不得依赖缺失卷被自动建成默认目录卷。
- 新建后检查 `msb volume inspect <卷名>`，确认 Path 位于统一根目录、Kind 为 disk、Filesystem 为 ext4。
- 缓存可重建，单独放入 XDG Cache；同一根目录中的快照不等于独立备份。
- 已有数据时变更全局 `home` 只改变位置、不搬迁数据：须先停机并迁移管理数据库、VM、独立卷与快照，再验证内容及原生路径引用。
- 运行时二进制与 libkrunfw 继续由 mise 配对管理，迁移时须核对改变 `home` 对原生路径解析的影响。

参考：[msb 全局配置与 paths](https://docs.microsandbox.dev/configuration)、[命名卷](https://docs.microsandbox.dev/cli/volume-commands)。
