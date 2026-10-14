# 0010 本地构建 derivation 一律 darwin 平台

日期:2026-10-14
状态:已接受

## 背景

macOS 上无法执行 aarch64-linux builder(无 KVM/binfmt 执行器)。第一版曾把 closure/entrypoint 用 linuxPkgs 构建,`sb-entrypoint` 构建报 "executing bash: Undefined error: 0"。

## 决策

所有本地构建的 derivation(closure 目录树、entrypoint 脚本、wrapper、conf 生成)一律用 darwin pkgs。aarch64-linux 工具包只作为 store path 输入:eval 得到路径,realize 走缓存替换,永远不需要本地跑 linux builder。

entrypoint 是 darwin 产的纯文本文件,shebang 指向 guest ubuntu 的 `/bin/bash`(VM 内执行);PATH 内容是 makeBinPath 算出的字符串。

## 替代方案

- 远程 linux builder:引入基建依赖,第一期无必要。

## 影响

- 闭包内容受限于「缓存里有的 aarch64-linux 包」;需要自行编译的 linux 包(如 llm-agents.nix 里 fork 过的 pi)若不在缓存,此路径失效,需引入 linux builder 或二进制分发——这是 0011(agent CLI 进 VM)要面对的约束。
- 调试时 `nix build` 报错要确认没被管道吞退出码(本次事故:tail 吞错,旧 result 误导排查)。
