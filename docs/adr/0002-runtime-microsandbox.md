# 0002 运行时选 microsandbox

日期:2026-10-14
状态:已接受

## 背景

候选:agents.nix(microsandbox 上验证过的模式)、omp-sbx(依赖闭源 Docker sbx 商业产品)、smolvm(Smolfile 声明式 + k8s RuntimeClass + checkpoint 跨 mac/linux 迁移)、microsandbox 本体。

## 决策

选 **microsandbox**(libkrun 系微 VM,macOS Apple Silicon 经 Hypervisor.framework,boot <200ms)。

理由:agents.nix 已在其上完整验证「nix closure → rootfs 卷 + 持久 session + sops secrets」路径,抄作业路径最短;本机 mise 已装 msb 0.7.7;自带 sandbox YAML 声明式配置面(--conf/--net-conf/--resource-conf 等分域文件)。

## 替代方案

- smolvm:匹配度同样高(Smolfile、k8s、checkpoint),但 agents.nix 作业不能直接抄,SSH/端口映射需自己接。k8s 已缓议后其优势减弱。
- omp-sbx:强绑定 Docker sbx(闭源、需 login),无法自建统一,仅作参考实现。

## 影响

- 后续换运行时(如迁 smolvm)时,conf 生成分叉,wrapper/闭包逻辑可复用。
- msb host 匹配是精确匹配(github.com ≠ api.github.com),secrets 白名单需逐 host 展开。
