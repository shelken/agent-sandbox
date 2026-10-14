# sb CLI: 一个机器一个 wrapper, 管理单个常驻沙箱 VM
# 多 agent 进程 = 多次 sb exec / sb ssh 接入同一个 VM
#
# 平台策略: 所有本地构建的 derivation 都用 darwin pkgs;
# aarch64-linux 工具包只作为 store path 输入(缓存替换, 不本地构建),
# closure 拷贝后挂进 VM 的 /nix/store。
{
  pkgs, # native (aarch64-darwin)
  linuxPkgs,
  name,
  machine,
  # agent CLI 来自 llm-agents.nix 上游 (aarch64-linux, 缓存替换), ADR 0011
  # 引入逻辑见 docs/adr/0011: 有缓存的进 tools, 无缓存的走 provision
  omp,
}:
let
  lib = pkgs.lib;

  tools = machine.tools linuxPkgs ++ [ omp ];

  # VM 内入口: 设置 nix 工具 PATH 再 exec。
  entrypoint = pkgs.writeText "sb-entrypoint" ''
    #!/bin/bash
    export PATH="${lib.makeBinPath tools}:/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin"
    export SSL_CERT_FILE="${linuxPkgs.cacert}/etc/ssl/certs/ca-bundle.crt"
    exec "$@"
  '';
  # darwin 构建(纯文本文件), shebang 用 guest ubuntu 的 /bin/bash。
  # 不用 msb --env (会干扰 secret 机制, 见 issue #1607 定稿)

  closure = import ./closure.nix {
    inherit pkgs entrypoint;
    roots = tools;
  };

  entrypointGuest = "/nix/store/${builtins.baseNameOf entrypoint}";

  # msb 沙箱配置: JSON 是合法 YAML, nix 直接生成
  # ${HOME} 由 msb 在加载时做环境替换
  conf = pkgs.writeText "sb-${name}.yaml" (builtins.toJSON (
    {
      image = machine.image;
      cpus = machine.cpus;
      memory = machine.memory;
      workdir = machine.workdir;
      network = machine.network;
      mounts = machine.mounts;
    }
    // lib.optionalAttrs (machine ? provision) {
      # nix 打不了的包走这里: sb up 时在 VM 内自动执行 (mise install 等)
      scripts = [ machine.provision ];
    }
  ));

  sbName = "sb-${name}";
  sessionDir = "\$HOME/.local/share/agent-sandbox/${sbName}";
in
pkgs.writeShellScriptBin "sb-${name}" ''
  # msb 由 mise 在宿主机管理 (0.7.7+), wrapper 继承环境 PATH
  set -euo pipefail

  SB_NAME="${sbName}"
  CONF="${conf}"
  CLOSURE="${closure}"
  ENTRYPOINT="${entrypointGuest}"
  SESSION_DIR="${sessionDir}"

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
  rm                 销毁 VM 并清理本地数据
EOF
    exit "''${1:-0}"
  }

  # closure 拷贝到用户目录: /nix/store root-owned 只读, msb virtiofs 读不了
  setup_closure() {
    if [ ! -d "$SESSION_DIR/closure" ]; then
      echo "Setting up nix closure..."
      mkdir -p "$SESSION_DIR/closure"
      cp -a "$CLOSURE/nix/store/." "$SESSION_DIR/closure/"
      chmod -R u+w "$SESSION_DIR/closure" 2>/dev/null || true
    fi
  }

  cmd_up() {
    setup_closure
    if msb inspect "$SB_NAME" &>/dev/null; then
      msb start "$SB_NAME" 2>/dev/null || true
      echo "$SB_NAME already exists (started if it was stopped)."
    else
      msb create --name "$SB_NAME" \
        --conf "$CONF" \
        --volume "$SESSION_DIR/closure:/nix/store"
      echo "$SB_NAME created and booted."
    fi
  }

  cmd_exec() {
    exec msb exec "$SB_NAME" -- "$ENTRYPOINT" "$@"
  }

  cmd_shell() {
    exec msb exec "$SB_NAME" -- "$ENTRYPOINT" bash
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
      # 幂等写入 ssh config
      if ! grep -q "Host $SB_NAME" ~/.ssh/config 2>/dev/null; then
        printf '\nHost %s\n  HostName 127.00.0.1\n  Port 2222\n' "$SB_NAME" >> ~/.ssh/config
        echo "Added Host $SB_NAME to ~/.ssh/config (需要先运行 serve)"
      else
        echo "~/.ssh/config 已有 Host $SB_NAME"
      fi
      ;;
    status) exec msb status "$SB_NAME" ;;
    down) exec msb stop "$SB_NAME" ;;
    rm)
      msb rm "$SB_NAME"
      rm -rf "''${SESSION_DIR:?}"
      echo "$SB_NAME removed."
      ;;
    -h|--help|help) usage 0 ;;
    *) echo "Unknown command: $command" >&2; usage 1 ;;
  esac
''
