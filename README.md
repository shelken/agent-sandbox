# agent-sandbox

microsandbox 微 VM 上的声明式 agent 运行环境。本地 mac 第一期；homelab/k8s 形态后续从同一基底扩展。

设计定稿见 home-ops [issue #1607](https://github.com/shelken/home-ops/issues/1607)。

一台机器一个常驻沙箱 VM。多个 agent 进程（omp / pi / claude-code 会话）各自 `sb exec` / `sb ssh` 接入同一个 VM，同真机多终端模型，资源上限由配置写死。agent 状态与项目目录 bind-mount 宿主（重建基底不丢），mise/nix 缓存留 VM 磁盘。

## 使用

### 前置

- nix（本机已配 `extra-platforms = aarch64-linux`）
- msb ≥ 0.7.7
  ```bash
  mise install microsandbox@0.7.7 && mise use -g microsandbox@0.7.7
  ```

### 启动

```bash
nix build .#sb-default --accept-flake-config   # 构建 wrapper, 机器名 = machines/ 里的 attr
./result/bin/sb-default up                     # 创建并启动 VM, 并执行 provision
```

`--accept-flake-config` 只需一次：本 flake 声明了 `cache.numtide.com`（omp 产物所在的
substituter），不信任它就会把 omp 当成「需从源码构建」（900+ 派生，需要 Linux builder）。

之后每次开机只需 `up`，VM 已存在时幂等（已启动则跳过，已停止则拉起），并总是重跑 provision。

### 日常操作

- 进 VM 干活（交互 shell）
  ```bash
  ./result/bin/sb-default shell
  ```
- 单发命令（走 nix 工具 PATH，rg/git/mise/gh 等直接可用）
  ```bash
  ./result/bin/sb-default exec rg --version
  ./result/bin/sb-default exec git -C /workspace/active/home-ops status
  ```
- 原生 SSH 会话（不占 exec 通道）
  ```bash
  ./result/bin/sb-default ssh
  ```
- 查看状态 / 停止 / 销毁
  ```bash
  ./result/bin/sb-default status   # 运行状态
  ./result/bin/sb-default down      # 停止, VM 磁盘保留
  ./result/bin/sb-default rm       # 停止并销毁 VM
  ```

多 agent 并发：多个终端各自 `shell` / `ssh` / `exec`，全部落在同一台 VM 里，等同真机开多个终端。

### 外部 SSH 客户端接入（scp / rsync / VS Code）

```bash
./result/bin/sb-default serve &      # 前台进程, 暴露 127.0.0.1:2222
./result/bin/sb-default ssh-config   # 幂等写 ~/.ssh/config
ssh sb-default                        # 任意 SSH 客户端即可连
```

serve 是前台命令，需要常驻就放后台或单独终端。`ssh-config` 只写条目，连接前 serve 必须在跑。

### 项目与数据在哪

- 项目：宿主 `~/Code` 全量挂到 VM `/workspace`，VM 内改动直接落宿主磁盘
- agent 状态：宿主 `~/.omp/agent/` 下的数据库/会话/记忆/blobs/auth 逐项挂进 VM，
  `rm` 重建 VM 不丢
- agent 配置：`config.yml` / `models.yml` / `permissions.yaml` / `AGENTS.md` 等是
  nix-config 经 Home Manager 生成的软链，靠挂宿主 `/nix/store`(ro) 与 `~/nix-config`(ro)
  解析 —— 改 nix-config 即时生效
- **不进 VM**：宿主 `~/.omp/plugins`、`~/.omp/natives`（darwin 平台二进制）、
  `cache`/`logs`；插件由 guest 用 bun 自己按 linux 平台装（见 `provision`）

## 改配置

`machines/default.nix` 每台机器一个 attr，差异集中在此：

| 字段 | 默认值 | 作用 |
|---|---|---|
| `image` | `ubuntu` | 基底 OCI 镜像 |
| `cpus` / `memory` | 4 / 8G | VM 资源上限（所有 agent 共享） |
| `mounts` | `~/Code:/workspace`、`~/.omp/agent/*` 逐项、`~/.agents`、`~/nix-config:ro`、`/nix/store:ro` | 宿主 bind 挂载（支持 `${HOME}`） |
| `networkProfiles` | `[ "public" "host" ]` | msb 网络 profile，走 CLI `--net` |
| `netRules` | 内网两个 LLM 地址 | 追加规则，走 CLI `--net-rule`（追加语义） |
| `tools` | bash、coreutils、rg、fd、git、gh、jq、curl、mise、cacert、bun、socat + **omp** | VM 内工具（aarch64-linux 包） |
| `provision` | 装 omp 插件 + magpie 端口转发 | `sb up` 后 VM 内自动执行 |

改完重建 wrapper 后，`down` + `rm` 再 `up` 才生效（msb 配置在 create 时固化，改 YAML 不影响已存在的沙箱）。

### 给 VM 加工具

按三层递退（ADR 0011）：

1. **llm-agents.nix / nixpkgs 有 aarch64-linux 包且有缓存** → `tools` 列表加一行（omp 就是这么进的），零编译
2. **有包但无缓存**（如 pi：version-check 等 drv 必须真编译）→ 需要 ssh builder 在线；等上游补缓存更省事
3. **nix 完全没有**（闭源、binary 分发）→ `provision = ''mise install xxx''`，`sb up` 启动时 VM 内自动执行，无需手动

网络追加放行示例（精确目标，不必开整个网段）：

```nix
# netRules 走 CLI --net-rule, 是追加语义。
# 不要用 YAML network.allow: 非空 allow 会把 egress 切成 deny-by-default, 公网 DNS 会断。
netRules = [ "allow@192.168.69.46" "allow@api.github.com" ];
```

新机器：加一个 attr，`nix build .#sb-<name>`。

## 排障

- `exec` 报 `sandbox not found`：VM 没起来，先 `up`
- https 报证书错误：确认 `cacert` 在 `tools` 里，且 `entrypoint` 设了 `SSL_CERT_FILE`
- VM 内找不到命令：工具只在 `exec`/`shell`/`ssh` 的 entrypoint PATH 里；绕过 wrapper 直接
  `msb exec` 不会有这些工具
- omp 报 `FFF init failed: fff native library not found`：宿主插件目录被挂进 guest 了。
  `~/.omp/plugins` 里是 darwin 二进制，必须让 guest 自己装（`provision` 已处理）
- omp 缺 `mp` provider 的模型：magpie 转发没起来。`exec bash -c 'pgrep -f TCP-LISTEN:3425'`
  查进程，`up` 会重跑 provision

## 验证

`.agents/skills/verify-agent-sandbox/` 是这套环境的验证 skill：`SKILL.md` 给出
launch / doctor / drive / evidence / cleanup 流程，`features/` 是逐功能的操作配方
（VM 生命周期、guest 内 omp、挂载、网络策略、SSH）。

```bash
.agents/skills/verify-agent-sandbox/scripts/drive-tui.sh   # PTY 驱动 omp TUI 并输出原始流
```

改动 `machines/`、`packages/wrapper.nix` 或 flake 后，按 skill 走一遍再交付。
证据落在 `artifacts/verify/`（已 gitignore）。

## 范围外（下一步增量）

- secrets 注入（sops + `msb --secret KEY=val@host`，host 精确匹配需逐 host 展开）
- 远程 mac、k8s 宿主形态

## 实现要点

- 所有本地构建 derivation 用 darwin 平台；aarch64-linux 包只作 store path 输入走缓存替换，
  macOS 无法本地构建 linux 派生（实测 `executing .../bash: Undefined error: 0`）
- 直接挂宿主 `/nix/store`(ro, `stat-virt=relaxed`)：`stat-virt=relaxed` 是 msb 读宿主 store
  的权限探测要求；不再自建 closure 拷贝
- Home Manager 配置是软链，msb 默认拒挂软链，需要 `follow-root-symlinks`
- VM 内 PATH 用 entrypoint 脚本设置，不用 `msb --env`（会干扰 secret 机制）
- msb 的 conf `scripts` 只是装成 `/.msb/scripts` 下的可执行文件，**不会自动执行**；
  provision 由 wrapper 显式调用
- msb host 匹配是精确匹配：`github.com ≠ api.github.com`
