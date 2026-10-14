# nix closure → 目录树, 作为卷挂进 VM 的 /nix/store
#
# 注意平台: 本 derivation 用 darwin pkgs 构建(本地跑 darwin bash);
# roots 是 aarch64-linux 的 store path, 作为输入走缓存替换, 不在本地构建。
# macOS /nix/store 是 root-owned 只读, msb virtiofs 读不了,
# wrapper 会把这份产物拷贝到用户目录再挂 (agents.nix 验证过的路径)
{
  pkgs, # native (aarch64-darwin)
  roots, # aarch64-linux 工具的 store path 列表
  entrypoint, # darwin 产出的入口脚本文件 (VM 内执行, shebang 指向 guest 的 /bin/bash)
}:
let
  closure = pkgs.closureInfo { rootPaths = roots; };
in
pkgs.runCommand "agent-sandbox-closure" { } ''
  mkdir -p $out/nix/store
  while IFS= read -r path; do
    cp -a "$path" "$out/nix/store/"
  done < "${closure}/store-paths"
  cp "${entrypoint}" "$out/nix/store/$(basename "${entrypoint}")"
  chmod +x "$out/nix/store/$(basename "${entrypoint}")"
''
