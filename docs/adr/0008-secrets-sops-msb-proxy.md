# 0008 secrets:sops + msb secret proxy(占位符注入)

日期:2026-10-14
状态:方向已接受,sops 对接细节未定,未实施

## 背景

agent 需要 LLM API key 等 secrets。候选:直接环境变量传进 VM;sops + msb secret proxy(agents.nix 模式)。

## 决策

沿用 agents.nix 模式:wrapper 启动时 sops 解密,按 secretHosts 映射展开为 `msb --secret ENV@host`(msb 0.7.7+ 拒绝行内传值,需先 export 再按 host 范围注入)。VM 内只见占位符,真值由 msb 的 secret proxy 只对放行 host 注入,agent 进程读不到明文。

## 替代方案

- 直接环境变量:零胶水,但 agent 能读到明文 token 并用于任意 host。

## 影响

- 实施时需与用户 sops 基础设施对接(nix-config secrets flake),当前骨架未包含。
- 用 entrypoint 而非 `msb --env` 设 PATH,因 --env 干扰 secret 机制(agents.nix 源码注释)。
