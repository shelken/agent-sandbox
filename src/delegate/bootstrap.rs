use std::collections::BTreeMap;
use std::fs;
use std::io::{self, IsTerminal, Write};
use std::path::PathBuf;

use serde::Deserialize;

use super::DelegateMode;
use super::nodes::{NodeState, NodeStatus};
use super::probe::{self, Purpose};
use super::remote::{REMOTE_PATH_EXPORT, run_remote_sb, run_ssh};
use crate::bail;
use crate::error::{Result, SbError};
use crate::obs::Tracer;
use crate::util::{output_detail, sha256_hex, shell_quote};

const VERSION: &str = env!("CARGO_PKG_VERSION");
const INSTALL: &str = include_str!("bootstrap.sh");

fn is_release() -> bool {
    option_env!("SB_RELEASE_TAG") == Some(concat!("v", env!("CARGO_PKG_VERSION")))
}

#[derive(Deserialize)]
struct Platform {
    mise: Asset,
    msb: Asset,
    gh: Asset,
}

#[derive(Deserialize)]
struct Asset {
    repo: String,
    tag: String,
    asset: String,
    sha256: String,
}

impl Asset {
    fn url(&self) -> String {
        let name = self
            .asset
            .replace("{version}", self.tag.trim_start_matches('v'));
        format!(
            "https://github.com/{}/releases/download/{}/{name}",
            self.repo, self.tag
        )
    }
}

fn platform_pins(platform: &str) -> Result<Platform> {
    let mut pins: BTreeMap<String, Platform> = toml::from_str(include_str!("../../bootstrap.toml"))
        .map_err(|err| SbError::msg(format!("工具清单解析失败: {err}")))?;
    pins.remove(platform)
        .ok_or_else(|| SbError::msg(format!("没有适用于 {platform} 的工具清单")))
}

fn ci_archive(name: &str) -> Result<(Vec<u8>, String)> {
    let Some(dir) = std::env::var_os("SB_BOOTSTRAP_DIR") else {
        bail!(
            "开发构建需要 CI 产物，请将 SB_BOOTSTRAP_DIR 指向包含 {name} 和 {name}.sha256 的目录"
        );
    };
    let dir = PathBuf::from(dir);
    let archive = fs::read(dir.join(name))?;
    let checksum = fs::read_to_string(dir.join(format!("{name}.sha256")))?;
    let digest = sha256_hex(&archive);
    if !checksum.split_whitespace().eq([digest.as_str(), name]) {
        bail!("CI 产物 {name} 的 SHA-256 校验失败");
    }
    Ok((archive, digest))
}

fn confirm(node: &str, platform: &str, tools: &[(&str, Asset)]) -> Result<()> {
    eprintln!("[sb] 节点 {node} ({platform}) 将在用户目录补齐以下工具：");
    for (tool, asset) in tools {
        let note = match *tool {
            "mise" => "（仅在缺失时）",
            "sb" if !is_release() => "（本地 CI 产物）",
            _ => "",
        };
        eprintln!("  {tool} {}{note}", asset.tag);
    }
    eprint!("确认安装并运行 sb doctor？[y/N] ");
    io::stderr().flush()?;
    let mut answer = String::new();
    io::stdin().read_line(&mut answer)?;
    if !matches!(answer.trim().to_ascii_lowercase().as_str(), "y" | "yes") {
        bail!("已取消，未在节点 {node} 安装任何工具");
    }
    Ok(())
}

fn install(status: &NodeStatus, include_gh: bool) -> Result<()> {
    let node = &status.node;
    if !io::stdin().is_terminal() || !io::stderr().is_terminal() {
        if include_gh {
            bail!(
                "节点 {node} 缺少 PR 工具，非交互环境不会安装。请在终端用位置参数传入任务，重新派发以确认安装 gh"
            );
        }
        bail!("节点 {node} 缺少工具，非交互环境不会安装。请在终端运行 sb up --node {node}");
    }
    let platform = status
        .platform
        .as_deref()
        .ok_or_else(|| SbError::msg("缺少节点平台信息"))?;
    let pins = platform_pins(platform)?;
    let mut tools = vec![("mise", pins.mise)];
    let missing = |tool: &str| status.missing_tools.iter().any(|name| name == tool);
    if missing("sb") {
        tools.push((
            "sb",
            Asset {
                repo: "shelken/agent-sandbox".into(),
                tag: format!("v{VERSION}"),
                asset: format!("sb-{}.tar.gz", platform.replace('/', "-")),
                sha256: String::new(),
            },
        ));
    }
    if missing("msb") {
        tools.push(("msb", pins.msb));
    }
    if include_gh {
        tools.push(("gh", pins.gh));
    }

    let script = format!("{REMOTE_PATH_EXPORT}\n{INSTALL}");
    let mut command = format!("sh -c {} sb-bootstrap", shell_quote(&script));
    let mut archive = None;
    for (tool, asset) in &tools {
        let (url, digest) = if *tool == "sb" && !is_release() {
            let (bytes, digest) = ci_archive(&asset.asset)?;
            archive = Some(bytes);
            ("stdin".to_string(), digest)
        } else {
            (asset.url(), asset.sha256.clone())
        };
        for arg in [tool, asset.tag.trim_start_matches('v'), &url, &digest] {
            command.push(' ');
            command.push_str(&shell_quote(arg));
        }
    }
    confirm(node, platform, &tools)?;
    let output = run_ssh(
        node,
        &command,
        archive.as_deref(),
        &["-o", "ConnectTimeout=5"],
    )?;
    if !output.status.success() {
        bail!("节点 {node} 安装失败: {}", output_detail(&output));
    }
    Ok(())
}

pub(crate) fn up(node: &str, tracer: &Tracer) -> Result<()> {
    prepare(node, Purpose::Up, tracer)
}

pub(super) fn prepare(node: &str, purpose: Purpose, tracer: &Tracer) -> Result<()> {
    let status = probe::remote(node, purpose, tracer);
    let mode = match purpose {
        Purpose::Dispatch(mode) => mode,
        _ => DelegateMode::Report,
    };
    if !matches!(status.state, NodeState::NotDeployed | NodeState::Ready) {
        return status.require_mode(mode);
    }

    let need_gh = mode == DelegateMode::Pr && status.missing_tools.iter().any(|t| t == "gh");
    let needs_install = status.state == NodeState::NotDeployed || need_gh;
    if needs_install {
        tracer.span("bootstrap.install", node, || install(&status, need_gh))?;
    } else if purpose != Purpose::Up {
        return Ok(());
    }

    let output = tracer.span("bootstrap.doctor", node, || {
        run_remote_sb(node, ["doctor"], None, &["-o", "ConnectTimeout=5"])
    })?;
    if !output.status.success() {
        bail!(
            "节点 {node} 的 sb doctor 验收失败: {}",
            output_detail(&output)
        );
    }
    if needs_install {
        probe::remote(node, purpose, tracer).require_mode(mode)?;
    }
    Ok(())
}
