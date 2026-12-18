use std::process::Command;

use serde::{Deserialize, Serialize};

use super::DelegateMode;
use super::nodes::NodeStatus;
use super::remote::{REMOTE_PATH_EXPORT, run_ssh};
use crate::bail;
use crate::error::Result;
use crate::obs::Tracer;
use crate::runtime::msb::Msb;
use crate::util::{output_detail, shell_quote};

const PROTOCOL: u32 = 1;

// 同一段检查也能在尚未安装 sb 的机器上运行。
const HOST_CHECK: &str = r#"set -eu
os=$(uname -s)
arch=$(uname -m)
kvm=ok
if [ "$os" = Linux ]; then
    if [ ! -e /dev/kvm ]; then kvm=missing
    elif [ ! -r /dev/kvm ] || [ ! -w /dev/kvm ]; then kvm=denied
    fi
fi
printf 'sb-host %s %s %s' "$os" "$arch" "$kvm"
for tool in git msb gh; do
    if ! command -v "$tool" >/dev/null 2>&1; then printf ' %s' "$tool"; fi
done
printf '\n'
"#;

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
            return Self::from_host(node, &String::from_utf8_lossy(response), None);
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
            missing_tools: Vec::new(),
            vm: None,
            vm_error: None,
            delegate: None,
            disk: None,
        }
    }

    fn from_host(node: &str, facts: &str, msb: Option<&Msb>) -> Result<Self> {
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
        let mut tools = Vec::new();
        if msb.is_none() {
            tools.push("sb".to_string());
        }
        if missing.contains(&"msb") && !msb.is_some_and(|runtime| runtime.bin().is_ok()) {
            tools.push("msb".to_string());
        }
        let (state, error) = match *kvm {
            "missing" => (
                NodeState::Unhealthy,
                Some("缺少 /dev/kvm，请开启虚拟化".into()),
            ),
            "denied" => (
                NodeState::Unhealthy,
                Some("当前用户无 /dev/kvm 读写权限".into()),
            ),
            "ok" if missing.contains(&"git") => (NodeState::Unhealthy, Some("请安装 Git".into())),
            "ok" if !tools.is_empty() => (
                NodeState::NotDeployed,
                Some(format!("请在节点安装 {}", tools.join("、"))),
            ),
            "ok" => (NodeState::Ready, None),
            _ => bail!("无效的 KVM 探活结果"),
        };
        if missing.contains(&"git") {
            tools.insert(0, "git".into());
        }
        if missing.contains(&"gh") {
            tools.push("gh".into());
        }
        Ok(Self {
            node: node.to_string(),
            reachable: true,
            state,
            platform: Some(platform.into()),
            protocol: msb.map(|_| PROTOCOL),
            missing_tools: tools,
            error,
            vm: None,
            vm_error: None,
            delegate: None,
            disk: None,
        })
    }
}

pub(super) fn local(node: &str, msb: &Msb) -> Result<NodeStatus> {
    let output = Command::new("/bin/sh").args(["-c", HOST_CHECK]).output()?;
    if !output.status.success() {
        bail!("检查宿主环境失败: {}", output_detail(&output));
    }
    NodeStatus::from_host(node, &String::from_utf8_lossy(&output.stdout), Some(msb))
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Purpose {
    Overview,
    Up,
    Dispatch(DelegateMode),
}

pub(super) fn remote(node: &str, purpose: Purpose, tracer: &Tracer) -> NodeStatus {
    let mut script = String::from(REMOTE_PATH_EXPORT);
    if purpose != Purpose::Overview {
        script.push_str(
            r#"
if command -v msb >/dev/null && ! msb inspect --help >/dev/null; then
    echo "已有 msb 不支持 inspect，请通过原安装方式升级" >&2
    exit 1
fi
"#,
        );
    }
    if purpose == Purpose::Dispatch(DelegateMode::Pr) {
        script.push_str(
            r#"
if command -v gh >/dev/null && ! gh pr create --help >/dev/null; then
    echo "已有 gh 不支持 pr create，请通过原安装方式升级" >&2
    exit 1
fi
"#,
        );
    }
    let args = if purpose == Purpose::Overview {
        ""
    } else {
        "--brief"
    };
    script.push_str(&format!(
        "\nif command -v sb >/dev/null 2>&1; then exec sb _node probe {args}; fi;\n{HOST_CHECK}"
    ));
    let command = format!("sh -c {}", shell_quote(&script));
    let result = tracer.span("node.probe", node, || {
        run_ssh(node, &command, None, &["-o", "ConnectTimeout=5"])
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
            format!(
                "远端探活失败，请检查 sb 版本与配置: {}",
                output_detail(&output)
            ),
        );
    }
    let status = NodeStatus::from_probe(node, &output.stdout).unwrap_or_else(|err| {
        NodeStatus::failed(node, NodeState::Unhealthy, format!("无效的探活响应: {err}"))
    });
    tracer.event("node.state", status.state.as_str());
    status
}
