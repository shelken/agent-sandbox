# 路线图

**当前：P0 进入运行时重整，第一步恢复同机 mise 共享。** [内置 mise 的 Guest 镜像 #11](https://github.com/shelken/agent-sandbox/pull/11) 已发布。[独立 CLI 与 Guest](https://github.com/shelken/agent-sandbox/stack/8) 尚未合并。调查和验收清单见 [#1](https://github.com/shelken/agent-sandbox/issues/1)

## 演进原则（P0 至 P2）

`sb` 独立运行，Nix 是配置提供者之一。配置同步、工具安装和沙箱管理等通用能力逐步由 `sb` 接管

- **显式配置优先，默认自动发现**：用户指定 Agent 配置来源时使用该来源。未指定时，依次查找已有的 Nix 沙箱发布配置、宿主 Agent 配置。都没有时使用 Agent 默认值。用户无需手写来源路径
- **渐进适配**：优先沿用现有 Nix 配置映射、插件筛选和授权规则，不要求用户重复维护两套配置。仅在原接口妨碍独立运行或兼容成本过高时调整，并说明迁移方式
- **共用运行逻辑**：不同来源的配置映射到同一套运行逻辑。自动发现配置不扩大项目权限，也不自动导入宿主凭证

### Home Manager 激活后，下一次任务使用新声明

这是独立版替换原 Nix 入口的验收条件。用户只在 `nix-config` 维护一份面向沙箱的声明。提交后执行 `just hm`，激活成功后，下一次 `sb run` 自动使用新版本。无需手动同步、重新发布 `sb` 或为个人配置重建镜像

1. Home Manager 沿用现有发布流程，生成完整版本后原子切换 `~/.config/sandbox/current`。新增、修改、删除和回滚都通过同一个入口生效
2. `sb` 启动任务时读取一次发布版本。版本未变就复用；版本变化时在宿主展开指向 Store 的链接，保留执行权限，按声明只读挂载到 Guest。每个任务固定使用一份完整快照，旧任务退出前保留它引用的版本
3. 工具版本声明立即参与解析，下载仍遵守安装确认。凭证只发布引用和授权规则。变更涉及 VM 挂载、网络或凭证上限时，空闲后按新策略重建并保留数据卷；忙碌时明确提示，禁止新任务沿用过期授权

**以定制 `gh` 为例：** `agent-gh.sh` 留在 `nix-config`，由 Home Manager 连同所需参数生成可在 Linux 执行的 `bin/gh`。脚本使用 Guest 的 Bash 和原版 `gh`，不引用宿主 Store。任务的 PATH 优先找到只读包装脚本，脚本调用原版时跳过自身。身份选择规则归脚本维护，`sb` 只负责交付。无需新仓库或单独发版

**验收：** 保持一个旧任务运行，修改包装脚本和一项 Agent 配置后执行 `just hm`。新任务应同时看到两项更新，旧任务继续使用原版本。再验证删除、回滚、无变化重复激活，以及发布失败时不会读到半份配置

## P0：在没有 Nix 的 Mac 上运行本地 Agent

目标是在一台没有 Nix、Home Manager 和个人配置仓库的 Apple Silicon Mac 上，从发布产物完成一次隔离任务。保留 Nix 用户的声明式使用体验。新旧入口行为对齐并通过验收后，再移除旧运行路径

| 步骤 | 验收条件 | 状态 |
| --- | --- | --- |
| P0.1 独立运行 Guest | 不挂载宿主 `/nix/store`。Guest 自带 mise。`sb up`、`sb status` 和 `sb run git status` 均成功且不安装额外工具。相邻项目不可见，私网默认拒绝，命令退出码正确返回 | 镜像已发布，[独立 Guest #5](https://github.com/shelken/agent-sandbox/pull/5) 已提交草稿，原镜像首次运行失败，待新镜像复验 |
| P0.2 独立安装与初始化 | 空缓存安装后能运行 `sb doctor` 诊断依赖。无配置时默认使用 `~/Code`，可通过 `config.yaml` 覆盖项目根。重复启动保留授权和数据，原有 Nix 入口仍可用 | [独立 CLI #7](https://github.com/shelken/agent-sandbox/pull/7) 已提交草稿，待首次发布和完整验收 |
| P0.3 跑通一个 Agent | 无凭证可检查工具状态，用户授权后完成一次模型任务。安装中断可重试，停止重启和升级后数据仍在 | 临时修正后 Pi 可启动并跨重启复用，待正式修复和模型任务验收 |
| P0.4 将宿主 `sb` CLI 从 Python 迁移到 Rust | 在未安装 Python 的 Mac 上，用 Rust 发布产物从安装、初始化到完成一次 Agent 任务。保留现有 Nix 入口、项目授权和隔离边界 | 目标已确认，P0.3 验收后、P1 前启动 |

### P0 运行时重整顺序（已确认）

1. **恢复同机 mise 共享**。沿用宿主已有的 Linux 专用目录，在同一信任范围、架构和运行环境兼容的 VM 间复用安装产物和下载缓存。macOS 工具单独存放。状态、shims、用户配置和 Agent 会话留在各 VM 数据卷。验收时在同一宿主的第二台 VM 复用已装版本，并验证两边会话互不影响
2. **统一配置模型**。按上面的 Home Manager 验收条件交付声明。逐项对齐工具和脚本、Git 与身份选择、Skills、插件安装、环境变量、下载改写、宿主命令提示、快照、委派默认值和授权规则。宿主负责的操作留在宿主
3. **切换到 Debian slim**。由发行版提供标准 Linux 目录、glibc 和基础工具，保留官方 mise、ARM64 CI、GHCR、摘要锁定和 Renovate。用干净 VM 验证网络命名空间、隔离、Pi 安装和运行，记录体积与冷启动开销
4. **统一运行路径**。配置来源只在入口区分。共用 VM 生命周期、任务挂载和工具执行逻辑，复用运行与状态查询所需的系统目录声明，保留两者的权限差异。完成 P0.1 至 P0.3 和原 Nix 入口的对照验收，再删除重复逻辑
5. **迁移 Rust**。按 P0.4 的验收标准迁移宿主 CLI，不把两套运行路径带入 Rust

### 交付与验收记录

**交付方式：** Linux arm64 基础镜像提供运行工具。`sb` CLI 携带配套的 Guest 脚本，在启动时将脚本目录只读挂载到 VM。验收时确认 Guest 无法改写脚本，且仅更新脚本时无需重建或重新拉取基础镜像

**现有 Nix 镜像发布流程（切换前）：** `image/guest.nix`、`flake.nix` 或 `flake.lock` 的变更合入 `main` 后，由 [Guest OCI](https://github.com/shelken/agent-sandbox/actions/workflows/guest-oci.yml) 自动构建、检查并发布。也可在该工作流选择 `main` 手动运行。PR 只检查，不发布

- 发布到 `ghcr.io/shelken/agent-sandbox/guest:sha-<提交号>`。首次发布后在 GitHub Package settings 将可见性设为 Public
- 检查工作流摘要中的匿名读取结果。确认可公开访问后，另开 PR 将 CLI 的镜像引用固定为 `ghcr.io/shelken/agent-sandbox/guest@sha256:<摘要>`。发布本身不切换用户的镜像

**工具管理：** 基础镜像内置 mise，不预装 Node.js 或 Agent。优先使用 Guest 环境中已有的命令。缺少工具时，`sb` 只负责清单、版本声明和安装确认，复用 mise 原生配置。版本解析、下载、安装、缓存、升级和卸载均交给 mise

**已确认的交互：** 首次执行 `sb run pi` 时，如果沙箱内缺少 Pi，先提示用户确认。一次确认后装齐缺少的依赖并继续本次命令，拒绝则不下载。首次安装和手动更新默认取最新版本，用户指定版本时按指定版本安装。日常运行复用已安装的 Pi

**P0.3 配置适配（审查中）：** [独立入口 #10](https://github.com/shelken/agent-sandbox/pull/10) 接在 [Guest #5](https://github.com/shelken/agent-sandbox/pull/5) 和 [CLI #7](https://github.com/shelken/agent-sandbox/pull/7) 之后。复用发布清单、可写根和已有凭证来源，独立管理 VM 与数据卷。宿主侧已核对配置展开和来源优先级。[按需安装 #12](https://github.com/shelken/agent-sandbox/pull/12) 接在 #10 之后，优先使用 `sb` 配置目录中的 `mise.toml`，其次使用 Nix 发布清单，最后使用内置清单。在移除旧运行路径前，从安装 CLI 到完成模型任务统一验收

**真实 VM 验收（#12 草稿）：** [首次运行和连续执行](https://github.com/shelken/agent-sandbox/issues/1#issuecomment-7773464833) 分别遇到 `/var/run` 缺失和配置短暂不可见。[Pi 安装后启动](https://github.com/shelken/agent-sandbox/issues/1#issuecomment-7773506105) 缺少标准 ELF 加载器入口。临时调整后隔离、Git 写回和 Pi 重启复用通过。原版仍未通过，未验收分发和模型任务

**P0.1 实验记录（内置 mise 前）：** [ARM64 CI](https://github.com/shelken/agent-sandbox/actions/runs/49623596868/job/152825248780) 用 Nix 构建基础镜像，转成 OCI 后 72 层合计 80.17 MiB。在解包后的文件系统中执行 `git status` 成功。此次实验仅验证解包后的文件系统

**P0.2 安装与初始化：** 通过 mise 安装 GitHub Release 中的 Apple Silicon CLI。发布包内含 Python、yq 和 Guest 脚本。缺少 microsandbox 时，交互模式先询问是否安装，非交互模式给出安装提示。个人配置、凭证和私网授权留在用户侧

## 后续方向（待讨论）

- **P1 接入另一台机器**：通过 SSH 检查候选节点，区分未部署、运行时异常和可接单。用户明确授权后再启用节点
- **P2 自动分发**：新任务按能力和容量选机，保留手动指定节点。后续查询按任务 ID 找回原节点，断线时先核实是否已接单，避免重复执行

## 如何更新

用户确认范围和验收条件后，标记对应步骤为「已确认」。实现时改为「进行中」。在功能 PR 中更新对应行，附上 PR 链接和验收结果，随审查通过的 PR 合并记为「已完成」。未通过的验收项保留在当前步骤
