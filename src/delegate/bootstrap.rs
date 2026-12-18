use std::collections::BTreeMap;
use std::io::{self, IsTerminal, Write};

use crate::bail;
use crate::error::Result;
use crate::obs::Tracer;
use crate::util::output_detail;

use super::nodes::{NodeState, NodeStatus};
use super::remote::{
    REMOTE_PATH_EXPORT, run_remote_sb, run_remote_shell, run_remote_shell_to_stderr,
};

// renovate: datasource=github-release-attachments depName=jdx/mise
pub const MISE_DARWIN_ARM64_VERSION: &str = "v2026.12.10";
pub const MISE_DARWIN_ARM64_SHA256: &str =
    "381a5f05f3ad9c93f36a7c89fd9cbfdb30842b9522ac90c9133552afe3b2390b";
// renovate: datasource=github-release-attachments depName=jdx/mise
pub const MISE_LINUX_ARM64_VERSION: &str = "v2026.12.10";
pub const MISE_LINUX_ARM64_SHA256: &str =
    "082f139671d9595461e7c26f2847b076c55b58823d539265da9aaa85a4e962ad";
// renovate: datasource=github-release-attachments depName=jdx/mise
pub const MISE_LINUX_X64_VERSION: &str = "v2026.12.10";
pub const MISE_LINUX_X64_SHA256: &str =
    "c8e14b5921c56735417a9d9b5e54f18d829f26905a142d3584a7dace80b21b98";

pub const SB_VERSION: &str = env!("CARGO_PKG_VERSION");

const PROBE_SSH_OPTIONS: &[&str] = &["-o", "ConnectTimeout=5"];

const REMOTE_PROBE_BODY: &str = r#"
printf 'os=%s\narch=%s\n' "$(uname -s 2>/dev/null || echo unknown)" "$(uname -m 2>/dev/null || echo unknown)"
for cmd in sb msb mise git gh curl; do
  printf '%s=%s\n' "$cmd" "$(command -v "$cmd" 2>/dev/null || true)"
done
if [ "$(uname -s 2>/dev/null)" = "Linux" ]; then
  if [ ! -e /dev/kvm ]; then
    echo 'kvm=missing'
  elif [ -r /dev/kvm ] && [ -w /dev/kvm ]; then
    echo 'kvm=ok'
  else
    echo 'kvm=no_perm'
  fi
else
  echo 'kvm=na'
fi
"#;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RemotePlatform {
    DarwinArm64,
    LinuxArm64,
    LinuxX86_64,
}

impl RemotePlatform {
    pub fn parse(os: &str, arch: &str) -> Option<Self> {
        match (os, arch) {
            ("Darwin", "arm64" | "aarch64") => Some(Self::DarwinArm64),
            ("Linux", "arm64" | "aarch64") => Some(Self::LinuxArm64),
            ("Linux", "x86_64" | "amd64") => Some(Self::LinuxX86_64),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::DarwinArm64 => "darwin/arm64",
            Self::LinuxArm64 => "linux/arm64",
            Self::LinuxX86_64 => "linux/x86_64",
        }
    }

    pub fn mise_release(self) -> (&'static str, &'static str, &'static str) {
        match self {
            Self::DarwinArm64 => (
                MISE_DARWIN_ARM64_VERSION,
                "macos-arm64",
                MISE_DARWIN_ARM64_SHA256,
            ),
            Self::LinuxArm64 => (
                MISE_LINUX_ARM64_VERSION,
                "linux-arm64-musl",
                MISE_LINUX_ARM64_SHA256,
            ),
            Self::LinuxX86_64 => (
                MISE_LINUX_X64_VERSION,
                "linux-x64-musl",
                MISE_LINUX_X64_SHA256,
            ),
        }
    }
}

#[derive(Debug, Clone)]
pub struct RemoteProbe {
    pub platform: Option<RemotePlatform>,
    pub raw_platform: String,
    pub has_sb: bool,
    pub has_msb: bool,
    pub has_mise: bool,
    pub has_git: bool,
    pub has_gh: bool,
    pub has_curl: bool,
    pub kvm: String,
}

