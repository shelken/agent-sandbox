---
status: accepted
date: 2026-10-16
---

# 选用 microsandbox 作为本地微虚拟化底座

为了在 macOS 宿主上实现毫秒级启动、轻量隔离且多 agent 会话共享的 Linux 执行环境，我们选用基于 libkrun 与 Hypervisor.framework 的 microsandbox。它支持声明式 YAML 配置并原生支持目录挂载与网络策略，避免了传统容器的重量与平台侵入。

## Considered Options

- **Docker / sbx**: 依赖守护进程与非开源组件，环境较为繁重。
- **smolvm**: 生态与多终端接入机制尚未成熟，迁移成本高。

## Consequences

- 运行期依赖宿主机通过 mise 管理的 `msb` CLI。
- 仅需宿主 macOS 支持 Hypervisor.framework，无需 root 权限或额外虚拟机管理软件。
