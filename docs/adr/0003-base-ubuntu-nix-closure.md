# 0003 基底:ubuntu OCI + nix closure 卷挂 /nix/store

日期:2026-10-14
状态:已被 0012 取代(内容层改为直挂宿主 /nix/store,不再自建 closure)

## 背景

VM 需要声明式、可重复构建的内容层(工具、agent CLI、skills)。候选:全 NixOS rootfs、nix 产 OCI 镜像、ubuntu 基底 + nix closure 卷。

## 决策

基底镜像用现成 `ubuntu` OCI,内容层用 nix closureInfo 算工具闭包,cp 成目录树,以卷挂进 VM 的 `/nix/store`(agents.nix 验证过的路径)。VM 内系统配置(sshd 除外——不装,见 0004)不追求 nix 声明,由 msb conf 覆盖资源/挂载/网络。

## 替代方案

- 全 NixOS rootfs:声明式最彻底,但构建链长、nixos-qemu 学习成本高,与「抄 agents.nix」路线冲突。
- nix 产 OCI 镜像:三环境通用性最好,k8s 缓议后暂无受益方,推迟到需要时再评估。

## 影响

- macOS /nix/store root-owned 只读,closure 必须拷贝到用户目录(~/.local/share/agent-sandbox/)再挂,存在每机器一份的磁盘冗余。
- 镜像与内容解耦:工具集升级 = 重建闭包换卷,不动镜像。
