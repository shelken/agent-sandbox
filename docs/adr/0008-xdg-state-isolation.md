---
status: accepted
date: 2026-10-17
---

# 采用 XDG 规范实现沙箱内部状态与配置物理分流

OMP 默认将配置与 agent.db 放在同一 agent 目录，整目录只读挂载会导致数据库初始化失败。使用 OMP 原生支持的 XDG 数据、状态与缓存路径，将可写内容放到独占 ext4 卷，使 OMP 配置目录能够整树只读接入；数据库不与宿主共写的边界由 ADR 0005 确定。

OMP 18.11.0 实机对照：同一份只读配置下，未设置 XDG 时 `omp config path` 因 `SQLITE_CANTOPEN` 退出，设置 XDG 后执行成功，agent.db 位于 ext4 数据卷。探测命令与结果见 `artifacts/verify/xdg-necessity.json`，该结果仅验证 OMP 本体初始化，不代表完整工作环境已通过验收。

逐项只读挂载配置也能保留默认数据路径，但需要维护配置文件与挂载目标的对应关系。采用 OMP 原生 XDG 分流作为正式接入方式，软件配置层声明具体路径，sandbox 提供只读配置挂载、独占可写卷与运行环境。sandbox 不承担插件安装、更新或修复，也不为开发阶段的旧 VM 设计迁移与兼容流程。
