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

    # 宿主目录挂载 (msb 支持 ${HOME} 环境替换)
    # 项目工作区 + agent 状态挂宿主(重建不丢), 缓存留 VM 磁盘
    mounts = [
      "\${HOME}/Code:/workspace"
      "\${HOME}/.omp:/root/.omp"
      "\${HOME}/.agents/skills:/root/.agents/skills"
    ];

    # closure 工具集 (aarch64-linux 包), 打包为 VM 内 /nix/store 卷
    # agent CLI 预置从这里扩展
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
