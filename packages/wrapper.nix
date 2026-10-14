# sb CLI: 一个机器一个 wrapper, 管理单个常驻沙箱 VM
# 多 agent 进程 = 多次 sb exec / sb ssh 接入同一个 VM
#
# 工具与配置来源: 直接挂宿主 /nix/store (只读) + 宿主 nix-config 仓库。
# 不再自建 closure —— stat-virt=relaxed 解决了 msb 读宿主 store 的权限问题,
# 而 nix-config 的 Home Manager 软链 (~/.omp/agent/config.yml 等) 需要
# store 内的 home-manager-files 与 nix-config 实文件同时可达才能解析。
{
  pkgs, # native (aarch64-darwin)
  linuxPkgs,
  name,
  machine,
  # agent CLI 来自 llm-agents.nix 上游 (aarch64-linux, 缓存替换), ADR 0011
  omp,
}:
let
  lib = pkgs.lib;

  tools = machine.tools linuxPkgs ++ [ omp ];

  # VM 内入口: 设置 nix 工具 PATH 再 exec
  # 纯文本文件, 由 guest 的 bash 执行 (cmd_exec 显式用 bash 调用, 无需可执行位)
  # 不用 msb --env (会干扰 secret 机制, 见 issue #1607 定稿)
  entrypoint = pkgs.writeText "sb-entrypoint" ''
    export PATH="${lib.makeBinPath tools}:/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin"
    export SSL_CERT_FILE="${linuxPkgs.cacert}/etc/ssl/certs/ca-bundle.crt"
    exec "$@"
  '';

  entrypointGuest = "/nix/store/${builtins.baseNameOf entrypoint}";

  # msb 沙箱配置: JSON 是合法 YAML, nix 直接生成
  # ${HOME} 由 msb 在加载时做环境替换
  # network 不写进 conf: 非空 allow 会切 deny-by-default 白名单, 公网 DNS 会断;
  # profile 组合与规则走 CLI --net / --net-rule (见 cmd_up)
  conf = pkgs.writeText "sb-${name}.yaml" (builtins.toJSON {
    image = machine.image;
    cpus = machine.cpus;
    memory = machine.memory;
    workdir = machine.workdir;
    mounts = machine.mounts;
  });

  # provision 脚本: sb up 后 VM 内执行 (装插件、转发宿主服务等)。
  # msb 的 conf scripts 只是安装成 /.msb/scripts 下的可执行文件, 不会自动跑,
  # 所以由 wrapper 显式调用。
  provisionFile = pkgs.writeText "sb-${name}-provision.sh" (machine.provision or "");

  sbName = "sb-${name}";
in
pkgs.writeShellScriptBin "sb-${name}" ''
  # msb 由 mise 在宿主机管理 (0.7.7+), wrapper 继承环境 PATH
  set -euo pipefail

  SB_NAME="${sbName}"
  CONF="${conf}"
  ENTRYPOINT="${entrypointGuest}"
  PROVISION="${provisionFile}"
  # 网络: profile 组合 (逗号分隔) + 追加规则; 空则不含对应 flag
  NET_PROFILES="${lib.concatStringsSep "," (machine.networkProfiles or [ "public" ])}"
  NET_RULES="${lib.concatStringsSep "," (machine.netRules or [ ])}"
  usage() {
    cat <<EOF
Usage: sb-${name} <command> [args...]

管理常驻 agent 沙箱 $SB_NAME (多 agent 共享, 每次 exec/ssh 即一个接入)

Commands:
  up                 创建(如不存在)并启动 VM
  exec <cmd> ...     在 VM 内以 nix 工具 PATH 执行命令
  shell              交互 shell
  ssh                原生 SSH 会话 (msb ssh)
  serve              暴露 SSH server 127.0.0.1:2222 供外部客户端连接 (前台)
  ssh-config         写入 ~/.ssh/config 条目 (配合 serve)
  status             查看状态
  down               停止 (磁盘保留)
  rm                 销毁 VM
EOF
    exit "''${1:-0}"
  }

  # 组装 msb create 的网络参数
  net_args() {
    [ -n "$NET_PROFILES" ] && printf -- '--net %s ' "$NET_PROFILES"
    [ -n "$NET_RULES" ] && printf -- '--net-rule %s ' "$NET_RULES"
  }

  # provision: VM 内执行 wr 卡不住的初始化 (装插件、端口转发等)
  run_provision() {
    [ -s "$PROVISION" ] || return 0
    echo "Running provision..."
    # shellcheck disable=SC2046
    msb exec "$SB_NAME" -- bash "$ENTRYPOINT" bash "$PROVISION"
  }

  cmd_up() {
    if msb inspect "$SB_NAME" &>/dev/null; then
      msb start "$SB_NAME" 2>/dev/null || true
      echo "$SB_NAME already exists (started if it was stopped)."
    else
      # shellcheck disable=SC2046
      msb create --name "$SB_NAME" --conf "$CONF" $(net_args)
      echo "$SB_NAME created and booted."
    fi
    run_provision
  }

  cmd_exec() {
    exec msb exec "$SB_NAME" -- bash "$ENTRYPOINT" "$@"
  }

  cmd_shell() {
    exec msb exec "$SB_NAME" -t -- bash "$ENTRYPOINT" bash
  }

  [ $# -lt 1 ] && usage 1
  command="$1"; shift

  case "$command" in
    up) cmd_up ;;
    exec)
      [ $# -lt 1 ] && { echo "Usage: sb-${name} exec <cmd> [args...]" >&2; exit 1; }
      cmd_exec "$@"
      ;;
    shell) cmd_shell ;;
    ssh) exec msb ssh "$SB_NAME" "$@" ;;
    serve) exec msb ssh serve "$SB_NAME" "$@" ;;
    ssh-config)
      if ! grep -q "Host $SB_NAME" ~/.ssh/config 2>/dev/null; then
        printf '\nHost %s\n  HostName 127.0.0.1\n  Port 2222\n' "$SB_NAME" >> ~/.ssh/config
        echo "Added Host $SB_NAME to ~/.ssh/config (需要先运行 serve)"
      else
        echo "~/.ssh/config 已有 Host $SB_NAME"
      fi
      ;;
    status) exec msb status "$SB_NAME" ;;
    down) exec msb stop "$SB_NAME" ;;
    rm) msb stop "$SB_NAME" 2>/dev/null || true; exec msb rm "$SB_NAME" ;;
    -h|--help|help) usage 0 ;;
    *) echo "Unknown command: $command" >&2; usage 1 ;;
  esac
''
