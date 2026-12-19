---
name: sb-delegate
description: Prepare remote nodes with `sb up --node`, delegate long-running or isolated coding/analysis tasks to a configured sandbox node via `sb delegate`, inspect node/VM/disk status via `sb nodes`, or reclaim delegate caches via `sb gc`. Use when offloading background PR tasks, running isolated report-mode tasks, checking delegated task status/logs, or cleaning expired delegate worktrees and repo caches.
---

# sb-delegate

在宿主机通过 `sb` 把任务派发到已配置节点（默认使用配置中的 `defaultNode`，可用 `sb nodes` 查看节点清单，或传 `--node <host|local>` 覆盖）的 microsandbox 后台执行，或查看节点状态与清理委派缓存。

> 仅在宿主机使用：`sb` 在沙箱内通常被宿主控制命令桩拦截，不可在沙箱内嵌套委派。

## 何时使用

- **`sb delegate run`（默认 `--mode pr`）**：独立、耗时、需要隔离改代码并跑测试、最终交付为 PR，或希望释放本机算力（关终端不中断）。
- **`sb delegate run --mode report`**：独立上下文的调研、代码审查、指标设计或验收。**注意**：沙箱本身仍可写，靠提示词约定不提交并在结束后自动清理 worktree、返回输出正文，不是强制只读隔离。
- **留在当前会话 / 本机 subagent**：依赖当前对话上下文、几步可完成的本地读写或交互式修改。
- **运维查看与清理**：查多机状态用 `sb nodes`；查任务与日志用 `sb delegate ls` / `log`；清理过期任务与缓存用 `sb gc`。

## 派发前检查

远端派发会经 SSH 传递运行时凭据。只向 `delegate.nodes` 已登记的可信节点派发。遇到协议不兼容时，先请用户升级远端 `sb`。不要把 token 写入任务描述、仓库地址或远端配置

远端首次派发可能要求确认安装。先用 `sb nodes` 只读检查节点。非交互环境或下方 `-f -` 示例遇到缺失工具时，停止重试，请用户在终端运行 `sb up --node <host>`。该命令不启动 VM，也不安装 `gh`。PR 任务缺少 `gh` 时，请用户在终端用任务参数或 `-f <文件>` 派发并确认安装，确认任务 ID 后不要重复派发

1. **任务描述必须自包含**：远端 Agent 看不到当前对话。把目标、文件路径、约束和验证命令写全；多行描述直接经 `-f -` 从 stdin 传入，避免写固定路径临时文件互相覆盖。
2. **基准分支必须已推送**：自动推导当前目录仓库时，`sb delegate run` 会检查 `--base` 已有上游且无未推送提交。如有未推送提交，先请用户 `git push` 或显式指定已推送的 `--base`。
3. **确认交付模式**：
   - `--mode pr`（默认）：要求 GitHub 仓库；Agent 只需在当前任务分支 `git commit`（不得切换分支、不得 push），外层 worker 校验通过后自动推送并 `gh pr create`。
   - `--mode report`：支持任意 git 远程，结束后自动清理 worktree 并返回 `.output`。

## 常用工作流

完整选项随时查 `sb delegate --help` 与 `sb nodes --help`。

### 1. 派发代码任务（异步或同步等待）

```bash
# 异步派发：stdout 仅打印一行任务 ID，立即返回
ID=$(sb delegate run -f - <<'EOF'
修复 auth 模块空指针并补齐回归测试

目标文件：...
验证命令：...
EOF
)

# 阻塞等待终态并获取 JSON 结果（退出码 0=成功，1=失败）
sb delegate wait "$ID" --json

# 或派发并直接等待
sb delegate run --wait --json -f - <<'EOF'
...
EOF
```

### 2. 派发报告模式任务

```bash
sb delegate run --mode report --wait --json -f - <<'EOF'
审查 src/ 下的并发锁用法并输出问题清单
EOF
```

解析返回的 JSON：`.meta.status == "completed"` 表示成功，正文在 `.output`；失败时查 `.meta.reason` 与 `sb delegate log <id>`。

### 3. 查询节点、任务与日志

```bash
sb nodes --json
sb delegate ls --json
sb delegate log <id> --json
```

### 4. 清理过期任务与缓存

`sb gc` 默认作用于配置的 `defaultNode`（清理本机需传 `--node local`）。始终先 `--dry-run` 预览，再执行实际清理（不删 `queued`/`running` 任务，也不碰主 VM 和数据卷）：

```bash
sb gc --dry-run
sb gc --days 7
sb gc --days 7 --all-repos
```

## 汇报规范

- 异步派发：汇报任务 ID、目标节点、模式与分支，以及查看命令（`sb delegate log <id>` / `sb delegate wait <id>`）。
- 同步等待：汇报终态（`pr_opened` 附 PR 链接；`completed` 附报告结论；`failed` 附 `reason` 与日志根因）。
