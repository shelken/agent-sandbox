# agent-sandbox

基于 [microsandbox](https://github.com/superradcompany/microsandbox) 的单主 VM Agent 沙箱 CLI（`sb`）、guest 隔离运行时与远端委派执行器

## 功能

- **单主 VM + 多执行上下文**（`sb up/down/rm/status/sync/plan/trust/run/shell`）：按项目 `.sandbox.yaml` 授予额外路径、临时导入文件与私网白名单，guest 内用 `bubblewrap` 与独立网络/PID 命名空间隔离
- **准备远端节点**（`sb up --node <host>`）：通过 SSH 检查环境，确认后补齐缺失工具并运行远端 `sb doctor`，不启动 VM
- **远端任务委派**（`sb delegate run/wait/ls/log`）：经 SSH 将任务派发到执行节点后台沙箱运行，支持 `pr`（自动 push + `gh pr create`）与 `report`（只读结构化输出）双模式
- **节点总览与清理**（`sb nodes`、`sb gc`）：汇总本机与远端节点的 VM、委派任务与磁盘占用，清理过期任务与未引用 bare 仓库缓存

## 布局

- `src/`：Rust 宿主 CLI，负责探活、安装与任务执行。编译时嵌入引导和 guest 脚本，发布单个 `sb` 二进制文件
- `bootstrap/entry.sh`：SSH 入口，查找远端 `sb`。未部署时回报宿主环境，安装时校验、解包并启动首个 `sb`
- `tests/contracts.rs`：宿主契约测试与隔离边界集成测试
- `guest/`：guest 侧隔离脚本（`launcher.sh`、`plan.sh`、`netns.sh`、`registry.sh`、`layout.sh`、`guest-status.sh`、`sync-guest.sh`）
- `image/`：Debian slim 基础镜像构建文件
- `lint/`：`ast-grep` 工作流规则与测试
- `skills/sb-delegate/`：宿主 Agent 调用 `sb delegate`、`sb nodes`、`sb gc` 的技能定义
- `e2e/smoke.sh`：一次性 `MSB_HOME` 端到端隔离冒烟脚本

## 快速上手

1. 安装 `sb` 与 `microsandbox` 并确认环境就绪

   ```bash
   mise use -g github:shelken/agent-sandbox
   mise use -g microsandbox
   sb --version
   sb doctor
   ```

2. 按需在 `$XDG_CONFIG_HOME/sb/config.yaml`（默认 `~/.config/sb/config.yaml`，可用 `SB_CONFIG` 覆盖）配置能力上限

   ```yaml
   cpus: 4
   memory: "8G"
   mount_roots:
     - ~/workspace
   network:
     policy: public
     allow:
       - public
       - dns
       - private
   ```

   | 配置项 | 默认值 | 说明 |
   | --- | --- | --- |
   | `cpus` / `memory` | `4` / `"8G"` | 主 VM 规格上限 |
   | `mount_roots` | `["~/workspace"]` | 允许挂载进沙箱的项目根目录列表 |
   | `shared_paths` | `[]` | 所有执行上下文都能访问的宿主路径，默认读写 |
   | `worktree_root` | 未设置 | 为 Git 项目创建并挂载 `<worktree_root>/<主仓库名>` |
   | `msb_home` | `~/Data/sandboxes/msb` | `msb` 状态、审批与运行时目录 |
   | `mise.host_dir` | `~/Data/sandboxes/mise/<arch>-linux` | 宿主机共享 Linux `mise` 工具缓存层 |
   | `delegate.default_node` | `"local"` | `sb delegate` 默认执行节点 |

3. 启动主 VM 并在项目目录内运行命令

   ```bash
   sb up
   sb run git status
   ```

## 共享路径与 Git worktree

在宿主配置中加入以下字段。示例假设 `~/workspace/data` 和 `~/workspace/docs` 已存在

```yaml
shared_paths:
  - ~/workspace/data
  - ${HOME}/workspace/docs:ro
worktree_root: ~/workspace/trees
```

`shared_paths` 由宿主授权。即使项目没有 `.sandbox.yaml`，也能直接使用这些路径，无需 `sb trust`。项目配置仍需单独批准。`:ro` 表示只读，也可以写成 `{ path: ~/workspace/docs, readonly: true }`。同一真实路径只挂载一次，任一声明只读就按只读挂载

当前项目根目录和 Git 公共目录必须可写。把这些目录或其父目录设为只读时，`sb plan` 会指出冲突并停止。项目内的普通子目录仍可设为只读

`sb plan` 只列出实际需要挂载的路径。子目录与最近的已挂载父目录权限相同时，清单省略该子目录。权限不同的子目录会单独列出

进入 Git 项目时，`sb` 自动以读写方式挂载主工作区和所有现存的关联工作区。即使未设置 `worktree_root`，这些工作区也会互相可见。设置后，`sb plan` 和启动上下文都会在宿主上创建对应的仓库目录。同名仓库共用该目录

以主仓库 `example` 为例，把 `sb plan` 列出的 `trees/example` 绝对路径填入 `<目录>`。在沙箱中运行 `git worktree add -b topic <目录>/topic`，宿主和当前上下文可立即访问新工作区，后续上下文会自动发现它

两个配置项都支持 `~`、`~/` 和 `${HOME}`，展开后须为绝对路径。工作区和共享路径的真实位置必须在 `mount_roots` 内，越界时 `sb` 会报错。用 `sb plan` 或 `sb plan --json` 查看挂载清单。保持 `mount_roots` 不变时，调整这两项无需重建主 VM，改动只对新上下文生效

## 接入远端节点

以 SSH 别名 `worker` 为例。远端需有 Git 和虚拟化权限，Linux 用户需能读写 `/dev/kvm`。远端首次接收 `sb` 需要 `tar` 和 SHA-256 工具（`sha256sum` 或 `shasum`）。下载发布包的一端需要 `curl`

```bash
sb up --node worker
sb delegate run --node worker --mode report '审查当前分支的改动'
```

也可以直接派发。首次派发缺少工具时，`sb` 会列出安装计划，默认拒绝。确认后按需安装 `mise`、`sb` 和 `msb`，校验 SHA-256 并运行检查。只有 PR 任务会提示补装 `gh`，`sb up --node` 不安装它

- 已有工具按 Nix、mise 选中的版本、其他用户和系统路径、`~/.local/share/sb/bin` 的顺序查找。已有版本不兼容时，请通过原安装方式升级
- 非交互环境或使用 `-f -` 管道输入时，缺工具会停止派发。先在终端准备节点。PR 任务还缺 `gh` 时，在终端用任务参数或 `-f <文件>` 派发并确认安装

## 开发与测试

```bash
mise trust && mise run setup   # 安装 prek git hook
mise run test                  # 运行契约测试
mise run lint                  # 运行 fmt、clippy 与 ast-grep 检查
cargo build --release          # 编译优化版 target/release/sb
```

远端缺少 `sb` 时，控制端从同版本 GitHub Release 下载目标平台的归档，校验后通过 SSH 发送。构建时只有 `SB_RELEASE_TAG` 与 `v<Cargo 版本>` 一致才使用该渠道。普通源码构建（包括 `cargo build --release`）需将 `SB_BOOTSTRAP_DIR` 指向目标平台的 CI 产物目录，例如同时包含 `sb-linux-x86_64.tar.gz` 和 `sb-linux-x86_64.tar.gz.sha256` 的目录。控制端在请求安装确认前校验本地归档
