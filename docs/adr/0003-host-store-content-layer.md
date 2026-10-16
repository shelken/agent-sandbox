---
status: accepted
date: 2026-10-16
---

# 宿主 store 只读挂载作为 guest 内容层

为了避免每次创建沙箱都要在本地全量拷贝 GB 级 Nix 闭包，同时绕过 macOS 无法在本地构建 Linux 派生包的硬件限制，我们将宿主已缓存的 `/nix/store` 直接以只读方式（配合 `stat-virt=relaxed`）挂载进虚拟机。沙箱所需的 Linux 二进制由 Flake 声明并在宿主缓存解析，启动时将 PATH 注入给虚拟机使用。

## Considered Options

- **每沙箱全量拷贝闭包到用户目录**: 磁盘冗余大（每个沙箱 1GB 以上）且每次创建沙箱开销显著。
- **纯容器内 apt 动态安装**: 丧失了 Nix 锁定工具版本的确定性，依赖网络与外部源。

## Consequences

- 沙箱直接继承宿主缓存的 aarch64-linux 工具链（omp、git、ripgrep 等），实现零拷贝启动。
- 虚拟机内的工具版本受宿主 Nix store 内已有路径决定。
