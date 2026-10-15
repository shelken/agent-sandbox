# 0011 agent CLI 与预置配置进 VM 的路径(混合)

日期:2026-10-14
状态:已被 0012 取代(CLI 改走宿主 /nix/store 直挂;三层递退逻辑仍有效)

## 背景

骨架冒烟后发现 VM 内无 omp/pi/codex,skills/AGENTS.md/omp 配置也不在。调研事实:

- agents.nix 的做法:agent 本体(pi)来自 `numtide/llm-agents.nix` 上游 flake(buildNpmPackage 从 npm 打包,日更),取 aarch64-linux 版进 closure,entrypoint 设 PATH。
- 用户现状:omp/codex 走 mise(nix-config packages.nix 清单),skills/AGENTS.md 由 nix-config 的 skill.nix/agent.nix 装配分发到宿主家目录,omp 配置(models.yml 等)软链自 nix-config 仓库,~/.omp 已 8.3G 挂进 VM。
- pi 缓存验证:aarch64-linux 无预编译(version-check-home-hook 等 drv 必须在 linux 环境 build),只能靠用户 ssh builder (10.211.55.6) 编译。本次决策:closure 只留 omp;pi/codex 以后需要时按引入逻辑走。

## 决策

混合(C 方案):

1. **agent CLI 走 closure**:flake input `github:numtide/llm-agents.nix`,取 aarch64-linux 的 omp 进 closure,entrypoint PATH 直达。版本可复现,与 agents.nix 同构。
2. **工具引入逻辑(三层递退)**:① llm-agents/nixpkgs 有 aarch64-linux 包且有缓存 → tools 列表一行(omp 路径);② 有包无缓存(pi 现状)→ 依赖 ssh builder 编译,机器在线才可行,或等上游补缓存;③ nix 完全没有 → machines/ 的 `provision` 字段(注:msb conf 的 scripts 只安装不执行,provision 由 wrapper 在 `sb up` 后显式执行),不需要用户手动。

## 替代方案

- A 全进 closure:声明式最纯,但 nix-config 热更新模式(改配置即时生效)失效,每次更新重建闭包+重启 VM。
- B 宿主 mise 目录挂载:零构建风险,但 VM 行为依赖宿主机器状态,不可复现。

## 影响

- 宿主与 VM 并发访问同一 agent.db:同机器多会话 omp 官方支持;跨「真机 + virtiofs 挂载 VM」的并发对 sqlite mmap/锁语义是未知数,以使用约定规避(同一边跑)。
- llm-agents 日更版本未锁 pin,闭包重建即取新版;需要稳定时在 flake input 锁 rev。
- VM 内 omp 与宿主 mise 版本可能短暂不一致(两条分发链),以 VM 内为准使用时无实际影响。
