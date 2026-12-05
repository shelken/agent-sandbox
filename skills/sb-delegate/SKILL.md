---
name: sb-delegate
description: Delegate long-running or isolated coding/review tasks to a remote sandbox node via `sb delegate`, inspect node/VM/disk status via `sb nodes`, or reclaim delegate caches via `sb gc`. Use when offloading work to yuuko or another remote node, running background PR tasks, executing isolated read-only reports/audits, checking delegated task status/logs, or cleaning delegate worktrees and repo caches.
---

# sb-delegate

在宿主机通过 `sb` 把任务派发到远端节点（默认 `yuuko`）的 microsandbox 里后台执行，或查看节点资源与清理委派缓存。

> 仅在宿主机使用：`sb` 在沙箱内为宿主控制命令桩，不可在沙箱内嵌套委派。

## 分流决策：何时用 `sb delegate`

- **派给 `sb delegate run`（默认 `pr` 模式）**：独立、耗时、需要隔离改代码并跑测试、最终交付为 PR，或希望释放本机算力（关终端不中断）。
- **派给 `sb delegate run --mode report`**：独立上下文的只读调研、代码审查、黑盒指标设计或验收（不改代码、不开 PR，输出作为结构化报告返回）。
- **留在当前会话 / 本机 subagent**：依赖当前对话上下文、几步可完成的本地读写或交互式修改。
- **运维查看与清理**：查多机 VM / 任务 / 磁盘用 `sb nodes`；查单节点任务与日志用 `sb delegate ls` / `log`；清理过期任务与缓存用 `sb gc`。

## 派发前准备

1. **确保任务自包含**：远端 Agent 看不到当前对话。把目标、文件路径、约束和验证命令写全；超过一行的描述写入临时文件经 `-f <file>` 传入（派发后可删临时文件）。
2. **确认基准分支已推送**：自动推导当前目录仓库时，`sb delegate run` 会检查 `--base` 分支已有上游且无未推送提交。如有未推送提交，先请用户 `git push` 或显式指定已推送的 `--base`。
3. **选对交付模式**：
   - 需要产出代码变更并自动开 PR → `--mode pr`（默认；要求 GitHub 仓库，worker 在 Agent 退出后代为 `git push` 与 `gh pr create`，Agent 本身只需 commit）。
   - 只需要文字/JSON 报告、不产 PR → `--mode report`（支持任意 git 远程，无论有无提交均自动清理 worktree）。

## 常用工作流

完整选项随时查 `sb delegate --help`、`sb nodes --help`、`sb gc --help`。

### 1. 派发代码任务（异步或同步等待）

```bash
# 异步派发：stdout 仅打印一行任务 ID，立即返回
ID=$(sb delegate run -f /tmp/task.md)

# 阻塞等待到终态并拿 JSON 结果（退出码 0=成功，1=失败）
sb delegate wait "$ID" --json

# 或派发并直接等待
sb delegate run --wait --json -f /tmp/task.md
```

参数均可显式覆盖：`--node <host|local>`、`--repo <url>`、`--base <branch>`、`--branch <name>`、`--agent pi|omp`。

### 2. 派发只读报告任务（给上层编排或黑盒评审用）

```bash
sb delegate run --mode report --wait --json -f /tmp/audit-task.md
```

解析返回的 JSON：`.meta.status == "completed"` 表示成功，报告正文在 `.output`；非 0 退出码或 `.meta.status == "failed"` 时查 `.meta.reason` 与 `sb delegate log <id>`。

### 3. 查询任务、日志与节点状态

```bash
sb delegate ls --json                # 默认节点（yuuko）任务列表，按创建时间倒序
sb delegate log <id> --json          # 含 meta、output、worker log
sb nodes --json                      # 汇总本机与远端节点的 VM 状态、活跃任务与磁盘占用
```

### 4. 清理过期任务与缓存

始终先 `--dry-run` 预览待删项和释放空间，再执行实际清理（`sb gc` 不会删除 `queued`/`running` 任务，也不碰主 VM 和数据卷）：

```bash
sb gc --node yuuko --dry-run
sb gc --node yuuko --days 7                 # 清理 7 天前的终态任务及残留 worktree
sb gc --node yuuko --days 7 --all-repos     # 额外清理无任务引用的 bare 仓库缓存
```

## 完成标准

- 异步派发：向用户汇报任务 ID、目标节点、模式与分支，以及后续查看命令（`sb delegate log <id>` / `sb delegate wait <id>`）。
- 同步等待（`--wait`）：汇报终态（`pr_opened` 附 PR 链接；`completed` 附报告结论；`failed` 附 `reason` 与 `log` 里的失败根因）。
