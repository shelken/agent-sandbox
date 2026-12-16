# agent-sandbox

基于 microsandbox 的 Agent 沙箱 CLI（`sb`）与 guest 隔离脚本独立仓库。

## 布局

- `py/sb/`：宿主 Python CLI（仅使用 Python 标准库）
- `py/test_*.py`、`py/testenv.py`：宿主离线单测与集成测试
- `guest/`：guest 内执行的 shell 脚本（`launcher.sh`、`plan.sh`、`netns.sh`、`registry.sh`、`layout.sh`、`guest-status.sh`、`sync-guest.sh`）
- `skills/`：宿主 Agent 使用 `sb` 委派能力的技能定义（`skills/sb-delegate/SKILL.md`）
- `e2e/smoke.sh`：端到端隔离冒烟脚本
- `flake.nix`：对外导出 `lib.mkSb`、`lib.guest`、`packages`、`checks`、`devShells`

## 约束

- 所有代码变更必须遵循[路线图](ROADMAP.md)，先与用户敲定路线再推进；功能完成后及时更新路线图，最迟在启动下一项前补齐记录；所有功能都必须通过 PR 提交，审查通过后才能合并

- `py/sb/` 仅使用 Python 标准库，不引入第三方 Python 依赖
- 变更后运行 `mise run test`（或 `nix flake check`）确认所有宿主测试与契约测试通过
- 公开仓库，不得包含个人敏感信息、私有域名或设备运行环境数据
