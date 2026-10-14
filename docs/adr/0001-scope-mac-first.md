# 0001 第一期范围:本地 mac 单 VM,homelab/k8s 缓议

日期:2026-10-14
状态:已接受

## 背景

home-ops issue #1607 要求三环境(本地 mac / 远程 mac / k8s)统一的声明式 agent 沙箱。一次性设计三环境会把 k8s RuntimeClass、远程宿主分发等不确定性引入第一期,拖慢本地可用。

## 决策

第一期只做「本地 mac 上一个常驻 VM」:多 agent 进程(msb exec / ssh)共享。homelab/k8s 部署路径完全不设计,但 conf/覆盖层结构为其留接口。

## 替代方案

- 三环境同时设计——被否,依赖未验证的 k8s 集成,阻塞本地落地。

## 影响

- k8s 形态(smolvm 式 RuntimeClass 或其他)延后决策。
- 覆盖层(machines/)字段命名保持环境无关(image/cpus/memory/mounts/network)。