impl RemoteProbe {
    pub fn parse(stdout: &str) -> Self {
        let map: BTreeMap<&str, &str> = stdout
            .lines()
            .filter_map(|line| line.split_once('='))
            .map(|(k, v)| (k.trim(), v.trim()))
            .collect();
        let has = |key: &str| map.get(key).is_some_and(|v| !v.is_empty());
        let os = map.get("os").copied().unwrap_or("");
        let arch = map.get("arch").copied().unwrap_or("");
        let platform = RemotePlatform::parse(os, arch);
        let raw_platform = if let Some(p) = platform {
            p.label().to_string()
        } else if !os.is_empty() && !arch.is_empty() {
            format!("{}/{arch}", os.to_lowercase())
        } else {
            "-".to_string()
        };
        Self {
            platform,
            raw_platform,
            has_sb: has("sb"),
            has_msb: has("msb"),
            has_mise: has("mise"),
            has_git: has("git"),
            has_gh: has("gh"),
            has_curl: has("curl"),
            kvm: map.get("kvm").copied().unwrap_or("na").to_string(),
        }
    }
}

pub fn local_platform_label() -> String {
    let os = match std::env::consts::OS {
        "macos" => "darwin",
        other => other,
    };
    let arch = match std::env::consts::ARCH {
        "aarch64" => "arm64",
        other => other,
    };
    format!("{os}/{arch}")
}

#[derive(Debug, Clone)]
pub struct BootstrapPlan {
    pub platform: RemotePlatform,
    pub install_mise: bool,
    pub mise_tools: Vec<(&'static str, String)>,
}

impl BootstrapPlan {
    pub fn from_probe(probe: &RemoteProbe) -> Option<Self> {
        let platform = probe.platform?;
        if probe.has_sb && probe.has_msb {
            return None;
        }
        let mut mise_tools = Vec::new();
        if !probe.has_sb {
            mise_tools.push(("sb", format!("github:shelken/agent-sandbox@{SB_VERSION}")));
        }
        if !probe.has_msb {
            mise_tools.push(("msb", "microsandbox".to_string()));
        }
        if !probe.has_gh {
            mise_tools.push(("gh", "gh".to_string()));
        }
        Some(Self {
            platform,
            install_mise: !probe.has_mise,
            mise_tools,
        })
    }

    pub fn missing_names(&self) -> Vec<String> {
        let mut names = Vec::new();
        if self.install_mise {
            names.push("mise".to_string());
        }
        names.extend(self.mise_tools.iter().map(|(name, _)| (*name).to_string()));
        names
    }

