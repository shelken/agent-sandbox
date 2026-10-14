# 机器覆盖层: 基底之外每台机器的差异(挂载/资源/工具集)
# 新机器 = 新增一个 attr, nix build .#sb-<name> 产出该机器的 sb CLI
{
  default = {
    image = "ubuntu";
    cpus = 4;
    memory = "8G";
    workdir = "/workspace";

    # 网络: public = 公网可达, 私网/回环/元数据封禁 (msb docs/cli/configuration.mdx)。
    # host profile: 允许访问宿主服务 (host.microsandbox.internal)。
    # 内网 LLM 端点在私网, 需追加放行 —— 走 netRules (CLI --net-rule, 追加语义),
    # 不用 YAML allow: 非空 allow 会切成 deny-by-default 白名单, 公网 DNS 会断。
    # 另: msb 的 DNS rebinding 保护拒绝解析到私网的域名, 必须放行解析后的真实 IP
    #     (commandcode.int.ooooo.space → 192.168.69.46)。
    # 宿主 magpie(127.0.0.1:3425) 是 mp provider 后端: VM 内 127.0.0.1 指向 guest
    # 自己, 靠 provision 里的 socat 转发到 host.microsandbox.internal:3425。
    networkProfiles = [ "public" "host" ];
    netRules = [
      "allow@192.168.69.46"
      "allow@192.168.69.60"
    ];

    # 宿主目录挂载。
    #
    # 设计原则: 平台无关的共享, 平台专用的隔离。
    # ~/.omp 里混着三类内容 ——
    #   1) 状态数据(agent.db/sessions/memories/history.db/blobs/auth.json): 平台无关, 挂
    #   2) 配置(config.yml/models.yml/permissions.yaml/AGENTS.md/agents/extensions):
    #      平台无关(经 nix-config 软链), 挂
    #   3) 平台二进制(plugins/@ff-labs/*-darwin-arm64, natives/*.darwin-arm64.node,
    #      plugins/node_modules/@yuuang/ffi-rs-darwin-arm64, node-pty/prebuilds/darwin-*):
    #      darwin 专用, 挂进 Linux guest 会导致 fff 等原生模块加载失败 —— 绝不挂
    # 所以 agent/ 下逐项白名单挂载, plugins/natives/cache/logs 一律不进 VM,
    # 由 VM 自行安装/生成。
    mounts = [
      "\${HOME}/Code:/workspace"

      # --- omp 状态 (平台无关) ---
      "\${HOME}/.omp/agent/agent.db:/root/.omp/agent/agent.db"
      "\${HOME}/.omp/agent/agent.db-shm:/root/.omp/agent/agent.db-shm"
      "\${HOME}/.omp/agent/agent.db-wal:/root/.omp/agent/agent.db-wal"
      "\${HOME}/.omp/agent/history.db:/root/.omp/agent/history.db"
      "\${HOME}/.omp/agent/history.db-shm:/root/.omp/agent/history.db-shm"
      "\${HOME}/.omp/agent/history.db-wal:/root/.omp/agent/history.db-wal"
      "\${HOME}/.omp/agent/models.db:/root/.omp/agent/models.db"
      "\${HOME}/.omp/agent/models.db-shm:/root/.omp/agent/models.db-shm"
      "\${HOME}/.omp/agent/models.db-wal:/root/.omp/agent/models.db-wal"
      "\${HOME}/.omp/agent/skill-descriptions.db:/root/.omp/agent/skill-descriptions.db"
      "\${HOME}/.omp/agent/skill-descriptions.db-shm:/root/.omp/agent/skill-descriptions.db-shm"
      "\${HOME}/.omp/agent/skill-descriptions.db-wal:/root/.omp/agent/skill-descriptions.db-wal"
      "\${HOME}/.omp/agent/auth.json:/root/.omp/agent/auth.json"
      "\${HOME}/.omp/agent/blobs:/root/.omp/agent/blobs"
      "\${HOME}/.omp/agent/sessions:/root/.omp/agent/sessions"
      "\${HOME}/.omp/agent/memories:/root/.omp/agent/memories"
      "\${HOME}/.omp/agent/terminal-sessions:/root/.omp/agent/terminal-sessions"
      "\${HOME}/.omp/agent/predict:/root/.omp/agent/predict"

      # --- omp 配置 (平台无关, nix-config 软链; 需 store + nix-config 可达) ---
      # follow-root-symlinks: 这些源路径本身是 Home Manager 软链, msb 默认拒绝挂软链
      "\${HOME}/.omp/agent/config.yml:/root/.omp/agent/config.yml:follow-root-symlinks,stat-virt=relaxed"
      "\${HOME}/.omp/agent/models.yml:/root/.omp/agent/models.yml:follow-root-symlinks,stat-virt=relaxed"
      "\${HOME}/.omp/agent/permissions.yaml:/root/.omp/agent/permissions.yaml:follow-root-symlinks,stat-virt=relaxed"
      "\${HOME}/.omp/agent/keybindings.yml:/root/.omp/agent/keybindings.yml:follow-root-symlinks,stat-virt=relaxed"
      "\${HOME}/.omp/agent/AGENTS.md:/root/.omp/agent/AGENTS.md:follow-root-symlinks,stat-virt=relaxed"
      "\${HOME}/.omp/agent/APPEND_SYSTEM.md:/root/.omp/agent/APPEND_SYSTEM.md"
      "\${HOME}/.omp/agent/agents:/root/.omp/agent/agents:follow-root-symlinks,stat-virt=relaxed"
      "\${HOME}/.omp/agent/extensions:/root/.omp/agent/extensions:follow-root-symlinks,stat-virt=relaxed"
      "\${HOME}/.omp/agent/context-prune:/root/.omp/agent/context-prune"

      # --- skills ---
      "\${HOME}/.agents:/root/.agents:follow-root-symlinks,stat-virt=relaxed"

      # --- nix-config 软链的最终落点 (config.yml/models.yml 等实文件在此) ---
      "\${HOME}/nix-config:\${HOME}/nix-config:ro"

      # --- 宿主 store: 提供 omp 二进制及其依赖; ro 防 agent 破坏 ---
      "/nix/store:/nix/store:ro,stat-virt=relaxed"
    ];

    # sb up 时 VM 内自动执行 (nix 打不了/平台相关的东西都在这准备):
    #   1) 装 omp 插件 —— 宿主 ~/.omp/plugins 是 darwin 产物, 不挂进 VM,
    #      由 guest 自己按 linux 平台装 (需 bun, 已在 tools)
    #   2) 转发 guest loopback:3425 → 宿主 magpie, 使 models.yml 里写死的
    #      http://127.0.0.1:3425/v1 在 VM 内可用 (mp provider 的 50 个模型)
    provision = ''
      # --- omp 插件 (幂等: 已装则跳过) ---
      if [ ! -d /root/.omp/plugins/node_modules/@ff-labs/fff-bin-linux-arm64-gnu ]; then
        for spec in @ff-labs/pi-fff@0.11.0; do
          omp plugin install "$spec" || echo "plugin install failed: $spec" >&2
        done
      fi

      # --- 宿主 magpie 端口转发 ---
      if ! pgrep -f "TCP-LISTEN:3425" >/dev/null 2>&1; then
        nohup socat TCP-LISTEN:3425,fork,reuseaddr,bind=127.0.0.1 \
          TCP:host.microsandbox.internal:3425 >/tmp/socat-magpie.log 2>&1 &
        sleep 1
      fi
    '';

    tools = linuxPkgs: with linuxPkgs; [
      bashInteractive
      coreutils
      ripgrep
      fd
      git
      gh
      jq
      curl
      mise
      cacert
      # omp 装插件需要 bun (VM 内无内嵌运行时)
      bun
      # provision 里转发宿主 magpie 端口
      socat
    ];
  };
}
