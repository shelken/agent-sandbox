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

pub const MISE_VERSION: &str = "v2026.12.10";
pub const MISE_SHA256_DARWIN_ARM64: &str =
    "381a5f05f3ad9c93f36a7c89fd9cbfdb30842b9522ac90c9133552afe3b2390b";
pub const MISE_SHA256_LINUX_ARM64: &str =
    "082f139671d9595461e7c26f2847b076c55b58823d539265da9aaa85a4e962ad";
pub const MISE_SHA256_LINUX_X64: &str =
    "c8e14b5921c56735417a9d9b5e54f18d829f26905a142d3584a7dace80b21b98";

pub const SB_VERSION: &str = env!("CARGO_PKG_VERSION");
pub const MSB_VERSION: &str = "0.8.5";
pub const GH_VERSION: &str = "2.108.0";

const PROBE_SSH_OPTIONS: &[&str] = &["-o", "ConnectTimeout=5"];

const REMOTE_PROBE_BODY: &str = r#"
printf 'os=%s\n' "$(uname -s 2>/dev/null || echo unknown)"
printf 'arch=%s\n' "$(uname -m 2>/dev/null || echo unknown)"
printf 'sb=%s\n' "$(command -v sb 2>/dev/null || true)"
printf 'msb=%s\n' "$(command -v msb 2>/dev/null || true)"
printf 'mise=%s\n' "$(command -v mise 2>/dev/null || true)"
printf 'git=%s\n' "$(command -v git 2>/dev/null || true)"
printf 'gh=%s\n' "$(command -v gh 2>/dev/null || true)"
printf 'curl=%s\n' "$(command -v curl 2>/dev/null || true)"
if [ "$(uname -s 2>/dev/null)" = "Linux" ]; then
  if [ -e /dev/kvm ]; then
    if [ -r /dev/kvm ] && [ -w /dev/kvm ]; then
      printf 'kvm=ok\n'
    else
      printf 'kvm=no_perm\n'
    fi
  else
    printf 'kvm=missing\n'
  fi
else
  printf 'kvm=na\n'
