# 0011 agent CLI 与预置配置进 VM 的路径(混合)

日期:2026-10-14
状态:已接受

## 背景

骨架冒烟后发现 VM 内无 omp/pi/codex,skills/AGENTS.md/omp 配置也不在。调研事实:

- agents.nix 的做法:agent 本体(pi)来自 `numtide/llm-agents.nix` 上游 flake(buildNpmPackage 从 npm 打包,日更),取 aarch64-linux 版进 closure,entrypoint 设 PATH。
- 用户现状:omp/codex 走 mise(nix-config packages.nix 清单),skills/AGENTS.md 由 nix-config 的 skill.nix/agent.nix 装配分发到宿主家目录,omp 配置(models.yml 等)软链自 nix-config 仓库,~/.omp 已 8.3G 挂进 VM。
- 缓存验证:llm-agents omp aarch64-linux 168 路径全部走 cache.numtide.com 替换,零本地编译,0010 约束不构成阻碍。

## 决策

混合(C 方案):

1. **agent CLI 走 closure**:flake input `github:numtide/llm-agents.nix`,取 aarch64-linux 的 omp/pi/codex 进 closure,entrypoint PATH 直达。版本可复现,与 agents.nix 同构。
2. **配置/skills 走宿主挂载(最小集)**:~/.omp(状态+配置,含 agent.db/sessions,宿主 VM 共享,约定同时间只用一边跑同一 agent)与 ~/.agents/skills(AGENTS.md + skills,nix-config 软链热更新)。其他 agent 工具(claude/gemini/workbuddy)家目录按需在 machines/ 加一行 mount,不预置。

## 替代方案

- A 全进 closure:声明式最纯,但 nix-config 热更新模式(改配置即时生效)失效,每次更新重建闭包+重启 VM。
- B 宿主 mise 目录挂载:零构建风险,但 VM 行为依赖宿主机器状态,不可复现。

## 影响

- 宿主与 VM 并发访问同一 agent.db:同机器多会话 omp 官方支持;跨「真机 + virtiofs 挂载 VM」的并发对 sqlite mmap/锁语义是未知数,以使用约定规避(同一边跑)。
- llm-agents 日更版本未锁 pin,闭包重建即取新版;需要稳定时在 flake input 锁 rev。
- VM 内 omp 与宿主 mise 版本可能短暂不一致(两条分发链),以 VM 内为准使用时无实际影响。
