# 路线图

**当前：P0.1 的 ARM64 镜像实验通过 CI，尚待 VM 验收。** [实验 PR #3](https://github.com/shelken/agent-sandbox/pull/3) 已合并。调查和验收清单见 [#1](https://github.com/shelken/agent-sandbox/issues/1)

## P0：在没有 Nix 的 Mac 上运行本地 Agent

目标是在一台没有 Nix、Home Manager 和个人配置仓库的 Apple Silicon Mac 上，从发布产物完成一次隔离任务。保留现有 Nix 入口。发布者可继续用 Nix 构建

| 步骤 | 验收条件 | 状态 |
| --- | --- | --- |
| P0.1 独立运行 Guest | 不挂载宿主 `/nix/store`。Guest 未安装 mise 时，`sb up`、`sb status` 和 `sb run git status` 均成功且不下载 mise。相邻项目不可见，私网默认拒绝，命令退出码正确返回 | 进行中，待验证 VM 与脚本挂载 |
| P0.2 独立安装与初始化 | 空缓存安装后能诊断缺失依赖、选择项目根并生成配置。重复初始化保留授权和数据，原有 Nix 入口仍可用 | 待确认 |
| P0.3 跑通一个 Agent | 无凭证可检查工具状态，用户授权后完成一次模型任务。安装中断可重试，停止重启和升级后数据仍在 | 首次运行已确认，实施方案待确认 |
| P0.4 将宿主 `sb` CLI 从 Python 迁移到 Rust | 在未安装 Python 的 Mac 上，用 Rust 发布产物从安装、初始化到完成一次 Agent 任务。保留现有 Nix 入口、项目授权和隔离边界 | 目标已确认，P0.3 验收后、P1 前启动 |

**已确认的交付方式：** Nix 构建的 Linux arm64 基础镜像提供运行工具。`sb` CLI 携带配套的 Guest 脚本，在启动时将脚本目录只读挂载到 VM。验收时确认 Guest 无法改写脚本，且仅更新脚本时无需重建或重新拉取基础镜像

**镜像发布：** `image/guest.nix`、`flake.nix` 或 `flake.lock` 的变更合入 `main` 后，由 [Guest OCI](https://github.com/shelken/agent-sandbox/actions/workflows/guest-oci.yml) 自动构建、检查并发布。也可在该工作流选择 `main` 手动运行。PR 只检查，不发布

- 发布到 `ghcr.io/shelken/agent-sandbox/guest:sha-<提交号>`。首次发布后在 GitHub Package settings 将可见性设为 Public
- 检查工作流摘要中的匿名读取结果。确认可公开访问后，另开 PR 将 CLI 的镜像引用固定为 `ghcr.io/shelken/agent-sandbox/guest@sha256:<摘要>`。发布本身不切换用户的镜像

**已确认的交互：** 基础镜像不预装 mise 或 Agent。只有请求的工具需要 mise 时才安装它，后续复用。首次执行 `sb run pi` 时，如果沙箱内缺少 Pi，先提示用户确认。确认后安装并继续本次命令；拒绝则不下载。后续运行复用已安装的 Pi

**P0.1 实验记录：** [ARM64 CI](https://github.com/shelken/agent-sandbox/actions/runs/49623596868/job/152825248780) 用 Nix 构建基础镜像，转成 OCI 后 72 层合计 80.17 MiB。在解包后的文件系统中执行 `git status` 成功。仍需验证真实 VM 中的启动、脚本挂载、项目和网络隔离，以及冷启动耗时与缓存复用

个人配置、凭证和私网授权留在用户侧。CLI 安装渠道、Agent 安装工具和升级策略待确认

## 后续方向（待讨论）

- **P1 接入另一台机器**：通过 SSH 检查候选节点，区分未部署、运行时异常和可接单。用户明确授权后再启用节点
- **P2 自动分发**：新任务按能力和容量选机，保留手动指定节点。后续查询按任务 ID 找回原节点，断线时先核实是否已接单，避免重复执行

## 如何更新

用户确认范围和验收条件后，标记对应步骤为「已确认」。实现时改为「进行中」。在功能 PR 中更新对应行，附上 PR 链接和验收结果，随审查通过的 PR 合并记为「已完成」。未通过的验收项保留在当前步骤
