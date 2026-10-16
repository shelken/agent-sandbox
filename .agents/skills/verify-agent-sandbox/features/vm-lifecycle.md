# VM lifecycle

`sb-default` 管理一台常驻 VM。运行状态存于该机器独占的命名卷，删除 VM 不删除此卷。

## Sub-features

- `vm-build` 构建启动器及工具 PATH。
- `vm-up` 在不存在时创建 VM，已停止时启动。
- `vm-down` 停止 VM，保留根盘与状态卷。
- `vm-rm` 停止并删除 VM，保留独立状态卷。
- `vm-persistence` 验证重建后的数据库、session 和 Linux 插件仍可读取。

## How to get to it (user POV)

按 README 首次创建 `sb-default-omp` disk 卷，构建后执行 `up`。日常使用 `exec` / `shell`；检查用 `status`；停止用 `down`；重建用 `rm` 后 `up`。

## Driving it with the sb-default CLI

前提：没有其他工作正在使用此 VM，相关数据已有备份。

```bash
nix build .#sb-default --accept-flake-config
./result/bin/sb-default up
./result/bin/sb-default status
./result/bin/sb-default exec findmnt -T /root/.omp/agent
```

创建临时状态标记，然后依次 `down`、`up`、`rm`、`up`。每次启动后确认标记仍在，插件依赖仍为 Linux 版本，最后删除标记。`up` 不重新读取已存在 VM 的挂载配置；更改 YAML 后须重建 VM。

运行 `bun scripts/verify-omp-isolation.ts` 验证重建后仍与宿主隔离。生命周期操作的命令、退出码及标记检查结果保存在 `artifacts/verify/`。

## Gotchas

- 修改 `machines/default.nix` 中的工具后，重新构建并再次 `exec` / `shell` 即使用新的入口 PATH。
- `up` 不运行 provision、不安装插件，也不启动端口转发服务。
- 新机器必须使用自己的卷名，不能同时挂载另一台 VM 的可写 disk 卷。
- `msb volume rm` 是独立的数据销毁操作，验证和普通清理不得执行。
- wrapper 的 `rm` 会先停止 VM；直接 `msb rm` 不接受仍在运行的 VM。
