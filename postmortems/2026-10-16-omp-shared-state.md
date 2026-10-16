# 2026-10-16：宿主与 guest 共写 omp 状态导致 SQLite 损坏

## 问题与影响

模型请求报 `disk I/O error`，日志中的本地凭据读取栈给出 `SQLITE_IOERR_VNODE`，扩展码 6922。磁盘尚有可用空间。受影响的 `agent.db` 中，`cache` 与 `usage_history` 无法完整扫描；凭据等其他表仍可读取。

## 根因与复现

旧挂载把宿主整个 `~/.omp/agent` 通过 virtiofs 读写共享到 guest。宿主和 Linux guest 同时使用 SQLite WAL，无法正确协调跨内核的锁和文件生命周期。

用全新临时数据库复现：宿主保持 WAL 连接，宿主第二个连接关闭时原连接仍可写；guest 打开并关闭同一文件后，WAL/SHM 被删除，宿主原连接下一次写入立即报 6922。现场也发现活跃宿主进程持有已经删除的 WAL/SHM。

## 数据保全与恢复

先停止目标 VM，将六个 SQLite 数据库做一致性快照，并保留当前主文件、WAL/SHM、VM 磁盘快照与 Linux 插件归档。备份位于 `~/.omp/backups/disk-io-20261016T031012/`，目录与数据库快照限制访问权限。

在副本上确认单纯 `REINDEX` 不足以恢复后，用 `.recover --ignore-freelist` 抢救数据。验证其余 16 张表逐条一致，再通过事务仅重建两张受损表，并保留原有自增序列。恢复出 889 条缓存、7,369 条用量记录；9 条凭据保留。提交后新连接的完整性检查返回 `ok`，其余五个数据库的完整性检查也通过。

完整性恢复不等于能证明受损表没有历史数据丢失；保留原始快照与抢救副本用于追溯。其他进程已经失效的 SQLite 句柄须通过退出并重开该进程释放，不能靠修复磁盘文件重置。

## 永久处理

遵循 [ADR 0005](../docs/adr/0005-isolated-omp-state.md)：

- 每台 VM 独占一个 ext4 命名磁盘卷，数据库、session、记忆、凭据和 Linux 插件留在该卷。
- 宿主配置与 skills 只读接入；session 通过原生 `pack/unpack/moved` 转移所有权，不共享活跃 JSONL。
- 从宿主模型源结构化派生 guest 配置，只转换 loopback `baseUrl` 的主机名。宿主网络不变，启动器不改写端口。
- 宿主服务仅开放 TCP 3425、8080；网关 DNS 单独授权，其他宿主端口拒绝。

## 验证证据

- `bun scripts/verify-omp-isolation.ts`：实际宿主/guest 双方 SQLite WAL、session 路径、配置与 skills 写权限隔离。
- 删除并重建正式 VM 后，三个迁入 session、状态标记与 Linux 插件保留，guest 数据库完整性为 `ok`。
- 同一真实宿主监听端口，收紧前从 guest 返回 HTTP 200，收紧后被拒绝；3425 与公网 HTTPS 仍返回 HTTP 200。
- guest 使用实际 `mp` 模型完成回复，真实 PTY TUI 启动无 `FFF init failed`。

证据文件生成在 `artifacts/verify/`：`omp-isolation.json`、`state-persistence.json`、`network-policy.json`、`omp-in-guest-tui.txt`。

## 调查中避免再次踩的坑

- 先核对 Home Manager 的实际路径；权限文件是 `permissions.yaml`，不要把源路径不存在误判成嵌套挂载不支持。
- CLI 参数和规则必须按当前版本文档核实。端口规则每条只接受单端口或连续范围，不能写 `3425,8080`。
- 当前 msb 直接把磁盘卷挂到 `/root/.omp` 会触发设备 ID 错误；使用已实测可启动的 `/data`，再建立 guest 软链。
- 完整性检查发现表损坏时，先在副本验证恢复，不对原库反复尝试索引修复。
- 验证脚本须支持首次启动时尚无 `sessions` 父目录，并在失败时清理自己的探针。
