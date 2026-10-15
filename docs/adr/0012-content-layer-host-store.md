# 0012 内容层:直挂宿主 store + nix-config,不自建 closure

日期:2026-10-15
状态:已接受(supersedes 0003、0011)

## 背景

0003 决策的「closureInfo 算闭包 cp 成目录树挂 /nix/store」与 0011 决策的「agent CLI 走
llm-agents closure」在实际实现中被推翻。本 ADR 记录实际方案与推翻理由。

## 实际方案

1. **内容层 = 宿主 `/nix/store` 直挂(ro, `stat-virt=relaxed`)**:VM 内的 omp 及其全部
   依赖直接解析宿主 store 路径,不自建闭包、不拷贝。
2. **配置层 = `~/nix-config` 直挂(ro)**:Home Manager 的三级软链
   (`~/.omp/agent/config.yml` → store 内 home-manager-files → nix-config 实文件)在
   store 挂载 + nix-config 挂载同时可达时整链可解析。
3. **宿主状态 = `~/.omp/agent` 整目录挂载**(实测 0 个 Mach-O,平台二进制全在
   `agent/` 之外的 `plugins/` `natives/` 等处,不挂)。软链挂载需要
   `follow-root-symlinks` + `stat-virt=relaxed`。
4. **插件 = guest 自装**:宿主 `~/.omp/plugins` 是 darwin 产物,绝不挂;provision 用
   guest 内 bun 按 linux 平台装(fff 需 `fff-bin-linux-arm64-gnu`)。
5. **wrapper 里 `omp` 包参数仅用于拼 entrypoint PATH**,omp 本体来自宿主 store 挂载,
   不进任何 closure。

## 推翻理由

- 自建 closure 需要 closureInfo 构建 + 全量拷贝(~GB 级),而宿主 store 本来就有全部
  产物;直挂零构建、零拷贝,且让 nix-config 软链目标天然可达。
- closure 方案下「改 nix-config 即时生效」失效;直挂后配置热更新保留。
- msb 的两个默认行为曾阻塞此路,均已解决:`follow-root-symlinks`(默认拒挂软链)、
  `stat-virt=relaxed`(默认拒绝读 root-owned store 的权限探测)。

## 替代方案(已被否)

- 自建 closure 卷(0003 原案):零跨仓依赖最纯,代价是构建+拷贝+失热更新,不再值得。
- CLI 进 closure(0011 原案):同上,且 closure 只装 omp 时与 store 直挂无差异。

## 影响

- VM 依赖宿主机器的 `/nix/store` 与 `~/nix-config` 存在且版本匹配,不可迁移到无 store
  的宿主;远程 mac/k8s 形态需要重新设计内容层(届时再立 ADR)。
- 构建时仍需 `--accept-flake-config`:llm-agents 的产物进宿主 store 走
  cache.numtide.com 替换,flake nixConfig 不被下游继承所以要在本 flake 重复声明。
- 宿主 store 升级(nix 升级/包更新)后,VM 内 PATH 引用的 store path 仍有效(garbage
  collection 不碰被引用的 path);但 wrapper 重建前,新旧 entrypoint 可能引用不同
  store path,以 entrypoint 实际写死的路径为准。
