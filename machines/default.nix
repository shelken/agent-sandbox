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
    # ~/.omp/agent 整目录挂载(实测 9000+ 文件中 0 个 Mach-O; darwin 专用产物
    # 都在 agent/ 之外的 ~/.omp/plugins 与 ~/.omp/natives, 那两个不挂)。
    # agent/cache、agent/logs 随目录共享; 顶层 ~/.omp/cache、~/.omp/logs 不挂。
    # follow-root-symlinks: config.yml 等是 Home Manager 软链, msb 默认拒挂软链;
    # stat-virt=relaxed: 软链最终落在宿主 root-owned 的 /nix/store, 需放宽探测。
    mounts = [
      "\${HOME}/Code:/workspace"
      "\${HOME}/.omp/agent:/root/.omp/agent:follow-root-symlinks,stat-virt=relaxed"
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
      set -e

      # --- omp 插件 (stamp 记录已装 spec, 升版本时自动重装) ---
      spec='@ff-labs/pi-fff@0.11.0'
      stamp=/root/.omp/plugins/.pi-fff-spec
      if [ ! -d /root/.omp/plugins/node_modules/fff-bin-linux-arm64-gnu ] || [ "$(cat "$stamp" 2>/dev/null)" != "$spec" ]; then
        omp plugin install "$spec" || { echo "plugin install failed: $spec" >&2; exit 1; }
        mkdir -p /root/.omp/plugins
        printf '%s' "$spec" > "$stamp"
      fi

      # --- 宿主 magpie 端口转发 ---
      if ! pgrep -f "TCP-LISTEN:3425" >/dev/null 2>&1; then
        nohup socat TCP-LISTEN:3425,fork,reuseaddr,bind=127.0.0.1 \
          TCP:host.microsandbox.internal:3425 >/tmp/socat-magpie.log 2>&1 &
        sleep 1
      fi
      # magpie 未起/转发失败只影响 mp provider, 不阻断 up
      curl -sf -o /dev/null --max-time 5 http://127.0.0.1:3425/v1/models \
        || echo "warn: magpie 转发未就绪 (mp provider 不可用, 宿主 magpie 起了吗?)" >&2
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
