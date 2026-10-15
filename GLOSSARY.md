# agent-sandbox

在 microsandbox 微 VM 上声明式构建 agent 运行环境的仓库：一台 mac 一个常驻 Linux VM，多 agent 进程共享。

## Language

**机器（machine）**:
`machines/` 下一个 attr，描述一台沙箱 VM 的全部差异（挂载、资源、网络、工具、provision）。`nix build .#sb-<名>` 产出对应的 sb CLI。
_Avoid_: 主机、host（host 特指跑 VM 的 mac 宿主）

**宿主（host）**:
跑 microsandbox 与 sb CLI 的 mac。guest 通过 `host.microsandbox.internal` 访问其服务。

**基底（base image）**:
VM 的 OCI 镜像（如 ubuntu），msb 在 create 时固化，换基底必须 `rm` 重建。

**内容层**:
guest 里 omp 本体及其依赖的来源——宿主 `/nix/store` 只读直挂（ADR 0012）。不自建 closure。
_Avoid_: closure、闭包（已被 0012 取代的旧方案用语）

**配置层**:
guest 里 omp 配置的来源——`~/nix-config` 只读挂载 + Home Manager 软链，改 nix-config 即时生效。

**provision**:
`sb up` 后在 VM 内执行的初始化脚本（装插件、端口转发）。由 wrapper 显式调用，与 msb conf 的 `scripts`（只安装不执行）不同。

**netRule**:
追加式网络放行规则（`--net-rule allow@<ip>`），区别于 YAML `allow`（非空即切 deny-by-default）。

**sb CLI**:
`packages/wrapper.nix` 生成的 `sb-<机器名>` 命令，是操作 VM 的唯一入口（up/exec/shell/ssh/serve/status/down/rm）。

**接入**:
一次 `sb exec` 或 `sb shell` 会话（带 nix 工具 PATH）。`sb ssh` 是运维通道，不带工具。多 agent = 同一 VM 的多个接入，共享资源上限。

**stamp**:
provision 写下的已装插件版本标记文件，spec 变更时触发重装。
