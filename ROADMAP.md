# 路线图

**当前：P0.3 接入 Agent 配置和按需安装。P0.1 至 P0.3 在跑通 Agent 后统一做真机验收。** [实验 PR #3](https://github.com/shelken/agent-sandbox/pull/3) 已合并。调查和验收清单见 [#1](https://github.com/shelken/agent-sandbox/issues/1)

## 演进原则（P0 至 P2）

`sb` 独立运行，Nix 是配置提供者之一。配置同步、工具安装和沙箱管理等通用能力逐步由 `sb` 接管

- **显式配置优先，默认自动发现**：用户指定 Agent 配置来源时使用该来源。未指定时，依次查找已有的 Nix 沙箱发布配置、宿主 Agent 配置。都没有时使用 Agent 默认值。用户无需手写来源路径
- **渐进适配**：优先沿用现有 Nix 配置映射、插件筛选和授权规则，不要求用户重复维护两套配置。仅在原接口妨碍独立运行或兼容成本过高时调整，并说明迁移方式
- **共用运行逻辑**：不同来源的配置映射到同一套运行逻辑。自动发现配置不扩大项目权限，也不自动导入宿主凭证

## P0：在没有 Nix 的 Mac 上运行本地 Agent

目标是在一台没有 Nix、Home Manager 和个人配置仓库的 Apple Silicon Mac 上，从发布产物完成一次隔离任务。保留现有 Nix 入口。发布者可继续用 Nix 构建

| 步骤 | 验收条件 | 状态 |
| --- | --- | --- |
| P0.1 独立运行 Guest | 不挂载宿主 `/nix/store`。Guest 自带 mise。`sb up`、`sb status` 和 `sb run git status` 均成功且不安装额外工具。相邻项目不可见，私网默认拒绝，命令退出码正确返回 | 待 Apple Silicon VM 验收 |
| P0.2 独立安装与初始化 | 通过 mise 安装，直接在 `~/Code` 下运行。支持按字段覆盖默认配置，保留项目授权、数据和原有 Nix 入口 | 进行中，待首次发布与完整验收 |
| P0.3 跑通一个 Agent | 无凭证可检查工具状态，用户授权后完成一次模型任务。安装中断可重试，停止重启和升级后数据仍在 | 进行中，配置适配已提审，待按需安装与完整验收 |
| P0.4 将宿主 `sb` CLI 从 Python 迁移到 Rust | 在未安装 Python 的 Mac 上，用 Rust 发布产物从安装、初始化到完成一次 Agent 任务。保留现有 Nix 入口、项目授权和隔离边界 | 目标已确认，P0.3 验收后、P1 前启动 |

**已确认的交付方式：** Nix 构建的 Linux arm64 基础镜像提供运行工具。`sb` CLI 携带配套的 Guest 脚本，在启动时将脚本目录只读挂载到 VM。验收时确认 Guest 无法改写脚本，且仅更新脚本时无需重建或重新拉取基础镜像

**P0.1 验收入口：** 在 Apple Silicon Mac 上准备 Bash、Python 3.11+、Git、jq、yq-go 和 msb，执行 `bash e2e/smoke.sh --standalone`。首次运行需拉取 GHCR 镜像。脚本使用临时配置和独立的 MSB_HOME，结束后清理 VM 和卷，保留镜像缓存。无参数执行仍走原有 Nix 入口

**镜像发布：** `image/guest.nix`、`flake.nix` 或 `flake.lock` 的变更合入 `main` 后，由 [Guest OCI](https://github.com/shelken/agent-sandbox/actions/workflows/guest-oci.yml) 自动构建、检查并发布。也可在该工作流选择 `main` 手动运行。PR 只检查，不发布

- 发布到 `ghcr.io/shelken/agent-sandbox/guest:sha-<提交号>`。首次发布后在 GitHub Package settings 将可见性设为 Public
- 检查工作流摘要中的匿名读取结果。确认可公开访问后，另开 PR 将 CLI 的镜像引用固定为 `ghcr.io/shelken/agent-sandbox/guest@sha256:<摘要>`。发布本身不切换用户的镜像

**工具管理：** 基础镜像内置 mise，不预装 Node.js 或 Agent。优先使用 Guest 环境中已有的命令。缺少工具时，`sb` 只负责清单、版本声明和安装确认，复用 mise 原生配置。版本解析、下载、安装、缓存、升级和卸载均交给 mise

**已确认的交互：** 首次执行 `sb run pi` 时，如果沙箱内缺少 Pi，先提示用户确认。一次确认后装齐缺少的依赖并继续本次命令，拒绝则不下载。首次安装和手动更新默认取最新版本，用户指定版本时按指定版本安装。日常运行复用已安装的 Pi

**P0.3 配置适配（审查中）：** [独立入口 #10](https://github.com/shelken/agent-sandbox/pull/10) 接在 [Guest #5](https://github.com/shelken/agent-sandbox/pull/5) 和 [CLI #7](https://github.com/shelken/agent-sandbox/pull/7) 之后。复用发布清单、可写根和已有凭证来源，独立管理 VM 与数据卷。宿主侧已核对配置展开和来源优先级。待 Pi 安装就绪后，从安装 CLI 到完成模型任务统一验收

**P0.1 实验记录（内置 mise 前）：** [ARM64 CI](https://github.com/shelken/agent-sandbox/actions/runs/49623596868/job/152825248780) 用 Nix 构建基础镜像，转成 OCI 后 72 层合计 80.17 MiB。在解包后的文件系统中执行 `git status` 成功。仍需验证真实 VM 中的启动、脚本挂载、项目和网络隔离，以及冷启动耗时与缓存复用

**P0.2 分发与默认配置：** 推送正式版本标签（如 `v1.0.0`）时由 Darwin CLI 工作流创建 GitHub Release。首次发布后通过 `mise use -g github:shelken/agent-sandbox` 安装。包内提供 Python 和 yq，复用宿主 Git。运行 `sb doctor` 检查环境。交互执行 `sb up` 或 `sb run` 时若缺少 msb，确认后通过 mise 安装

无需初始化向导。默认数据目录为 `~/.local/share/sb`。可选的 `~/.config/sb/config.yaml` 只需填写要覆盖的字段，支持 XDG 目录。映射按字段合并，列表整体替换。项目额外授权沿用 `.sandbox.yaml` 和 `sb trust`

```yaml
memory: 8G
mount_roots:
  - ~/Code
  - ~/Projects
```

个人配置、凭证和私网授权留在用户侧。Agent 安装工具和升级策略待确认

## 后续方向（待讨论）

- **P1 接入另一台机器**：通过 SSH 检查候选节点，区分未部署、运行时异常和可接单。用户明确授权后再启用节点
- **P2 自动分发**：新任务按能力和容量选机，保留手动指定节点。后续查询按任务 ID 找回原节点，断线时先核实是否已接单，避免重复执行

## 如何更新

用户确认范围和验收条件后，标记对应步骤为「已确认」。实现时改为「进行中」。在功能 PR 中更新对应行，附上 PR 链接和验收结果，随审查通过的 PR 合并记为「已完成」。未通过的验收项保留在当前步骤
