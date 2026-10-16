---
status: accepted
date: 2026-10-17
---

# 声明式接入 msb secrets 代理

复用 nix-config 现有 sec-run 作为宿主凭据入口，由其读取已有 sops-nix 与宿主环境来源，并向 msb 进程提供变量。agent-sandbox 仅消费变量名与机器 YAML 中的目标授权，不管理凭据存放位置、不复制密钥、不维护另一份凭据来源映射，也不共享宿主 SSH 私钥。

模型请求与 Git HTTPS 经 msb 原生 secret proxy 完成鉴权的接线仍需实机验证；仅在出现实际阻塞时处理具体问题。

插件安装、更新与修复属于软件自身职责，不纳入 sandbox 生命周期管理。仅在实际使用受到阻塞时处理具体问题，不预设安装、同步或修复流程。
