# agent-sandbox

基于 microsandbox 的单文件 Rust 宿主沙箱 CLI（`sb`）与 guest 隔离脚本独立仓库

## 布局

- `src/`：单文件 Rust 宿主 CLI，编译期嵌入全部 `guest/*.sh` 脚本
- `tests/contracts.rs`：宿主契约测试与隔离边界集成测试
- `guest/`：guest 内执行的 shell 脚本（`launcher.sh`、`plan.sh`、`netns.sh`、`registry.sh`、`layout.sh`、`guest-status.sh`、`sync-guest.sh`）
- `image/`：Debian slim 基础镜像构建文件
- `lint/`：`ast-grep` 工作流规则与测试
- `skills/`：宿主 Agent 使用 `sb` 委派能力的技能定义（`skills/sb-delegate/SKILL.md`）
- `e2e/smoke.sh`：一次性 `MSB_HOME` 端到端隔离冒烟脚本
- `docs/adr/`：架构决策记录，调整运行时或快照边界前先查阅

## 约束

- 所有代码变更必须遵循[路线图](ROADMAP.md)，先与用户敲定路线再推进；功能完成后及时更新路线图，最迟在启动下一项前补齐记录；所有功能都必须通过 PR 提交，审查通过后才能合并
- 变更后运行 `mise run test` 与 `mise run lint` 确认契约测试、格式化、Clippy 与 `ast-grep` 规则全部通过
- 公开仓库，不得包含个人敏感信息、私有域名或设备运行环境数据
