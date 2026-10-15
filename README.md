# agent-sandbox

microsandbox 微 VM 上的声明式 agent 运行环境。一台 mac 一个常驻 Linux VM，多个 agent 进程共享接入。omp / pi / claude-code 等会话各自 `sb exec` / `sb shell` 接入，同真机多终端模型。设计定稿见 home-ops [issue #1607](https://github.com/shelken/home-ops/issues/1607)。

## 它解决什么

在 mac 上跑 agent（omp 等）时，agent 依赖 nix-config 管理的配置、skills、Home Manager 软链，以及宿主的 nix store。直接在 mac 上跑没问题，但如果你要隔离执行环境、限制网络、或给 agent 一个干净的 Linux 上下文，就需要一个 VM。这个仓库用 microsandbox 起 Linux 微 VM，把宿主的项目目录、agent 状态、nix store、nix-config 挂进去，agent 在 VM 内看到的环境和宿主一致。

## 前置

- nix（本机已配 `extra-platforms = aarch64-linux`）
- msb ≥ 0.7.7
  ```bash
  mise install microsandbox@0.7.7 && mise use -g microsandbox@0.7.7
  ```

## 快速上手

```bash
nix build .#sb-default --accept-flake-config
./result/bin/sb-default up
```

`--accept-flake-config` 信任 `cache.numtide.com`（omp 产物所在缓存）。不传它会把 omp 当成需源码构建（900+ 派生），卡住或失败。`up` 幂等：VM 已存在则启动，每次重跑 provision。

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

宿主的目录通过 bind-mount 挂进 VM，改了即时双向可见：

| 宿主路径 | VM 内路径 | 作用 |
|---|---|---|
| `~/Code` | `/workspace` | 项目代码 |
| `~/.omp/agent` | `/root/.omp/agent` | agent 状态（数据库、会话、记忆、auth） |
| `~/.agents` | `/root/.agents` | skills |
| `~/nix-config` | `~/nix-config`（同绝对路径） | 配置源（Home Manager 软链的最终落点） |
| `/nix/store` | `/nix/store`（只读） | omp 二进制及全部依赖 |

不进 VM 的：`~/.omp/plugins`、`~/.omp/natives`（darwin 平台二进制）。插件由 guest 用 bun 自己按 linux 平台装（provision 自动处理）。

## 改配置

`machines/default.nix` 每台机器一个 attr：

| 字段 | 默认值 | 作用 |
|---|---|---|
| `image` | `"ubuntu"` | 基底 OCI 镜像 |
| `cpus` / `memory` | `4` / `"8G"` | VM 资源上限（所有 agent 共享） |
| `workdir` | `"/workspace"` | VM 默认工作目录 |
| `mounts` | 见上表 | 宿主 bind 挂载（支持 `${HOME}`；软链项需 `follow-root-symlinks,stat-virt=relaxed`） |
| `networkProfiles` | `[ "public" "host" ]` | msb 网络 profile |
| `netRules` | 内网两个 LLM 地址 | 追加规则 |
| `tools` | bash、coreutils、rg、fd、git、gh、jq、curl、mise、cacert、bun、socat | 接收 `linuxPkgs` 的函数；omp 由 wrapper 自动追加 |
| `provision` | 装 omp 插件 + magpie 端口转发 | `sb up` 后 VM 内自动执行 |

生效规则分两类。conf 项（mounts / 网络 / 资源 / image）在 create 时固化，改完要 `rm` 再 `up`。provision 随 wrapper 重建加每次 `up` 重跑，改完直接生效。

### 加工具

`tools` 接收 `linuxPkgs` 的函数，加一行即可（omp 已自动追加，不用手写）：

```nix
tools = linuxPkgs: with linuxPkgs; [
  ripgrep
  fd
  fzf
];
```

加完后 `nix build` + `rm` + `up`。

### 加网络放行

netRules 是追加语义（public profile 已放行公网）。放行内网 IP：

```nix
netRules = [ "allow@192.168.69.46" "allow@192.168.69.60" ];
```

不要用 YAML `allow`：非空 allow 会切 deny-by-default，公网 DNS 会断。msb 的 DNS rebind 保护拒绝解析到私网的域名，必须放行解析后的真实 IP。

### 加机器

在 `machines/default.nix` 加一个 attr，`nix build .#sb-<name>` 产出 sb CLI。

## 排障

- `exec` 报 `sandbox not found` 或 `sandbox is stopped`：VM 未创建或已停止，先 `up`
- https 报证书错误：entrypoint 导出 `SSL_CERT_FILE` 指向 nix cacert；改 tools 后需 `rm` 重建
- VM 内找不到命令：工具只在 `exec` / `shell` 的 entrypoint PATH 里；`ssh` 和直接 `msb exec` 没有
- omp 报 `FFF init failed`：宿主插件目录被挂进 guest 了。`~/.omp/plugins` 是 darwin 二进制，provision 在 guest 内按 linux 平台装
- omp 缺 `mp` provider 的模型：magpie 转发没起。`exec bash -c 'pgrep -f TCP-LISTEN:3425'` 检查，`up` 重跑 provision
- `nix build` 卡住或报 900+ 派生：忘了 `--accept-flake-config`

## 验证

`.agents/skills/verify-agent-sandbox/` 是验证 skill。`SKILL.md` 给出 launch / doctor / drive / evidence / cleanup 流程，`features/` 是逐功能配方。

```bash
.agents/skills/verify-agent-sandbox/scripts/drive-tui.sh   # PTY 驱动 omp TUI
```

改 `machines/`、`packages/` 或 flake 后按 skill 走一遍再交付。证据落在 `artifacts/verify/`（已 gitignore）。

## 术语

见 [GLOSSARY.md](GLOSSARY.md)。

## 架构决策

见 [docs/adr/README.md](docs/adr/README.md)。

## 范围外

- secrets 注入（sops + `msb --secret ENV@host`）
- 远程 mac、k8s 宿主形态