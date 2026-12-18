use std::collections::BTreeMap;

use crate::obs::Tracer;
use crate::util::output_detail;

use super::nodes::{NodeState, NodeStatus};
use super::remote::{run_remote_sb, run_remote_script};

pub const PROBE_SCRIPT: &str = include_str!("scripts/probe.sh");
const PROBE_SSH_OPTIONS: &[&str] = &["-o", "ConnectTimeout=5"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Platform {
    DarwinArm64,
    LinuxArm64,
    LinuxX86_64,
}

impl Platform {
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
}

#[derive(Debug, Clone)]
pub struct ProbeReport {
    pub platform: Option<Platform>,
    pub raw_platform: String,
    pub has_sb: bool,
    pub has_msb: bool,
    pub has_mise: bool,
    pub has_git: bool,
    pub has_gh: bool,
    pub has_curl: bool,
    pub kvm: String,
}

impl ProbeReport {
    pub fn parse(stdout: &str) -> Self {
        let map: BTreeMap<&str, &str> = stdout
            .lines()
            .filter_map(|line| line.split_once('='))
            .map(|(k, v)| (k.trim(), v.trim()))
            .collect();
        let has = |key: &str| map.get(key).is_some_and(|v| !v.is_empty());
        let os = map.get("os").copied().unwrap_or("");
        let arch = map.get("arch").copied().unwrap_or("");
        let platform = Platform::parse(os, arch);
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

    pub fn missing_runtime_tools(&self) -> Vec<String> {
        if self.has_sb && self.has_msb {
            return Vec::new();
        }
        let mut missing = Vec::new();
        if !self.has_mise {
            missing.push("mise".to_string());
        }
        if !self.has_sb {
            missing.push("sb".to_string());
        }
        if !self.has_msb {
            missing.push("msb".to_string());
        }
        if !self.has_gh {
            missing.push("gh".to_string());
        }
        missing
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

pub fn classify(node: &str, report: &ProbeReport) -> Option<NodeStatus> {
    let platform_label = report.raw_platform.clone();
    let Some(platform) = report.platform else {
        return Some(NodeStatus::unhealthy(
            node,
            Some(platform_label.clone()),
            format!(
                "不支持的平台: {platform_label}（仅支持 darwin/arm64、linux/arm64、linux/x86_64）"
            ),
        ));
    };

    if platform != Platform::DarwinArm64 {
        match report.kvm.as_str() {
            "missing" => {
                return Some(NodeStatus::unhealthy(
                    node,
                    Some(platform_label),
                    "Linux 宿主机缺少 /dev/kvm（请开启虚拟化并加载 kvm 模块）".to_string(),
                ));
            }
            "no_perm" => {
                return Some(NodeStatus::unhealthy(
                    node,
                    Some(platform_label),
                    "当前用户无 /dev/kvm 读写权限（请加入 kvm 组并重新登录）".to_string(),
                ));
            }
            _ => {}
        }
    }

    if !report.has_git {
        return Some(NodeStatus::unhealthy(
            node,
            Some(platform_label),
            "远端缺少 git（请通过系统包管理器安装）".to_string(),
        ));
    }

    let missing = report.missing_runtime_tools();
    if !missing.is_empty() {
        if !report.has_mise && !report.has_curl {
            return Some(NodeStatus::unhealthy(
                node,
                Some(platform_label),
                "远端缺少 mise 且缺少 curl（请通过系统包管理器安装 curl 或 mise）".to_string(),
            ));
        }
        let reason = format!("缺少 {}", missing.join("、"));
        return Some(NodeStatus::not_deployed(
            node,
            platform_label,
            missing,
            reason,
        ));
    }

    None
}

pub fn probe_remote(node: &str, tracer: &Tracer) -> (NodeStatus, Option<ProbeReport>) {
    let output = match tracer.span("probe", node, || {
        run_remote_script(
            node,
            PROBE_SCRIPT,
            std::iter::empty::<&str>(),
            PROBE_SSH_OPTIONS,
        )
    }) {
        Ok(out) if out.status.success() => out,
        Ok(out) => return (NodeStatus::unreachable(node, output_detail(&out)), None),
        Err(err) => return (NodeStatus::unreachable(node, err.to_string()), None),
    };

    let report = ProbeReport::parse(&String::from_utf8_lossy(&output.stdout));
    if let Some(status) = classify(node, &report) {
        tracer.event(
            "probe.state",
            &format!("{node}={} ({})", status.state, report.raw_platform),
        );
        return (status, Some(report));
    }

    let status_out = match tracer.span("node.status", node, || {
        run_remote_sb(node, ["_node", "status"], None, PROBE_SSH_OPTIONS)
    }) {
        Ok(out) if out.status.success() => out,
        Ok(out) => {
            return (
                NodeStatus::unhealthy(
                    node,
                    Some(report.raw_platform.clone()),
                    format!("远端 sb 运行异常: {}", output_detail(&out)),
                ),
                Some(report),
            );
        }
        Err(err) => {
            return (
                NodeStatus::unhealthy(
                    node,
                    Some(report.raw_platform.clone()),
                    format!("执行远端 sb _node status 失败: {err}"),
                ),
                Some(report),
            );
        }
    };

    match serde_json::from_slice::<NodeStatus>(&status_out.stdout) {
        Ok(mut status) => {
            status.node = node.to_string();
            status.reachable = true;
            status.platform = Some(report.raw_platform.clone());
            if let Some(vm_error) = status.vm_error.clone().filter(|v| !v.is_empty()) {
                status.state = NodeState::Unhealthy;
                status.error = Some(format!("VM 状态查询异常: {vm_error}"));
            } else {
                status.state = NodeState::Ready;
            }
            tracer.event(
                "probe.state",
                &format!("{node}={} ({})", status.state, report.raw_platform),
            );
            (status, Some(report))
        }
        Err(err) => (
            NodeStatus::unhealthy(
                node,
                Some(report.raw_platform.clone()),
                format!("远端 sb _node status 返回无效 JSON: {err}"),
            ),
            Some(report),
        ),
    }
}
