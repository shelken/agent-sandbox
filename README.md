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
nix build .#sb-default        # 构建本机 wrapper, 机器名 = machines/ 里的 attr
./result/bin/sb-default up    # 创建并启动 VM, 首次会拷贝 closure 到 ~/.local/share/agent-sandbox/
```

之后每次开机只需要 `up`，VM 已存在时幂等（已启动则跳过，已停止则拉起）。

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
  ./result/bin/sb-default down      # 停止, 磁盘与 closure 保留
  ./result/bin/sb-default rm       # 彻底销毁 VM 和本地数据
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
- agent 状态：宿主 `~/.omp` 挂到 VM `/root/.omp`，`rm` 重建 VM 也不丢会话与记忆
- 缓存（mise、nix）：VM 磁盘内，`rm` 后需要重新预热

## 改配置

`machines/default.nix` 每台机器一个 attr，差异集中在此：

| 字段 | 默认值 | 作用 |
|---|---|---|
| `image` | `ubuntu` | 基底 OCI 镜像 |
| `cpus` / `memory` | 4 / 8G | VM 资源上限（所有 agent 共享） |
| `mounts` | `~/Code:/workspace`、`~/.omp:/root/.omp`、`~/.agents/skills:/root/.agents/skills` | 宿主 bind 挂载（支持 `${HOME}`） |
| `network` | `public` | `public` / `none` / `open` 或规则 attrset（白名单收紧用） |
| `tools` | bash、coreutils、rg、fd、git、gh、jq、curl、mise、**omp** | closure 工具集（aarch64-linux 包） |
| `provision` | （无） | 可选启动脚本，`sb up` 时 VM 内自动执行（nix 打不了的包走这里） |

改完重建 wrapper 后，`down` + `rm` 再 `up` 才生效（msb 配置在 create 时固化，改 YAML 不影响已存在的沙箱）。

### 给 VM 加工具

按三层递退（ADR 0011）：

1. **llm-agents.nix / nixpkgs 有 aarch64-linux 包且有缓存** → `tools` 列表加一行（omp 就是这么进的），零编译
2. **有包但无缓存**（如 pi：version-check 等 drv 必须真编译）→ 需要 ssh builder 在线；等上游补缓存更省事
3. **nix 完全没有**（闭源、binary 分发）→ `provision = ''mise install xxx''`，`sb up` 启动时 VM 内自动执行，无需手动

收紧网络示例（白名单，精确匹配 host）：

```nix
network = {
  policy = "public";
  allow = [ "api.github.com" "github.com" "*.npmjs.org" ];
};
```

新机器：加一个 attr，`nix build .#sb-<name>`。

## 排障

- `exec` 报 `sandbox not found`：VM 没起来，先 `up`
- https 报证书错误：确认闭包里有 `cacert`，且 `entrypoint` 设了 `SSL_CERT_FILE`
- VM 内找不到命令：nix 工具只在 `sb exec`/`shell`/`ssh` 的 entrypoint PATH 里；`msb exec` 直接调用（绕过 sb）不会有这些工具

## 范围外（下一步增量）

- secrets 注入（sops + `msb --secret KEY=val@host`，host 精确匹配需逐 host 展开）
- 预置 agent CLI（omp / pi / claude-code）与 skills / AGENTS.md 打包进 closure
- 远程 mac、k8s 宿主形态

## 实现要点

- 所有本地构建 derivation 用 darwin 平台；aarch64-linux 工具包只作 store path 输入走缓存替换，macOS 无法本地跑 linux builder
- macOS `/nix/store` root-owned 只读，closure 拷到 `~/.local/share/agent-sandbox/` 再挂（wrapper 已处理）
- VM 内 PATH 用 entrypoint 脚本设置，不用 `msb --env`（会干扰 secret 机制）
- msb host 匹配是精确匹配：`github.com ≠ api.github.com`
