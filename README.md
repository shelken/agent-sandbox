# agent-sandbox

基于 [microsandbox](https://github.com/superradcompany/microsandbox) 的单主 VM Agent 沙箱 CLI（`sb`）、guest 隔离运行时与远端委派执行器。

## 功能

- **单主 VM + 多执行上下文**（`sb up/down/rm/status/sync/plan/trust/run/shell`）：按项目 `.sandbox.yaml` 授予额外路径、临时导入文件与私网白名单，guest 内用 `bubblewrap` + 独立网络/PID 命名空间隔离。
- **远端任务委派**（`sb delegate run/wait/ls/log`）：经 SSH 将任务派发到执行节点后台沙箱运行，支持 `pr`（自动 push + `gh pr create`）与 `report`（只读结构化输出）双模式。
- **节点总览与清理**（`sb nodes`、`sb gc`）：汇总本机与远端节点的 VM、委派任务与磁盘占用，清理过期任务与未引用 bare 仓库缓存。

## 布局

- `flake.nix`：对外导出 `lib.mkSb`、`lib.guest`、`packages.<system>.sb` 与 `checks.<system>.host-tests`
- `py/sb/`：宿主 Python CLI（仅用标准库）
- `py/test_*.py`：离线单元测试与集成测试（基于 fake `msb`/`ssh`/`gh`）
- `guest/`：guest 侧隔离脚本（`launcher.sh`、`plan.sh`、`netns.sh`、`registry.sh`、`layout.sh`、`guest-status.sh`、`sync-guest.sh`）
- `skills/sb-delegate/`：宿主 Agent 使用 `sb delegate` / `sb nodes` / `sb gc` 的触发技能（供 `nix-config` 登记到 `shelken.dev.ai.skills`）
- `e2e/smoke.sh`：一次性 `MSB_HOME` 端到端冒烟测试

## 作为 Flake Input 接入

```nix
{
  inputs.agent-sandbox = {
    url = "github:shelken/agent-sandbox";
    inputs.nixpkgs.follows = "nixpkgs";
  };
}
```

宿主配置通过 `inputs.agent-sandbox.lib.mkSb { inherit pkgs sbConfig; }` 生成带绑定配置的 `sb` 可执行文件，guest 脚本路径通过 `inputs.agent-sandbox.lib.guest.*` 读取。

## 开发与测试

```bash
mise trust && mise run setup   # 安装 prek git hook
mise run test                  # 运行全部宿主单测与集成测试
nix flake check                # Nix 沙箱内运行全量测试
```