    pub fn build_script(&self) -> String {
        let mut lines = vec!["set -eu".to_string(), REMOTE_PATH_EXPORT.to_string()];
        if self.install_mise {
            let (ver, asset, sha) = self.platform.mise_release();
            let url =
                format!("https://github.com/jdx/mise/releases/download/{ver}/mise-{ver}-{asset}");
            lines.push(format!(
                r#"tmp="$(mktemp "${{TMPDIR:-/tmp}}/sb-mise.XXXXXX")"
trap 'rm -f "$tmp"' EXIT
curl -fsSL -o "$tmp" '{url}'
if command -v sha256sum >/dev/null 2>&1; then
  printf '%s  %s\n' '{sha}' "$tmp" | sha256sum -c -
elif command -v shasum >/dev/null 2>&1; then
  printf '%s  %s\n' '{sha}' "$tmp" | shasum -a 256 -c -
else
  echo "缺少 sha256sum/shasum，无法校验 mise 哈希" >&2
  exit 1
fi
mkdir -p "$HOME/.local/bin"
cp "$tmp" "$HOME/.local/bin/mise"
chmod 755 "$HOME/.local/bin/mise"
rm -f "$tmp"
trap - EXIT"#
            ));
        }
        if !self.mise_tools.is_empty() {
            let specs: Vec<&str> = self.mise_tools.iter().map(|(_, s)| s.as_str()).collect();
            lines.push(format!(
                "MISE_MINIMUM_RELEASE_AGE=0 mise use -g {}",
                specs.join(" ")
            ));
            lines.push("mise reshim".to_string());
        }
        lines.join("\n")
    }
}

pub fn classify_probe(node: &str, probe: &RemoteProbe) -> Option<NodeStatus> {
    let platform_label = probe.raw_platform.clone();
    let Some(platform) = probe.platform else {
        return Some(NodeStatus::unhealthy(
            node,
            Some(platform_label.clone()),
            format!(
                "不支持的平台: {platform_label}（支持 darwin/arm64、linux/arm64、linux/x86_64）"
            ),
            None,
        ));
    };

    if platform != RemotePlatform::DarwinArm64 {
        match probe.kvm.as_str() {
            "missing" => {
                return Some(NodeStatus::unhealthy(
                    node,
                    Some(platform_label),
                    "Linux 宿主机缺少 /dev/kvm".to_string(),
                    Some("请开启硬件虚拟化并加载 kvm 内核模块".to_string()),
                ));
            }
            "no_perm" => {
                return Some(NodeStatus::unhealthy(
                    node,
                    Some(platform_label),
                    "当前用户无 /dev/kvm 读写权限".to_string(),
                    Some("将当前用户加入 kvm 组并重新登录 SSH".to_string()),
                ));
            }
            _ => {}
        }
    }

    if !probe.has_git {
        return Some(NodeStatus::unhealthy(
            node,
            Some(platform_label),
            "远端缺少 git".to_string(),
            Some("请通过远端系统包管理器安装 git".to_string()),
        ));
    }

    if let Some(plan) = BootstrapPlan::from_probe(probe) {
        if plan.install_mise && !probe.has_curl {
            return Some(NodeStatus::unhealthy(
                node,
                Some(platform_label),
                "远端缺少 mise 且缺少 curl".to_string(),
                Some("请通过远端系统包管理器安装 curl 或 mise".to_string()),
            ));
        }
        let missing = plan.missing_names();
        let detail = format!("缺少 {}", missing.join("、"));
        return Some(NodeStatus::not_deployed(
            node,
            platform_label,
            missing,
            detail,
        ));
    }

    None
}

pub fn probe_remote_node(node: &str, tracer: &Tracer) -> (NodeStatus, Option<RemoteProbe>) {
    let script = format!("{REMOTE_PATH_EXPORT}\n{REMOTE_PROBE_BODY}");
    let output = match tracer.span("probe", node, || {
        run_remote_shell(node, &script, None, PROBE_SSH_OPTIONS)
    }) {
        Ok(out) if out.status.success() => out,
        Ok(out) => return (NodeStatus::unreachable(node, output_detail(&out)), None),
        Err(err) => return (NodeStatus::unreachable(node, err.to_string()), None),
    };

    let probe = RemoteProbe::parse(&String::from_utf8_lossy(&output.stdout));
    if let Some(status) = classify_probe(node, &probe) {
        tracer.event(
            "probe.state",
            &format!("{node}={} ({})", status.state, probe.raw_platform),
        );
        return (status, Some(probe));
    }

    let status_out = match tracer.span("node.status", node, || {
        run_remote_sb(node, ["_node", "status"], None, PROBE_SSH_OPTIONS)
    }) {
        Ok(out) if out.status.success() => out,
        Ok(out) => {
            return (
                NodeStatus::unhealthy(
                    node,
                    Some(probe.raw_platform.clone()),
                    format!("远端 sb 运行异常: {}", output_detail(&out)),
                    Some(format!("ssh {node} 'sb doctor'")),
                ),
                Some(probe),
            );
        }
        Err(err) => {
            return (
                NodeStatus::unhealthy(
                    node,
                    Some(probe.raw_platform.clone()),
                    format!("执行远端 sb _node status 失败: {err}"),
                    None,
                ),
                Some(probe),
            );
        }
    };

    match serde_json::from_slice::<NodeStatus>(&status_out.stdout) {
        Ok(mut status) => {
            status.node = node.to_string();
            status.reachable = true;
            status.platform = Some(probe.raw_platform.clone());
            if let Some(vm_error) = status.vm_error.clone().filter(|v| !v.is_empty()) {
                status.state = NodeState::Unhealthy;
                status.error = Some(format!("VM 状态查询异常: {vm_error}"));
                status.fix_hint = Some(format!("ssh {node} 'sb doctor'"));
            } else {
                status.state = NodeState::Ready;
            }
            tracer.event(
                "probe.state",
                &format!("{node}={} ({})", status.state, probe.raw_platform),
            );
            (status, Some(probe))
        }
        Err(err) => (
            NodeStatus::unhealthy(
                node,
                Some(probe.raw_platform.clone()),
                format!("远端 sb _node status 返回无效 JSON: {err}"),
                Some(format!("ssh {node} 'sb --version && sb doctor'")),
            ),
            Some(probe),
        ),
    }
}

pub fn ensure_remote_ready(node: &str, tracer: &Tracer) -> Result<()> {
    let (status, probe) = probe_remote_node(node, tracer);
    match status.state {
        NodeState::Ready => Ok(()),
        NodeState::Unreachable => {
            bail!(
                "节点 {node} 不可达: {}",
                status.error.as_deref().unwrap_or("SSH 连接失败")
            );
        }
        NodeState::Unhealthy => {
            let reason = status.error.as_deref().unwrap_or("运行时异常");
            if let Some(hint) = status.fix_hint {
                bail!("节点 {node} 运行时异常: {reason}\n建议修复: {hint}");
            }
            bail!("节点 {node} 运行时异常: {reason}");
        }
        NodeState::NotDeployed => {
            let plan = probe
                .as_ref()
                .and_then(BootstrapPlan::from_probe)
                .ok_or_else(|| crate::error::SbError::msg(format!("节点 {node} 探活结果不完整")))?;
            bootstrap_remote(node, &plan, tracer)
        }
    }
}

fn bootstrap_remote(node: &str, plan: &BootstrapPlan, tracer: &Tracer) -> Result<()> {
    if !io::stdin().is_terminal() || !io::stderr().is_terminal() {
        bail!(
            "节点 {node} ({}) 尚未部署（缺少 {}），非交互环境无法确认安装；请在终端运行 `sb up --node {node}`",
            plan.platform.label(),
            plan.missing_names().join("、")
        );
    }

    eprintln!(
        "[sb] 节点 {node} ({}) 尚未部署，将安装至用户目录（不使用 sudo）：",
        plan.platform.label()
    );
    if plan.install_mise {
        let (ver, asset, sha) = plan.platform.mise_release();
        eprintln!("  - mise {ver} ({asset}, sha256: {}...)", &sha[..12]);
    }
    for (name, spec) in &plan.mise_tools {
        eprintln!("  - {name} (经 mise: {spec})");
    }
    eprint!("确认在 {node} 上执行以上安装并验收？[y/N] ");
    io::stderr().flush()?;
    let mut answer = String::new();
    io::stdin().read_line(&mut answer)?;
    if !matches!(answer.trim().to_lowercase().as_str(), "y" | "yes") {
        bail!("已取消，未在节点 {node} 安装任何组件");
    }

    let script = plan.build_script();
    let rc = tracer.span("bootstrap.install", node, || {
        run_remote_shell_to_stderr(node, &script, &[])
    })?;
    if rc != 0 {
        bail!("节点 {node} 自动补齐失败 (rc={rc})");
    }

    eprintln!("[sb] 正在节点 {node} 上执行 sb doctor 验收...");
    let doctor_rc = tracer.span("bootstrap.doctor", node, || {
        run_remote_shell_to_stderr(node, &format!("{REMOTE_PATH_EXPORT}; exec sb doctor"), &[])
    })?;
    if doctor_rc != 0 {
        bail!("节点 {node} 安装完成但 sb doctor 验收失败 (rc={doctor_rc})");
    }

    let (after, _) = probe_remote_node(node, tracer);
    if after.state != NodeState::Ready {
        bail!(
            "节点 {node} 补齐后未进入就绪状态: {}",
            after.error.as_deref().unwrap_or("状态异常")
        );
    }
    eprintln!("[sb] 节点 {node} ({}) 已就绪", plan.platform.label());
    Ok(())
}
