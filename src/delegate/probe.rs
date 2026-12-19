use std::path::Path;

use serde::{Deserialize, Serialize};

use super::DelegateMode;
use super::nodes::NodeStatus;
use super::remote::run_remote_sb;
use crate::bail;
use crate::error::Result;
use crate::obs::Tracer;
use crate::runtime::msb::Msb;
use crate::runtime::tools;
use crate::util::{find_in_path, output_detail};

const PROTOCOL: u32 = 1;

pub(super) fn platform() -> String {
    let os = match std::env::consts::OS {
        "macos" => "darwin",
        os => os,
    };
    let arch = match std::env::consts::ARCH {
        "aarch64" => "arm64",
        arch => arch,
    };
    format!("{os}/{arch}")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NodeState {
    Unreachable,
    NotDeployed,
    Unhealthy,
    Ready,
}

impl NodeState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Unreachable => "unreachable",
            Self::NotDeployed => "not_deployed",
            Self::Unhealthy => "unhealthy",
            Self::Ready => "ready",
        }
    }
}

impl NodeStatus {
    pub fn from_probe(node: &str, response: &[u8]) -> Result<Self> {
        if response.starts_with(b"sb-host ") {
            return Self::from_host(node, &String::from_utf8_lossy(response));
        }
        let mut status: Self = serde_json::from_slice(response)?;
        status.node = node.into();
        if matches!(status.state, NodeState::Ready | NodeState::NotDeployed)
            && status.protocol != Some(PROTOCOL)
        {
            status.state = NodeState::Unhealthy;
            status.error = Some("派发协议不兼容，请升级远端 sb".into());
        }
        Ok(status)
    }

    pub fn require_mode(&self, mode: DelegateMode) -> Result<()> {
        if self.state != NodeState::Ready {
            bail!(
                "节点 {} {}: {}",
                self.node,
                self.state.as_str(),
                self.error.as_deref().unwrap_or("无法接单")
            );
        }
        if mode == DelegateMode::Pr
            && let Some(error) = &self.gh_error
        {
            bail!("节点 {}: {error}", self.node);
        }
        if mode == DelegateMode::Pr && self.missing_tools.iter().any(|tool| tool == "gh") {
            bail!(
                "节点 {} 缺少 gh，请安装 GitHub CLI 后再派发 PR 任务",
                self.node
            );
        }
        Ok(())
    }

    fn failed(node: &str, state: NodeState, error: String) -> Self {
        Self {
            node: node.to_string(),
            state,
            reachable: state != NodeState::Unreachable,
            error: Some(error),
            platform: None,
            protocol: None,
            snapshot: None,
            missing_tools: Vec::new(),
            gh_error: None,
            vm: None,
            vm_error: None,
            delegate: None,
            disk: None,
        }
    }

    fn from_host(node: &str, facts: &str) -> Result<Self> {
        let fields: Vec<_> = facts.split_whitespace().collect();
        let ["sb-host", os, arch, kvm, missing @ ..] = fields.as_slice() else {
            bail!("节点探活结果不完整");
        };
        let platform = match (*os, *arch) {
            ("Darwin", "arm64" | "aarch64") => "darwin/arm64",
            ("Linux", "arm64" | "aarch64") => "linux/arm64",
            ("Linux", "x86_64" | "amd64") => "linux/x86_64",
            _ => {
                let name = format!("{os}/{arch}");
                let mut status =
                    Self::failed(node, NodeState::Unhealthy, format!("不支持的平台: {name}"));
                status.platform = Some(name);
                return Ok(status);
            }
        };
        let mut tools = vec!["sb".to_owned()];
        tools.extend(missing.iter().map(|s| s.to_string()));
        Self::host_status(node, platform, kvm, tools, None)
    }

    fn host_status(
        node: &str,
        platform: &str,
        kvm: &str,
        tools: Vec<String>,
        protocol: Option<u32>,
    ) -> Result<Self> {
        let missing = |name: &str| tools.iter().any(|t| t == name);
        let (state, error) = match kvm {
            "missing" => (
                NodeState::Unhealthy,
                Some("缺少 /dev/kvm，请开启虚拟化".into()),
            ),
            "denied" => (
                NodeState::Unhealthy,
                Some("当前用户无 /dev/kvm 读写权限".into()),
            ),
            "ok" if missing("git") => (NodeState::Unhealthy, Some("请安装 Git".into())),
            "ok" if missing("sb") || missing("msb") => (
                NodeState::NotDeployed,
                Some(format!(
                    "请在节点安装 {}",
                    tools
                        .iter()
                        .filter(|t| *t != "gh")
                        .cloned()
                        .collect::<Vec<_>>()
                        .join("、")
                )),
            ),
            "ok" => (NodeState::Ready, None),
            _ => bail!("无效的 KVM 探活结果"),
        };
        Ok(Self {
            node: node.to_string(),
            reachable: true,
            state,
            platform: Some(platform.into()),
            protocol,
            snapshot: None,
            missing_tools: tools,
            gh_error: None,
            error,
            vm: None,
            vm_error: None,
            delegate: None,
            disk: None,
        })
    }
}

pub(super) fn local(node: &str, msb: &Msb, brief: bool) -> Result<NodeStatus> {
    let kvm = Path::new("/dev/kvm");
    let access = if !cfg!(target_os = "linux") {
        "ok"
    } else if !kvm.exists() {
        "missing"
    } else if std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(kvm)
        .is_err()
    {
        "denied"
    } else {
        "ok"
    };
    let mut missing = Vec::new();
    if find_in_path("git").is_none() {
        missing.push("git".into());
    }
    match msb.bin() {
        Err(_) => missing.push("msb".into()),
        Ok(path) if brief => tools::check("msb", path)?,
        Ok(_) => {}
    }
    let gh = tools::find("gh");
    if gh.is_none() {
        missing.push("gh".into());
    }
    let mut status = NodeStatus::host_status(node, &platform(), access, missing, Some(PROTOCOL))?;
    if brief
        && let Some(path) = gh
        && let Err(err) = tools::check("gh", &path)
    {
        status.gh_error = Some(err.to_string());
    }
    Ok(status)
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Purpose {
    Overview,
    Up,
    Dispatch(DelegateMode),
}

pub(super) fn remote(node: &str, purpose: Purpose, tracer: &Tracer) -> NodeStatus {
    let mut args = vec!["_node", "probe"];
    if purpose != Purpose::Overview {
        args.push("--brief");
    }
    let result = tracer.span("node.probe", node, || {
        run_remote_sb(node, args, None, &["-o", "ConnectTimeout=5"])
    });
    let output = match result {
        Err(err) => return NodeStatus::failed(node, NodeState::Unreachable, err.to_string()),
        Ok(out) => out,
    };
    if output.status.code() == Some(255) {
        return NodeStatus::failed(node, NodeState::Unreachable, output_detail(&output));
    }
    if !output.status.success() {
        return NodeStatus::failed(
            node,
            NodeState::Unhealthy,
            format!("远端探活失败: {}", output_detail(&output)),
        );
    }
    let status = NodeStatus::from_probe(node, &output.stdout).unwrap_or_else(|err| {
        NodeStatus::failed(node, NodeState::Unhealthy, format!("无效的探活响应: {err}"))
    });
    tracer.event("node.state", status.state.as_str());
    status
}
