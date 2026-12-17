# 0002：Guest 基础镜像改用 Debian slim 并统一同机 `mise` 共享层

日期：2026-12-17
状态：已采纳

Guest 基础镜像必须由 Nix 拼装根文件系统切换为 Debian slim 搭配官方预编译 `mise`，保留 ARM64 CI、GHCR 摘要锁定与 Renovate 定期更新，不预装 Node.js 或 Agent。同机兼容 Linux VM 必须默认共享宿主上的 Linux 专用 `mise` 安装层（`data` 与 `cache` 共享，`state`、`shims`、用户配置与 Agent 会话留在各 VM 数据卷），有 Nix 与无 Nix 宿主走同一套挂载逻辑与 `SB_MISE_LAYER` 环境约定。

## 否决的方案

- **继续用 Nix 拼装极简根文件系统**：真机实测缺少 `/var/run` 与标准 ELF 加载器路径 `/lib/ld-linux-aarch64.so.1`，与 `mise` 安装的上游预编译二进制存在结构性冲突，逐项打补丁维护成本过高。
- **每台 VM 各自独立保存 `mise` 数据，或为独立模式另造第二套共享字段与拆分挂载**：前者造成同机重建与多 VM 重复下载，后者引入重复机制。

## 后果

- 系统基础包的可复现性改由固定 Debian 基础镜像摘要与发布的 Guest 镜像摘要保证。
- 共享目录在同一信任范围内可写，单台 VM 的工具卸载或清理会影响共用同一目录的其他 VM。
- 镜像改动独立于运行时代码，优先在 `main` 合入以尽早通过 ARM64 CI 验证体积、隔离与二进制兼容性。