fi
if command -v sb >/dev/null 2>&1; then
  printf 'sb_ver=%s\n' "$(sb --version 2>/dev/null | head -n 1 || true)"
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

    pub fn mise_asset(self) -> (&'static str, &'static str) {
        match self {
            Self::DarwinArm64 => ("macos-arm64", MISE_SHA256_DARWIN_ARM64),
            Self::LinuxArm64 => ("linux-arm64-musl", MISE_SHA256_LINUX_ARM64),
            Self::LinuxX86_64 => ("linux-x64-musl", MISE_SHA256_LINUX_X64),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KvmState {
    Ok,
    NoPerm,
    Missing,
    NotApplicable,
}

#[derive(Debug, Clone)]
pub struct RemoteProbe {
    pub os: String,
    pub arch: String,
    pub platform: Option<RemotePlatform>,
    pub has_sb: bool,
    pub has_msb: bool,
    pub has_mise: bool,
    pub has_git: bool,
    pub has_gh: bool,
    pub has_curl: bool,
    pub kvm: KvmState,
    pub sb_version: String,
}

impl RemoteProbe {
    pub fn parse(stdout: &str) -> Self {
        let mut map = BTreeMap::new();
        for line in stdout.lines() {
            if let Some((key, value)) = line.split_once('=') {
                map.insert(key.trim().to_string(), value.trim().to_string());
            }
        }
        let get = |key: &str| map.get(key).cloned().unwrap_or_default();
        let os = get("os");
        let arch = get("arch");
        let platform = RemotePlatform::parse(&os, &arch);
        let kvm = match get("kvm").as_str() {
            "ok" => KvmState::Ok,
            "no_perm" => KvmState::NoPerm,
            "missing" => KvmState::Missing,
            _ => KvmState::NotApplicable,
        };
        Self {
            os,
            arch,
            platform,
            has_sb: !get("sb").is_empty(),
            has_msb: !get("msb").is_empty(),
            has_mise: !get("mise").is_empty(),
            has_git: !get("git").is_empty(),
            has_gh: !get("gh").is_empty(),
            has_curl: !get("curl").is_empty(),
            kvm,
            sb_version: get("sb_ver"),
        }
    }

    pub fn platform_display(&self) -> String {
        if let Some(platform) = self.platform {
            platform.label().to_string()
        } else if !self.os.is_empty() && !self.arch.is_empty() {
            format!("{}/{}", self.os.to_lowercase(), self.arch)
        } else {
            "-".to_string()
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

pub fn probe_script() -> String {
    format!("{REMOTE_PATH_EXPORT}\n{REMOTE_PROBE_BODY}")
}

#[derive(Debug, Clone)]
pub struct BootstrapPlan {
    pub platform: RemotePlatform,
    pub install_mise: bool,
    pub install_sb: bool,
    pub install_msb: bool,
    pub install_gh: bool,
}

impl BootstrapPlan {
    pub fn from_probe(probe: &RemoteProbe) -> Option<Self> {
        let platform = probe.platform?;
        let install_sb = !probe.has_sb;
        let install_msb = !probe.has_msb;
        if !install_sb && !install_msb {
            return None;
        }
        Some(Self {
            platform,
            install_mise: !probe.has_mise,
            install_sb,
            install_msb,
            install_gh: !probe.has_gh,
        })
    }

    pub fn missing_names(&self) -> Vec<String> {
        let mut names = Vec::new();
        if self.install_mise {
            names.push("mise".to_string());
        }
        if self.install_sb {
            names.push("sb".to_string());
        }
        if self.install_msb {
            names.push("msb".to_string());
        }
        if self.install_gh {
            names.push("gh".to_string());
        }
        names
    }

    pub fn summary_lines(&self) -> Vec<String> {
        let mut lines = Vec::new();
        if self.install_mise {
            let (asset, sha) = self.platform.mise_asset();
            lines.push(format!(
                "mise {MISE_VERSION} ({asset}, sha256: {}...)",
                &sha[..12]
            ));
        }
        if self.install_sb {
            lines.push(format!("sb {SB_VERSION} (经 mise)"));
        }
        if self.install_msb {
            lines.push(format!("microsandbox {MSB_VERSION} (经 mise)"));
        }
        if self.install_gh {
            lines.push(format!("gh {GH_VERSION} (经 mise，PR 模式所需)"));
        }
        lines
    }

    pub fn build_script(&self) -> String {
        let mut lines = vec!["set -eu".to_string(), REMOTE_PATH_EXPORT.to_string()];
        if self.install_mise {
            let (asset, sha) = self.platform.mise_asset();
            let url = format!(
                "https://github.com/jdx/mise/releases/download/{MISE_VERSION}/mise-{MISE_VERSION}-{asset}"
            );
            lines.push(format!(
                r#"tmp_mise="$(mktemp "${{TMPDIR:-/tmp}}/sb-mise.XXXXXX")"
trap 'rm -f "$tmp_mise"' EXIT
curl -fsSL -o "$tmp_mise" '{url}'
if command -v sha256sum >/dev/null 2>&1; then
  printf '%s  %s\n' '{sha}' "$tmp_mise" | sha256sum -c -
elif command -v shasum >/dev/null 2>&1; then
  printf '%s  %s\n' '{sha}' "$tmp_mise" | shasum -a 256 -c -
else
  echo "缺少 sha256sum 与 shasum，无法校验 mise 哈希" >&2
  exit 1
fi
mkdir -p "$HOME/.local/bin"
cp "$tmp_mise" "$HOME/.local/bin/mise"
chmod 755 "$HOME/.local/bin/mise"
rm -f "$tmp_mise"
trap - EXIT"#
            ));
        }
        let mut mise_specs = Vec::new();
        if self.install_sb {
            mise_specs.push(format!("github:shelken/agent-sandbox@{SB_VERSION}"));
        }
        if self.install_msb {
            mise_specs.push(format!("microsandbox@{MSB_VERSION}"));
        }
        if self.install_gh {
            mise_specs.push(format!("gh@{GH_VERSION}"));
        }
        if !mise_specs.is_empty() {
            lines.push(format!(
                "MISE_MINIMUM_RELEASE_AGE=0 mise use -g {}",
                mise_specs.join(" ")
            ));
            lines.push("mise reshim".to_string());
        }
        lines.join("\n")
    }
}

pub fn classify_probe(node: &str, probe: &RemoteProbe) -> Option<NodeStatus> {
    let platform_label = probe.platform_display();
    let Some(platform) = probe.platform else {
        return Some(NodeStatus::unhealthy(
            node,
            Some(platform_label.clone()),
            format!(
                "不支持的远端平台: {platform_label}（仅支持 darwin/arm64、linux/arm64、linux/x86_64）"
            ),
            None,
        ));
    };

    if platform != RemotePlatform::DarwinArm64 {
        match probe.kvm {
            KvmState::Missing => {
                return Some(NodeStatus::unhealthy(
                    node,
                    Some(platform_label),
                    "远端 Linux 宿主机缺少 /dev/kvm（未启用硬件虚拟化或未加载 kvm 模块）"
                        .to_string(),
                    Some("确认 BIOS/虚拟化已开启并加载 kvm 内核模块".to_string()),
                ));
            }
            KvmState::NoPerm => {
                return Some(NodeStatus::unhealthy(
                    node,
                    Some(platform_label),
                    "当前用户无 /dev/kvm 读写权限".to_string(),
                    Some("sudo usermod -aG kvm \"$USER\" && 重新登录 SSH".to_string()),
                ));
            }
            KvmState::Ok | KvmState::NotApplicable => {}
        }
    }

    if !probe.has_git {
        let hint = match platform {
            RemotePlatform::DarwinArm64 => "xcode-select --install",
            RemotePlatform::LinuxArm64 | RemotePlatform::LinuxX86_64 => {
                "sudo apt-get update && sudo apt-get install -y git"
            }
        };
        return Some(NodeStatus::unhealthy(
            node,
            Some(platform_label),
            "远端缺少 git".to_string(),
            Some(hint.to_string()),
        ));
    }

    if let Some(plan) = BootstrapPlan::from_probe(probe) {
        if plan.install_mise && !probe.has_curl {
            return Some(NodeStatus::unhealthy(
                node,
                Some(platform_label),
                "远端缺少 mise 且缺少 curl，无法自动下载 mise".to_string(),
                Some("sudo apt-get update && sudo apt-get install -y curl".to_string()),
            ));
        }
        let missing = plan.missing_names();
        return Some(NodeStatus::not_deployed(
            node,
            platform_label,
            missing,
            format!("缺少 {}", plan.missing_names().join("、")),
        ));
    }

    None
}

pub fn probe_remote_node(node: &str, tracer: &Tracer) -> (NodeStatus, Option<RemoteProbe>) {
    let probe_output = tracer.span("probe", node, || {
        run_remote_shell(node, &probe_script(), None, PROBE_SSH_OPTIONS)
    });
    let output = match probe_output {
        Ok(output) => output,
        Err(error) => return (NodeStatus::unreachable(node, error.to_string()), None),
    };
    if !output.status.success() {
        return (NodeStatus::unreachable(node, output_detail(&output)), None);
    }

    let probe = RemoteProbe::parse(&String::from_utf8_lossy(&output.stdout));
    if let Some(status) = classify_probe(node, &probe) {
        tracer.event(
            "probe.state",
            &format!("{node}={} ({})", status.state, probe.platform_display()),
        );
        return (status, Some(probe));
    }

    let status_output = tracer.span("node.status", node, || {
        run_remote_sb(node, ["_node", "status"], None, PROBE_SSH_OPTIONS)
    });
    let status_output = match status_output {
        Ok(output) => output,
        Err(error) => {
            return (
                NodeStatus::unhealthy(
                    node,
                    Some(probe.platform_display()),
                    format!("执行远端 sb _node status 失败: {error}"),
                    None,
                ),
                Some(probe),
            );
        }
    };
    if !status_output.status.success() {
        return (
            NodeStatus::unhealthy(
                node,
                Some(probe.platform_display()),
                format!("远端 sb 运行异常: {}", output_detail(&status_output)),
                Some(format!("ssh {node} 'sb doctor'")),
            ),
            Some(probe),
        );
    }
    match serde_json::from_slice::<NodeStatus>(&status_output.stdout) {
        Ok(mut status) => {
            status.node = node.to_string();
            status.reachable = true;
            status.platform = Some(probe.platform_display());
            if let Some(vm_error) = status.vm_error.clone().filter(|value| !value.is_empty()) {
                status.state = NodeState::Unhealthy;
                status.detail = Some(format!("VM 状态查询异常: {vm_error}"));
                status.fix_hint = Some(format!("ssh {node} 'sb doctor'"));
            } else {
                status.state = NodeState::Ready;
            }
            tracer.event(
                "probe.state",
                &format!("{node}={} ({})", status.state, probe.platform_display()),
            );
            (status, Some(probe))
        }
        Err(error) => (
            NodeStatus::unhealthy(
                node,
                Some(probe.platform_display()),
                format!("远端 sb _node status 返回无效 JSON: {error}"),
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
            let reason = status.error.unwrap_or_else(|| "SSH 连接失败".to_string());
            bail!("节点 {node} 不可达: {reason}");
        }
        NodeState::Unhealthy => {
            let reason = status
                .detail
                .or(status.error)
                .unwrap_or_else(|| "运行时异常".to_string());
            if let Some(hint) = status.fix_hint {
                bail!("节点 {node} 运行时异常: {reason}\n建议修复: {hint}");
            }
            bail!("节点 {node} 运行时异常: {reason}");
        }
        NodeState::NotDeployed => {
            let Some(probe) = probe else {
                bail!("节点 {node} 探活结果不完整");
            };
            let Some(plan) = BootstrapPlan::from_probe(&probe) else {
                bail!("节点 {node} 无法生成自动补齐计划");
            };
            bootstrap_remote(node, &plan, tracer)
        }
    }
}

fn bootstrap_remote(node: &str, plan: &BootstrapPlan, tracer: &Tracer) -> Result<()> {
    let missing_summary = plan.summary_lines();
    if !io::stdin().is_terminal() || !io::stderr().is_terminal() {
        bail!(
            "节点 {node} ({}) 尚未部署（缺少 {}），非交互环境无法确认安装；请在终端运行 `sb up --node {node}` 完成补齐",
            plan.platform.label(),
            plan.missing_names().join("、")
        );
    }

    eprintln!(
        "[sb] 节点 {node} ({}) 尚未部署，将安装以下组件（用户目录，不使用 sudo）：",
        plan.platform.label()
    );
    for line in &missing_summary {
        eprintln!("  - {line}");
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
        let reason = after
            .detail
            .or(after.error)
            .unwrap_or_else(|| format!("状态仍为 {}", after.state));
        bail!("节点 {node} 补齐后未进入就绪状态: {reason}");
    }
    eprintln!("[sb] 节点 {node} ({}) 已就绪", plan.platform.label());
    Ok(())
}
