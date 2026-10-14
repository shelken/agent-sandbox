# agent-sandbox

microsandbox 微 VM 上的声明式 agent 运行环境。本地 mac 第一期；homelab/k8s 形态后续从同一基底扩展。

设计定稿见 home-ops [issue #1607](https://github.com/shelken/home-ops/issues/1607)。

## 形态

一台机器一个常驻沙箱 VM。多个 agent 进程（omp / pi / claude-code 会话）各自 `sb exec` / `sb ssh` 接入同一个 VM——同真机多终端模型，资源上限由配置写死。

- **基底**：ubuntu OCI 镜像 + nix closure（工具集、预置 skills、AGENTS.md 的扩展点）以卷挂入 `/nix/store`
- **声明式**：nix 产 msb conf（image / 资源 / 挂载 / 网络），机器差异只在 `machines/` 里一个 attr
- **持久化**：agent 状态与项目目录 bind-mount 宿主（重建基底不丢）；mise/nix 缓存留 VM 磁盘
- **SSH**：`msb ssh serve` 暴露 `127.0.0.1:2222`，guest 内无 sshd；`sb ssh-config` 写宿主 `~/.ssh/config`

## 前置依赖

- nix（本机已配 `extra-platforms = aarch64-linux`）
- msb ≥ 0.7.7（`mise install microsandbox`；wrapper 继承环境 PATH，不打包避免锁死旧版）

## 快速上手

```bash
nix build .#sb-default          # 构建本机 wrapper（机器名 = machines/ 里的 attr）
./result/bin/sb-default up      # 创建并启动 VM（首次拷贝 closure 到用户目录）
./result/bin/sb-default exec rg --version   # VM 内以 nix 工具 PATH 执行
./result/bin/sb-default shell   # 交互 shell
./result/bin/sb-default ssh     # 原生 SSH 会话
```

外部 SSH 客户端（scp / rsync / VS Code）：

```bash
sb-default serve &              # 暴露 127.0.0.1:2222（前台进程）
sb-default ssh-config           # 幂等写 ~/.ssh/config
ssh sb-default
```

## 机器覆盖层

`machines/default.nix` 每台机器一个 attr，差异集中在此：

| 字段 | 默认值 | 作用 |
|---|---|---|
| `image` | `ubuntu` | 基底 OCI 镜像 |
| `cpus` / `memory` | 4 / 8G | VM 资源上限（所有 agent 共享） |
| `mounts` | `~/Code:/workspace`、`~/.omp:/root/.omp` | 宿主 bind 挂载（支持 `${HOME}`） |
| `network` | `public` | `public` / `none` / `open` 或规则 attrset（白名单收紧用） |
| `tools` | bash、coreutils、rg、fd、git、gh、jq、curl、mise | closure 工具集（aarch64-linux 包）；agent CLI 预置从这里扩展 |

新机器：加一个 attr，`nix build .#sb-<name>`。

## 范围外（下一步增量）

- secrets 注入（sops + `msb --secret KEY=val@host`，host 精确匹配需逐 host 展开）
- 预置 agent CLI（omp / pi / claude-code）与 skills / AGENTS.md 打包进 closure
- 远程 mac、k8s 宿主形态

## 已知坑（实现依据）

- macOS `/nix/store` root-owned 只读，closure 必须拷到用户目录再挂（wrapper 已处理）
- VM 内 PATH 用 entrypoint 脚本设置，不用 `msb --env`（干扰 secret 机制）
- msb host 匹配是精确匹配：`github.com ≠ api.github.com`
