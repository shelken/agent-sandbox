# agent-sandbox

在 microsandbox 微 VM 上构建声明式 agent 运行环境的仓库：一台 mac 一个常驻 Linux VM，多 agent 进程共享。

## Language

**机器（machine）**:
对应 `machines/<名>.yaml` 原生沙箱配置文件与 `machines/default.nix` 中的工具链声明。`nix build .#sb-<名>` 产出对应的 `sb` CLI。
_Avoid_: 实例、profile

**宿主（host）**:
运行 microsandbox 与 `sb` CLI 的 macOS 机器。guest 通过 `host.microsandbox.internal` 访问其服务。
_Avoid_: 主机、真机

**guest**:
微虚拟机内部的 Linux 环境，即 agent 实际运行的环境。
_Avoid_: 容器、sandbox 内部

**基底（base image）**:
VM 的 OCI 镜像（如 `ubuntu`），msb 在创建沙箱时固化。
_Avoid_: 系统盘、rootfs

**内容层**:
guest 里 omp 本体及其依赖的来源：宿主 `/nix/store` 只读挂载（ADR 0003），零拷贝继承工具链。
_Avoid_: 闭包打包

**配置层**:
guest 内部应用配置与 skills 的解析来源：nix-config 导出的只读纯配置树（`sandbox-config`）与 `~/.agents` 符号链接链。

**状态卷**:
一台 VM 独占的 ext4 命名磁盘卷，保存 omp 数据库、session、记忆、凭据、缓存和 Linux 插件。独立于 VM 生命周期，不与宿主或其他 VM 共同写入（ADR 0005）。

**session 迁移**:
使用 omp 原生 `pack/unpack/moved` 转移会话及其所有权。迁移后双方不共同写入同一个 JSONL；源副本再次接续时分叉。

**sb CLI**:
由 Nix 构建产出的 `sb-<机器名>` 管理工具，负责沙箱生命周期调度（up/exec/shell/ssh/serve/status/down/rm）。
_Avoid_: 管理器、wrapper 脚本

**接入**:
一次 `sb exec` 或 `sb shell` 调用会话。多 agent 并发即同一沙箱 VM 的多次接入。
_Avoid_: 外部连接、长链接
