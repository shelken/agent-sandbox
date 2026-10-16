# agent-sandbox

microsandbox 微 VM 上的声明式 agent 运行环境。一台 mac 一个常驻 Linux VM，多个 agent 进程共享接入。omp / pi / claude-code 等会话各自 `sb exec` / `sb shell` 接入，同真机多终端模型。设计定稿见 home-ops [issue #1607](https://github.com/shelken/home-ops/issues/1607)。

## 它解决什么

在 mac 上跑 agent（omp 等）时，agent 依赖 nix-config 管理的配置、skills、Home Manager 软链，以及宿主的 nix store。这个仓库用 microsandbox 起 Linux 微 VM，共享项目代码，只读接入配置和工具；数据库、会话、凭据、记忆和 Linux 插件保存在每台 VM 独占的 ext4 卷中。

## 前置

- nix（本机已配 `extra-platforms = aarch64-linux`）
- msb ≥ 0.7.7
  ```bash
  mise install microsandbox@0.7.7 && mise use -g microsandbox@0.7.7
  ```
- nix-config 的 Home Manager 已生成 `~/.omp/agent/models.microsandbox.yml`。
- nix-config 的 Home Manager 已生成 `~/.microsandbox/config.json`，统一设置 msb 存储根目录。

## 快速上手

```bash
nix build .#sb-default --accept-flake-config
msb volume create sb-default-omp --kind disk --size 8G  # 首次创建
./result/bin/sb-default up
```

`--accept-flake-config` 信任 `cache.numtide.com`（omp 产物所在缓存）。`up` 幂等：VM 已存在则启动，保留创建时的配置；更改挂载需 `rm` 后重新 `up`。命名卷独立于 VM，`rm` 不删除 omp 数据。

## 日常操作

```bash
./result/bin/sb-default shell                    # 交互 shell (带 nix 工具 PATH)
./result/bin/sb-default exec rg --version        # 单发命令 (带 nix 工具 PATH)
./result/bin/sb-default exec -t bash -c 'omp'     # 需要 PTY 的 TUI 命令
./result/bin/sb-default status                    # 查看状态
./result/bin/sb-default down                      # 停止 (磁盘保留)
./result/bin/sb-default rm                        # 销毁 VM
```

启动 agent 交互会话：
```bash
./result/bin/sb-default shell
# 进入 VM 后:
cd /workspace/active/agent-sandbox
omp
```

退出 shell：`exit` 或 `Ctrl+D`。多 agent 并发：多个终端各自 `shell` / `exec`，全部落在同一台 VM 里。

### 外部 SSH 客户端（scp / rsync / VS Code）

`sb ssh` 和 `serve` 走 guest 原生 shell，不带 nix 工具 PATH，仅用于运维。日常 agent 工作用 `exec` / `shell`。

```bash
./result/bin/sb-default serve &          # 暴露 127.0.0.1:2222
ssh -p 2222 root@127.0.0.1               # 直连
```

serve 是前台命令，需要常驻就放后台。`rm` 重建 VM 后 host key 轮换，报 `HOST IDENTIFICATION HAS CHANGED` 时清一下：`ssh-keygen -R "[127.0.0.1]:2222"`。

## 数据在哪

项目代码允许双向修改；配置只读共享；运行状态由 guest 独占：

| 宿主路径 | VM 内路径 | 作用 |
|---|---|---|
| `~/Code` | `/workspace` | 项目代码 |
| `sb-default-omp` 命名磁盘卷 | `/data`，`/root/.omp` 指向这里 | guest 的数据库、session、记忆、凭据、缓存和插件 |
| 宿主 omp 配置文件、agents、extensions | `/root/.omp/agent/` 对应路径 | 只读；模型配置使用派生的 `models.microsandbox.yml` |
| `~/.agents` | `/root/.agents` | 只读 skills |
| `~/nix-config` | `~/nix-config`（同绝对路径） | 配置源（Home Manager 软链的最终落点） |
| `/nix/store` | `/nix/store`（只读） | omp 二进制及全部依赖 |

宿主的 `~/.omp/plugins`、`~/.omp/natives` 不挂载。Linux 插件在 guest 中安装并随状态卷保留。guest 使用自己的凭据库，通过自身登录或显式 `omp auth export/import` 管理；不自动复制 OAuth 登录。

### 宿主存储位置

nix-config 的 `home/base/gui/dev/ai/microsandbox/config.json` 管理全局位置，通过同目录的 `default.nix` 关联到用户配置入口：

- `~/Data/sandboxes/msb/`：VM 根盘、管理数据库、独立卷与快照。
- `~/.cache/microsandbox/`：可重建的镜像和派生缓存。
- `~/.microsandbox/config.json`：配置入口；该目录不存 VM 数据。

`sb-default-omp` 的磁盘文件位于统一根目录的 `volumes/sb-default-omp/disk.raw`。每台机器须独占自己的卷。macOS 的 Unix socket 有路径长度上限，保持 `msb` 这样的短目录名；位置决策见 [ADR 0006](docs/adr/0006-unified-sandbox-storage.md)。

更改全局 `home` 不会自动搬迁数据；已有数据时须先停机迁移，再更新位置。

### Session 迁移

宿主与 guest 不共同写入同一份 JSONL。需要继续一个会话时，用 omp 原生打包和所有权迁移：

```bash
omp session pack <会话文件.jsonl> /tmp/session.tar
msb copy /tmp/session.tar sb-default:/tmp/session.tar
./result/bin/sb-default exec omp session unpack /tmp/session.tar --cwd /workspace/active/项目
omp session moved <会话文件.jsonl> --to sb-default
```

在目标环境确认导入成功后，再标记源会话 moved；源副本之后恢复时会分叉。命名卷同时只能由一台 VM 使用，其他机器须使用不同卷名。

### 访问宿主服务

nix-config 从宿主 `models.yml` 结构化派生 `models.microsandbox.yml`，将各层级 `baseUrl` 中的 `localhost`、`127.0.0.1`、`[::1]` 替换为 `host.microsandbox.internal`，保留端口、路径、远程地址和其他配置。guest 只读挂载派生文件，不修改宿主 hosts，也不运行端口改写脚本。修改模型源后须重新构建并激活 Home Manager，更新派生文件。

已有 VM 绑定的是创建时的 store 产物；更新派生配置后，执行 `rm` 再 `up` 重新挂载。独立状态卷保留 session、数据库和插件。

## 改配置

沙箱配置直接采用原生的 microsandbox YAML 规范（`machines/default.yaml`），人直接编辑、版本控制跟踪：

| 配置文件/位置 | 作用 | 生效方式 |
|---|---|---|
| `machines/<名>.yaml` | 沙箱配置本体（镜像、CPU/内存、挂载列表、网络策略、msb 原生 scripts） | 改动后 `rm` + `up` |
| `machines/default.nix` | 声明沙箱需要的 Linux 工具链 (`tools`) 并将 CLI 包装器与 YAML 接线 | `nix build`，下次 `exec` / `shell` 生效 |

### 加工具

编辑 `machines/default.nix` 中的 `tools` 函数，增加需要的包（omp 已自动包含）：

```nix
tools = linuxPkgs: with linuxPkgs; [
  ripgrep
  fd
  fzf
];
```

加完后 `nix build`，重新 `exec` / `shell` 即使用新的工具 PATH。

### 加网络放行

直接编辑 `machines/default.yaml` 的 `network.allow` 列表：

```yaml
network:
  policy: "public"
  allow:
    - "public"
    - "dns"
    - "host:tcp:3425"
    - "host:tcp:8080"
    - "192.168.69.46"
```

非空 `allow` 会触发默认出站拒绝。`public` 保留公网访问，`dns` 只允许网关 DNS，`host:tcp:<端口>` 按需开放宿主 TCP 服务；不要用整个 `host`。内网端点直接指定 IP。

### 加机器

新增 `machines/<名>.yaml`，并在 `machines/default.nix` 增加属性映射，`nix build .#sb-<名>` 产出管理 CLI。

需要保留的应用目录必须在 YAML 中显式声明命名卷与 guest 挂载点，卷名包含机器名和用途。创建前明确 `disk` 类型与容量，创建后用 `msb volume inspect` 确认路径在统一根目录且文件系统为 ext4。不能依赖 VM 根盘在重建后保留数据。

## 排障

- `exec` 报 `sandbox not found` 或 `sandbox is stopped`：VM 未创建或已停止，先 `up`
- https 报证书错误：entrypoint 导出 `SSL_CERT_FILE` 指向 nix cacert；重新构建后用新的 `exec` / `shell`
- VM 内找不到命令：工具只在 `exec` / `shell` 的 entrypoint PATH 里；`ssh` 和直接 `msb exec` 没有
- 端口或服务无法连通：检查 `machines/default.yaml` 的 `network.allow` 是否包含目标 IP 或对应 `host:tcp:<端口>`
- `nix build` 卡住或报 900+ 派生：忘了 `--accept-flake-config`

## 验证

`.agents/skills/verify-agent-sandbox/` 是验证 skill。`SKILL.md` 给出 launch / doctor / drive / evidence / cleanup 流程，`features/` 是逐功能配方。

```bash
.agents/skills/verify-agent-sandbox/scripts/drive-tui.sh   # PTY 驱动 omp TUI
bun scripts/verify-omp-isolation.ts                       # 数据库、session、配置写权限隔离
```

改 `machines/`、`packages/` 或 flake 后按 skill 走一遍再交付。证据落在 `artifacts/verify/`（已 gitignore）。

## 术语

见 [GLOSSARY.md](GLOSSARY.md)。

## 架构决策

见 [docs/adr/README.md](docs/adr/README.md)。

## 范围外

- secrets 注入（sops + `msb --secret ENV@host`）
- 远程 mac、k8s 宿主形态