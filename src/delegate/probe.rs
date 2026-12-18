use std::collections::BTreeMap;
use std::io::{self, IsTerminal, Write};

use crate::bail;
use crate::error::Result;
use crate::obs::Tracer;
use crate::util::output_detail;

use super::model::{NodeState, NodeStatus};
use super::remote::{run_remote_sb, run_remote_sh, stream_remote_sb, stream_remote_sh};

const PROBE_SSH_OPTIONS: &[&str] = &["-o", "ConnectTimeout=5"];

const RUNTIME_TOOLS: &[(&str, &str)] = &[
    ("sb", "github:shelken/agent-sandbox"),
    ("msb", "microsandbox"),
];

const PROBE_SH: &str = r#"set -eu
os="$(uname -s 2>/dev/null || echo unknown)"
arch="$(uname -m 2>/dev/null || echo unknown)"
printf 'os=%s\narch=%s\n' "$os" "$arch"
printf 'git=%s\n' "$(command -v git 2>/dev/null || true)"
for cmd in sb msb; do
  found="$(command -v "$cmd" 2>/dev/null || true)"
  if [ -z "$found" ] && command -v mise >/dev/null 2>&1; then
    found="$(mise which "$cmd" 2>/dev/null || true)"
  fi
  printf '%s=%s\n' "$cmd" "$found"
done
if [ "$os" = "Linux" ]; then
  if [ ! -e /dev/kvm ]; then echo 'kvm=missing'
  elif [ -r /dev/kvm ] && [ -w /dev/kvm ]; then echo 'kvm=ok'
  else echo 'kvm=no_perm'
  fi
else
  echo 'kvm=na'
fi
"#;

const INSTALL_SH: &str = r#"set -eu
if ! command -v mise >/dev/null 2>&1; then
  curl -fsSL https://mise.run | sh
fi
if [ "$#" -gt 0 ]; then
  MISE_MINIMUM_RELEASE_AGE=0 mise use -g "$@"
  mise reshim
fi
"#;

struct Facts {
    supported: bool,
    is_linux: bool,
    platform: String,
    has_git: bool,
    kvm: String,
    missing: Vec<(&'static str, &'static str)>,
}

impl Facts {
    fn parse(stdout: &str) -> Self {
        let map: BTreeMap<&str, &str> = stdout
            .lines()
            .filter_map(|line| line.split_once('='))
            .map(|(k, v)| (k.trim(), v.trim()))
            .collect();
        let has = |key: &str| map.get(key).is_some_and(|v| !v.is_empty());
        let os = map.get("os").copied().unwrap_or("");
        let arch = map.get("arch").copied().unwrap_or("");
        let (supported, is_linux, platform) = match (os, arch) {
            ("Darwin", "arm64" | "aarch64") => (true, false, "darwin/arm64".to_string()),
            ("Linux", "arm64" | "aarch64") => (true, true, "linux/arm64".to_string()),
            ("Linux", "x86_64" | "amd64") => (true, true, "linux/x86_64".to_string()),
            ("", _) | (_, "") => (false, false, "-".to_string()),
            _ => (
                false,
                os == "Linux",
                format!("{}/{arch}", os.to_lowercase()),
            ),
        };
        let missing = RUNTIME_TOOLS
            .iter()
            .copied()
            .filter(|(name, _)| !has(name))
            .collect();
        Self {
            supported,
            is_linux,
            platform,
            has_git: has("git"),
            kvm: map.get("kvm").copied().unwrap_or("na").to_string(),
            missing,
        }
    }

    fn missing_names(&self) -> Vec<String> {
        self.missing
            .iter()
            .map(|(name, _)| (*name).to_string())
            .collect()
    }
}

fn classify(node: &str, facts: &Facts) -> Option<NodeStatus> {
    let platform = facts.platform.clone();
    if !facts.supported {
        return Some(NodeStatus::unhealthy(
            node,
            Some(platform.clone()),
            format!("不支持的平台: {platform}（仅支持 darwin/arm64、linux/arm64、linux/x86_64）"),
        ));
    }
    if facts.is_linux {
        match facts.kvm.as_str() {
            "missing" => {
                return Some(NodeStatus::unhealthy(
                    node,
                    Some(platform),
                    "Linux 宿主机缺少 /dev/kvm（请开启虚拟化并加载 kvm 模块）".to_string(),
                ));
            }
            "no_perm" => {
                return Some(NodeStatus::unhealthy(
                    node,
                    Some(platform),
                    "当前用户无 /dev/kvm 读写权限（请加入 kvm 组并重新登录）".to_string(),
                ));
            }
            _ => {}
        }
    }
    if !facts.has_git {
        return Some(NodeStatus::unhealthy(
            node,
            Some(platform),
            "远端缺少 git（请通过系统包管理器安装）".to_string(),
        ));
    }
    if !facts.missing.is_empty() {
        let missing = facts.missing_names();
        let reason = format!("缺少 {}", missing.join("、"));
        return Some(NodeStatus::not_deployed(node, platform, missing, reason));
    }
    None
}

