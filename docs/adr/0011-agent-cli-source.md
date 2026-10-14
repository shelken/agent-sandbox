# 0011 agent CLI 与预置配置进 VM 的路径

日期:2026-10-14
状态:提议(待用户拍板)

## 背景

骨架冒烟后发现 VM 内无 omp/pi/codex,skills/AGENTS.md/omp 配置也不在。调研事实:

- agents.nix 的做法:agent 本体(pi)来自 `numtide/llm-agents.nix` 上游 flake(buildNpmPackage 从 npm 打包,日更),取 aarch64-linux 版,与 extensions/skills/themes 一起进 closure;VM 内 PATH 由 entrypoint 设置。
- 用户现状:omp/codex 走 mise(nix-config packages.nix 清单),skills/AGENTS.md 由 nix-config 的 skill.nix/agent.nix 装配分发到宿主家目录,omp 配置(models.yml 等)软链自 nix-config 仓库,~/.omp 已 8.3G 挂进 VM。

## 决策(待选)

方案 A——llm-agents.nix 进 closure(agents.nix 同构):
- flake input `github:numtide/llm-agents.nix`,取 aarch64-linux 的 omp/pi/codex 进 closure。
- 约束(0010):若这些包在 substituter 无缓存需本地编译,路径失效。
- 与用户 mise 管理习惯形成双轨(宿主 mise / VM nix)。

方案 B——宿主 mise 安装目录挂进 VM:
- 挂 ~/.local/share/mise/installs 进 VM,零重装,宿主升级即同步。
- 违背 closure 声明式纯度,VM 内版本不可复现。

方案 C——混合:nix-config 装配的 skills/AGENTS.md/omp 配置走挂载(其本来就是宿主热更新模式),agent CLI 走 llm-agents.nix closure。

## 影响

- 选 A/C 时需验证 llm-agents aarch64-linux 包的缓存可用性(构建可行性前置检查)。
- skills 挂载 vs closure 预置的取舍同时决定配置热更新能力。
