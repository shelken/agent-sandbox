{
  description = "agent sandbox: microsandbox 微 VM 上的声明式 agent 环境";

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
                inherit (llm-agents.packages.aarch64-linux) omp pi codex;
              }
            ))
          machines;
    in
    {
      packages.aarch64-darwin = mkPackage "aarch64-darwin";
    };
}
