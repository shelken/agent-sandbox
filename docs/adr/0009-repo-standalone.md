# 0009 独立仓库,预置配置以 nix-config 为唯一源

日期:2026-10-14
状态:已接受(2026-10-14 二次修订,见 0011)

## 背景

代码放哪:home-ops(用户已否——纯 GitOps)、nix-config(个人 dotfiles,但已管理全部 skills/AGENTS.md/mise 工具清单)、独立新仓库。

## 决策

独立新仓库(~/Code/active/agent-sandbox):flake 定义 closure + conf 生成 + wrapper,机器差异用 machines/ 覆盖层。home-ops 不参与(未来 k8s 部署也走引用而非内嵌)。

预置 skills/AGENTS.md 不在本仓库重新定义——**nix-config 的 `home/base/gui/dev/ai/` 是 agent 环境的唯一源**(skill.nix 装配全部分发、agent.nix 分发 _agents.md 到 11 个目标、omp/default.nix 管 omp 配置、packages.nix 管 mise 工具清单含 microsandbox)。

## 替代方案

- nix-config 新模块:配置源零跨仓,但 VM/沙箱构建职责让 dotfiles 仓库变重。

## 影响

- agent-sandbox 与 nix-config 的接口需要明确(挂载宿主已分发目录,或 flake input 引用),由 0011 细化。
