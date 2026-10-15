{
  description = "agent sandbox: microsandbox 微 VM 上的声明式 agent 环境";

  # llm-agents 的产物托管在 numtide 自己的缓存; flake 的 nixConfig 不会被下游继承,
  # 所以必须在这里重复声明, 否则 omp 等包会被误判为"需从源码构建"(900+ 步真编译)
  nixConfig = {
    extra-substituters = [ "https://cache.numtide.com" ];
    extra-trusted-public-keys = [
      "niks3.numtide.com-1:DTx8wZduET09hRmMtKdQDxNNthLQETkc/yaX7M4qK0g="
    ];
  };
  # 与 nix-config 的 nixpkgs-darwin 同 ref; rev 由本仓库 lock 锁定。
  # host 工具链(writeShellScriptBin 等)由此提供; omp 走 llm-agents 自己的 pin
  inputs.nixpkgs.url = "github:nixos/nixpkgs/nixpkgs-unstable";

  inputs.llm-agents.url = "github:numtide/llm-agents.nix";

  outputs = { self, nixpkgs, llm-agents }:
    let
      # 机器覆盖层: 每台机器一个 attr, 差异只在挂载/资源/工具集
      # 见 machines/default.nix
      machines = import ./machines;

      mkPackage = system:
        let
          pkgs = nixpkgs.legacyPackages.${system};
          linuxPkgs = nixpkgs.legacyPackages.aarch64-linux;
        in
        pkgs.lib.mapAttrs'
          (name: machine:
            pkgs.lib.nameValuePair "sb-${name}" (
              import ./packages/wrapper.nix {
                inherit pkgs linuxPkgs name machine;
                inherit (llm-agents.packages.aarch64-linux) omp;
              }
            ))
          machines;
    in
    {
      packages.aarch64-darwin = mkPackage "aarch64-darwin";
    };
}
