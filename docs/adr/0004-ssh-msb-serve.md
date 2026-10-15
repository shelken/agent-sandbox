# 0004 SSH:msb ssh serve, guest 内不装 sshd

日期:2026-10-14
状态:已接受

## 背景

需求:某些客户端(scp/rsync/VS Code/其他 agent)直接 ssh 进 VM。传统做法是 guest 装 sshd + 密钥 + 端口映射。

## 决策

用 microsandbox 原生 SSH:`msb ssh serve <name>` 把沙箱暴露为真 SSH server(默认 127.0.0.1:2222),`msb ssh authorize` 授权 pubkey,guest 内零改动。外部客户端直连 `ssh -p 2222 root@127.0.0.1`(不写宿主 ~/.ssh/config——它是 Home Manager 只读软链,实测追加 Permission denied,故无 ssh-config 子命令)。原生会话走 `msb ssh`(不监听端口)。

## 替代方案

- guest 内装 sshd:多一层系统配置、密钥管理、镜像膨胀,msb 已原生覆盖。
- wrapper 代理 ssh(ProxyCommand):客户端兼容性打折,违背「某些客户端直接连接」诉求。

## 影响

- 暴露范围限宿主本地(127.0.0.1),远程机器需要连时再扩 serve 绑定,需重新评估入站控制。
