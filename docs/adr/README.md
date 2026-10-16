# ADR 索引

| 编号 | 标题 | 状态 |
|---|---|---|
| [0001](0001-runtime-microsandbox.md) | 选用 microsandbox 作为本地微虚拟化底座 | accepted |
| [0002](0002-native-yaml-configuration.md) | 机器规范直接采用原生 msb YAML 文件 | accepted |
| [0003](0003-host-store-content-layer.md) | 宿主 store 只读挂载作为 guest 内容层 | accepted |
| [0004](0004-no-in-guest-service-specialization.md) | 剔除沙箱基础设施中的特定业务服务与硬编码依赖 | accepted |
| [0005](0005-isolated-omp-state.md) | omp 状态卷独占与只读配置共享 | accepted |
| [0006](0006-unified-sandbox-storage.md) | 统一 sandbox 持久化根目录 | accepted |
| [0007](0007-single-source-config-projection.md) | 采用 Nix 声明式纯配置导出树替代散装挂载 | accepted |
| [0008](0008-xdg-state-isolation.md) | 采用 XDG 规范实现沙箱内部状态与配置物理分流 | accepted |
| [0009](0009-declarative-secrets-and-native-plugin-bootstrap.md) | 声明式接入 msb secrets 代理 | accepted |
