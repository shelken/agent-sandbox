# 路线图

**当前：P0（统一运行时与无 Nix Apple Silicon 闭环）已全部完成，下一步启动 P0.4（将宿主 sb CLI 迁移至 Rust）。** 调查与真机验收记录见 [#1](https://github.com/shelken/agent-sandbox/issues/1)

## 演进原则（P0 至 P2）

`sb` 维护单一统一运行时与单一 `Config` 模型，Nix 是配置与可选 Linux 工具增强提供者之一，不再决定第二套运行方式

- **显式配置优先，默认自动发现**：按「显式配置 > Nix 发布目录 > 宿主 Agent 配置 > 默认值」自动发现，不要求用户手写配置细节，不扩大项目权限，也不自动导入宿主凭证
- **不破坏声明式体验**：用户只维护一份声明配置并激活后，下一次 `sb run` 自动生效；定制脚本留在用户配置侧随快照交付，不另建独立仓库
- **工具管理边界**：`sb` 只管清单、版本声明与安装确认，下载、版本解析、安装与缓存交给 `mise`；同机兼容 VM 默认共享宿主 Linux `mise` 层
- **闭环验证纪律**：未形成完整逻辑闭环前，不做零碎真机验收；关键机制先确认并沉淀 ADR 再落地代码

## P0：统一运行时与无 Nix Apple Silicon 闭环

目标是在保留 Nix 用户全部现有能力的前提下，让没有 Nix 的 Apple Silicon Mac 也能从发布产物跑通一次隔离 Agent 任务。新旧入口行为等价验收通过后，移除旧 Nix 专属拼装路径

| 步骤 | 验收条件 | 状态 |
| --- | --- | --- |
| P0.1 Debian slim Guest 镜像 | Debian slim 搭配官方预编译 `mise`，保留 ARM64 CI、GHCR 摘要锁定与 Renovate；提供标准 `/var/run` 与 glibc 加载器，不预装 Node.js 或 Agent | 已完成（[#14](https://github.com/shelken/agent-sandbox/pull/14)，ARM64 CI 3 层 147.58 MiB，GHCR 摘要 `sha256:72ef5695...`） |
| P0.2 统一 Config、共享 `mise` 与统一运行时 | 合并单一 `Config`（含可选的只读 `/nix/store` 增强、凭证、下载改写、本地快照、委派默认节点、宿主命令提示与环境变量）、同机共享 `mise` 挂载与不可变版本快照（保执行位、原子切换） | 已完成（[#15](https://github.com/shelken/agent-sandbox/pull/15)，71 项宿主测试全通过，配套 nix-config [#529](https://github.com/shelken/nix-config/pull/529)） |
| P0.3 独立 CLI 分发与完整闭环真机验收 | 复用 [#7](https://github.com/shelken/agent-sandbox/pull/7) 打包方案；一次完成两条路径闭环验收：Nix 声明激活热更新 + 定制脚本 + 双 VM 共享 `mise` + 模型任务，以及无 Nix Mac 零配置安装跑通模型任务；等价通过后删除旧 Nix 专属拼装路径 | 已完成（[#16](https://github.com/shelken/agent-sandbox/pull/16) 与旧路径清理；Apple Silicon 独立 CLI 与 Nix/无 Nix 双路径闭环真机验收通过，证据见 [#1](https://github.com/shelken/agent-sandbox/issues/1#issuecomment-7802103493)） |
| P0.4 将宿主 `sb` CLI 从 Python 迁移到 Rust | 在未安装 Python 的 Mac 上，用 Rust 发布产物完成安装、初始化到模型任务，保留统一运行时、项目授权与隔离边界 | 已确认，P0.3 闭环后启动 |

### 历史草稿与实测记录

- **已废弃草稿**：PR #5、#10、#12、#13 因引入平行独立分支、绕过既有共享机制与丢失执行位而关闭，不合入 `main`；PR [#7](https://github.com/shelken/agent-sandbox/pull/7) 保留作 Apple Silicon CLI 打包参考
- **真机实测依据**：[#1 首次运行与连续执行](https://github.com/shelken/agent-sandbox/issues/1#issuecomment-7773464833) 与 [#1 Pi 启动](https://github.com/shelken/agent-sandbox/issues/1#issuecomment-7773506105) 证实原 Nix 精简镜像缺少 `/var/run` 与 `/lib/ld-linux-aarch64.so.1`，成为切换 Debian slim 与不可变配置快照的直接依据
- **镜像发布流程**：`image/` 变更合入 `main` 后由 [Guest OCI](https://github.com/shelken/agent-sandbox/actions/workflows/guest-oci.yml) 自动构建、校验并发布到 GHCR；PR 只做校验不发布，CLI 通过不可变摘要引用

## 后续方向（待讨论）

- **P1 接入另一台机器**：通过 SSH 检查候选节点，区分未部署、运行时异常和可接单，用户明确授权后再启用
- **P2 自动分发**：新任务按能力和容量选机，保留手动指定节点，断线时核实是否已接单避免重复执行

## 如何更新

用户确认范围和验收条件后标记「已确认」，实现时改为「进行中」，在功能 PR 中更新对应行并附验收结果，审查合并后记为「已完成」
