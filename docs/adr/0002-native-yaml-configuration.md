---
status: accepted
date: 2026-10-16
---

# 机器规范直接采用原生 msb YAML 文件

为了确保沙箱配置可直接阅读、人工编辑并由版本控制直接跟踪，每台机器的配置必须是直接提交在代码库中的原生 msb YAML 文件。Nix 仅作为构建包装器 CLI 的外层工具，不再通过 `builtins.toJSON` 等逻辑动态生成配置文件。

## Considered Options

- **Nix 属性集生成 JSON/YAML**: 增加了调试成本与语法黑盒，使原本简单的 YAML 属性被 Nix 抽象层严重扭曲。

## Consequences

- 镜像、资源上限（CPU/内存）、目录挂载和网络规则均在 YAML 中一目了然，与 msb 官方配置规范完全兼容。
- 配置变更需要遵循 msb 的生命周期（在需要更新静态配置时销毁并重建 VM）。