fn probe_with_facts(node: &str, tracer: &Tracer) -> (NodeStatus, Option<Facts>) {
    let output = match tracer.span("probe", node, || {
        run_remote_sh(
            node,
            PROBE_SH,
            std::iter::empty::<&str>(),
            PROBE_SSH_OPTIONS,
        )
    }) {
        Ok(out) if out.status.success() => out,
        Ok(out) => return (NodeStatus::unreachable(node, output_detail(&out)), None),
        Err(err) => return (NodeStatus::unreachable(node, err.to_string()), None),
    };

    let facts = Facts::parse(&String::from_utf8_lossy(&output.stdout));
    if let Some(status) = classify(node, &facts) {
        tracer.event(
            "probe.state",
            &format!("{node}={} ({})", status.state, facts.platform),
        );
        return (status, Some(facts));
    }

    let status_out = match tracer.span("node.status", node, || {
        run_remote_sb(node, ["_node", "status"], None, PROBE_SSH_OPTIONS)
    }) {
        Ok(out) if out.status.success() => out,
        Ok(out) => {
            return (
                NodeStatus::unhealthy(
                    node,
                    Some(facts.platform.clone()),
                    format!("远端 sb 运行异常: {}", output_detail(&out)),
                ),
                Some(facts),
            );
        }
        Err(err) => {
            return (
                NodeStatus::unhealthy(
                    node,
                    Some(facts.platform.clone()),
                    format!("执行远端 sb _node status 失败: {err}"),
                ),
                Some(facts),
            );
        }
    };

    match serde_json::from_slice::<NodeStatus>(&status_out.stdout) {
        Ok(mut status) => {
            status.node = node.to_string();
            status.reachable = true;
            status.platform = Some(facts.platform.clone());
            if let Some(vm_error) = status.vm_error.clone().filter(|v| !v.is_empty()) {
                status.state = NodeState::Unhealthy;
                status.error = Some(format!("VM 状态查询异常: {vm_error}"));
            } else if status.state == NodeState::Ready {
                status.error = None;
            }
            tracer.event(
                "probe.state",
                &format!("{node}={} ({})", status.state, facts.platform),
            );
            (status, Some(facts))
        }
        Err(err) => (
            NodeStatus::unhealthy(
                node,
                Some(facts.platform.clone()),
                format!("远端 sb _node status 返回无效 JSON: {err}"),
            ),
            Some(facts),
        ),
    }
}

pub fn probe_remote(node: &str, tracer: &Tracer) -> NodeStatus {
    probe_with_facts(node, tracer).0
}

pub fn ensure_remote_ready(node: &str, tracer: &Tracer) -> Result<bool> {
    let (status, facts) = probe_with_facts(node, tracer);
    match status.state {
        NodeState::Ready => Ok(false),
        NodeState::Unreachable => bail!(
            "节点 {node} 不可达: {}",
            status.error.as_deref().unwrap_or("SSH 连接失败")
        ),
        NodeState::Unhealthy => bail!(
            "节点 {node} 运行时异常: {}",
            status.error.as_deref().unwrap_or("运行时异常")
        ),
        NodeState::NotDeployed => {
            let Some(facts) = facts else {
                bail!("节点 {node} 探活结果不完整");
            };
            install_missing(node, &facts, tracer)?;
            Ok(true)
        }
    }
}

fn install_missing(node: &str, facts: &Facts, tracer: &Tracer) -> Result<()> {
    if !io::stdin().is_terminal() || !io::stderr().is_terminal() {
        bail!(
            "节点 {node} ({}) 尚未部署（缺少 {}），非交互环境无法确认安装；请在终端运行 `sb up --node {node}`",
            facts.platform,
            facts.missing_names().join("、")
        );
    }

    eprintln!(
        "[sb] 节点 {node} ({}) 尚未部署，将安装至用户目录（不使用 sudo）：",
        facts.platform
    );
    for (name, spec) in &facts.missing {
        eprintln!("  - {name} ({spec})");
    }
    eprint!("确认在 {node} 上执行以上安装并验收？[y/N] ");
    io::stderr().flush()?;
    let mut answer = String::new();
    io::stdin().read_line(&mut answer)?;
    if !matches!(answer.trim().to_lowercase().as_str(), "y" | "yes") {
        bail!("已取消，未在节点 {node} 安装任何组件");
    }

    let specs: Vec<&str> = facts.missing.iter().map(|(_, spec)| *spec).collect();
    let rc = tracer.span("bootstrap.install", node, || {
        stream_remote_sh(node, INSTALL_SH, specs, &[])
    })?;
    if rc != 0 {
        bail!("节点 {node} 自动补齐失败 (rc={rc})");
    }

    eprintln!("[sb] 正在节点 {node} 上执行 sb doctor 验收...");
    let doctor_rc = tracer.span("bootstrap.doctor", node, || {
        stream_remote_sb(node, ["doctor"], &[])
    })?;
    if doctor_rc != 0 {
        bail!("节点 {node} 安装完成但 sb doctor 验收失败 (rc={doctor_rc})");
    }

    let after = probe_remote(node, tracer);
    if after.state != NodeState::Ready {
        bail!(
            "节点 {node} 补齐后未进入就绪状态: {}",
            after.error.as_deref().unwrap_or("状态异常")
        );
    }
    eprintln!("[sb] 节点 {node} ({}) 已就绪", facts.platform);
    Ok(())
}
