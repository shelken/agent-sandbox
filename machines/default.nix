# 机器覆盖层: 基底之外每台机器的差异(挂载/资源/工具集)
# 新机器 = 新增一个 attr, nix build .#sb-<name> 产出该机器的 sb CLI
{
  default = {
    # 基底镜像 (OCI 引用)
    image = "ubuntu";

    # 资源上限: 多 agent 共享这一个 VM
    cpus = 4;
    memory = "8G";

    workdir = "/workspace";

    # 网络: public=默认(公共互联网可达, 私网/元数据地址封禁)
    # 收紧时改为 attrset: { policy = "public"; allow = [ "api.github.com" ]; }
    network = "public";

    # 宿主目录挂载 (msb 支持 ${HOME} 环境替换; 选项见 msb 卷文档)
    #
    # /nix/store: 提供 VM 内工具(omp 等) + nix-config 软链的 store 侧目标。
    #   stat-virt=relaxed 是 msb 对宿主 store 的权限探测要求(不加会 permission denied);
    #   ro 保证 agent 无法破坏宿主 store。
    # ~/nix-config: Home Manager 软链最终指向的仓库实文件(config.yml/models.yml 等),
    #   挂了它 VM 内的 agent 配置才可解析, 且改 nix-config 即时生效。
    # ~/.omp / ~/.agents: agent 状态与 skills (状态挂宿主, 重建 VM 不丢)
    mounts = [
      "\${HOME}/Code:/workspace"
      "\${HOME}/.omp:/root/.omp"
      "\${HOME}/.agents:/root/.agents"
      "\${HOME}/nix-config:\${HOME}/nix-config:ro"
      "/nix/store:/nix/store:ro,stat-virt=relaxed"
    ];

    # 工具集 (aarch64-linux 包, 只作 store path 输入, 由宿主 store 提供)
    # 新增工具: 加一行, 重建 wrapper, rm + up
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
    ];
  };
}
