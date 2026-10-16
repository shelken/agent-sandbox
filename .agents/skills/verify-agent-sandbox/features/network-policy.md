# Network policy

网络策略由 `machines/default.yaml` 显式声明。guest 通过 msb 原生宿主网络访问本机服务，模型配置在构建时派生。

## Sub-features

- `net-public` 保持公网 DNS 与出口可用。
- `net-internal` 放行 YAML 中指定的内网服务地址。
- `net-host` 仅放行宿主 TCP 3425、8080，通过 `dns` 单独允许网关 DNS。
- `net-models` 验证派生模型配置保留端口、路径及远程地址，且实际模型调用成功。

## How to get to it (user POV)

查看 `machines/default.yaml` 的 `network` 段。使用 `./result/bin/sb-default exec`，通过入口 PATH 运行 curl、omp 等工具。

## Driving it with the sb-default CLI

前提：当前 YAML 已创建 VM，宿主的模型服务正在运行。

```bash
./result/bin/sb-default exec curl --fail --max-time 10 https://api.github.com
./result/bin/sb-default exec curl --fail --max-time 10 http://host.microsandbox.internal:3425/v1/models
./result/bin/sb-default exec omp models mp --json
```

然后用实际可用模型执行一条无工具提示，确认收到模型回复。将命令、退出码与回复存入 `artifacts/verify/`。内网端点出现 HTTP 401 可证明网络可达，但不能当作模型调用成功。

验证端口拒绝时，在宿主启动一个临时 loopback 监听端口，先确认宿主可访问，再从 guest 访问同一端口。guest 请求必须失败，同时 3425 与公网 HTTPS 仍成功。不能用宿主本就未监听的端口来证明策略拒绝。

## Gotchas

- 非空 `allow` 列表会改为默认拒绝；保留 `public`、`dns`，按端口添加 `host:tcp:3425` 和 `host:tcp:8080`，不开放整个 `host`。
- `public` 不包含内网地址，DNS rebind protection 也要求实际解析到的内网 IP 已放行。
- guest 的 `127.0.0.1` 属于 guest。派生 `models.microsandbox.yml` 只转换 loopback URL 的主机名，不修改宿主 hosts，也不需要 socat、监听进程或启动时改写模型文件。
- 主模型文件变更后，重新构建并激活 nix-config 的 Home Manager 配置来更新派生产物。
