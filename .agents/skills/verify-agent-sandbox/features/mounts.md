# 状态隔离与只读配置挂载

挂载必须保证宿主和 guest 的运行状态分别写入自己的磁盘，配置可读而不可被 guest 改写。

## Sub-features

- `mount-state`：`sb-default` 独占 `sb-default-omp` ext4 命名卷，挂到 `/data`；`/root/.omp` 指向该卷。
- `mount-config`：宿主配置、agents、extensions 只读接入，模型配置使用构建时派生的 `models.microsandbox.yml`。
- `mount-skills` 与 `mount-store`：skills、nix-config、nix store 只读接入。
- `mount-isolation`：数据库、WAL/SHM、session、记忆、凭据、缓存与 Linux 插件不与宿主或其他 VM 共同写入。

## How to get to it (user POV)

按 README 构建启动器、首次创建 disk 类型命名卷并启动 VM。项目 `/workspace` 保留读写；所有运行状态写入 guest 的独占卷。

## Driving it with the sb-default CLI

```bash
bun scripts/verify-omp-isolation.ts
./result/bin/sb-default exec findmnt -T /root/.omp/agent
./result/bin/sb-default exec findmnt -T /root/.omp/agent/config.yml
./result/bin/sb-default exec findmnt -T /root/.agents
```

隔离脚本同时保持宿主 SQLite 连接，验证 guest 看不到宿主临时数据库和 session；guest 在同名独立路径写入并关闭第二个 SQLite 连接后，双方 WAL 写入均须正常。脚本验证配置与 skills 只读并自动清理探针。证据在 `artifacts/verify/omp-isolation.json`。

在 guest 创建临时状态标记，依次 `down`、`rm`、`up`，确认标记与 Linux 插件仍在，再删除标记。重建后重新运行隔离检查。

## Gotchas

- 挂载更改需删除并重建 VM；`msb volume rm` 是独立的数据销毁操作，不属于验证或普通清理。
- Home Manager 配置为软链，挂载使用 `follow-root-symlinks` 与 `stat-virt=relaxed`。同绝对路径的 nix-config 与只读 store 用于解析软链。
- 宿主 Darwin 插件与 natives 不挂载；guest 插件必须是 Linux 依赖并保存在状态卷中。
- session 用 `omp session pack/unpack/moved` 显式迁移，不挂载宿主 sessions，不同步活跃 JSONL。
- 一个可写命名磁盘卷只能由一台 VM 使用。配置采用已实测可启动的 `/data` 目标，不直接把磁盘卷挂到 `/root/.omp`。
