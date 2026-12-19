use std::fs;
use std::io::{self, IsTerminal, Write};
use std::path::PathBuf;

use super::DelegateMode;
use super::install::{download, pins_digest, platform_pins};
use super::nodes::{NodeState, NodeStatus};
use super::probe::{self, Purpose};
use super::remote::{remote_sb_command, run_remote_sb, run_ssh};
use crate::bail;
use crate::error::{Result, SbError};
use crate::obs::Tracer;
use crate::util::{output_detail, sha256_hex};

const VERSION: &str = env!("CARGO_PKG_VERSION");

fn is_release() -> bool {
    option_env!("SB_RELEASE_TAG") == Some(concat!("v", env!("CARGO_PKG_VERSION")))
}

fn archive(name: &str) -> Result<(Vec<u8>, String)> {
    let (bytes, checksum) = if is_release() {
        let url =
            format!("https://github.com/shelken/agent-sandbox/releases/download/v{VERSION}/{name}");
        (download(&url)?, download(&format!("{url}.sha256"))?)
    } else {
        let Some(dir) = std::env::var_os("SB_BOOTSTRAP_DIR") else {
            bail!(
                "开发构建需要 CI 产物，请将 SB_BOOTSTRAP_DIR 指向包含 {name} 和 {name}.sha256 的目录"
            );
        };
        let dir = PathBuf::from(dir);
        (
            fs::read(dir.join(name))?,
            fs::read(dir.join(format!("{name}.sha256")))?,
        )
    };
    let digest = sha256_hex(&bytes);
    if !String::from_utf8_lossy(&checksum)
        .split_whitespace()
        .eq([digest.as_str(), name])
    {
        bail!("{name} SHA-256 校验失败");
    }
    Ok((bytes, digest))
}

fn confirm(node: &str, platform: &str, tools: &[(&str, &str)]) -> Result<()> {
    eprintln!("[sb] 节点 {node} ({platform}) 将在用户目录补齐以下工具：");
    for (tool, version) in tools {
        let note = match *tool {
            "mise" => "（仅在缺失时）",
            "sb" if !is_release() => "（本地 CI 产物）",
            _ => "",
        };
        eprintln!("  {tool} {version}{note}");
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

    let missing = |name: &str| status.missing_tools.iter().any(|t| t == name);
    let mut tools = vec![("mise", pins.mise.tag.as_str())];
    let name = format!("sb-{}.tar.gz", platform.replace('/', "-"));
    let mut seed = None;
    if missing("sb") {
        tools.push(("sb", concat!("v", env!("CARGO_PKG_VERSION"))));
        if !is_release() {
            seed = Some(archive(&name)?);
        }
    }
    if missing("msb") {
        tools.push(("msb", &pins.msb.tag));
    }
    if include_gh {
        tools.push(("gh", &pins.gh.tag));
    }
    confirm(node, platform, &tools)?;
    if missing("sb") && is_release() {
        seed = Some(archive(&name)?);
    }

    let (mut args, input) = match &seed {
        Some((bytes, digest)) => (vec!["seed", digest.as_str()], Some(bytes.as_slice())),
        None => (vec!["_node", "bootstrap"], None),
    };
    let pins = pins_digest();
    args.extend(["--pins", &pins]);
    if missing("msb") {
        args.push("--msb");
    }
    if include_gh {
        args.push("--gh");
    }
    let output = run_ssh(
        node,
        &remote_sb_command(args),
        input,
        &["-o", "ConnectTimeout=5"],
    )?;
    if !output.status.success() {
        bail!("节点 {node} 安装失败: {}", output_detail(&output));
    }
    Ok(())
}

pub(crate) fn up(node: &str, tracer: &Tracer) -> Result<()> {
    prepare(node, Purpose::Up, tracer).map(|_| ())
}

pub(super) fn prepare(node: &str, purpose: Purpose, tracer: &Tracer) -> Result<NodeStatus> {
    let status = probe::remote(node, purpose, tracer);
    let mode = match purpose {
        Purpose::Dispatch(mode) => mode,
        _ => DelegateMode::Report,
    };
    if !matches!(status.state, NodeState::NotDeployed | NodeState::Ready)
        || (mode == DelegateMode::Pr && status.gh_error.is_some())
    {
        status.require_mode(mode)?;
    }

    let need_gh = mode == DelegateMode::Pr && status.missing_tools.iter().any(|t| t == "gh");
    let needs_install = status.state == NodeState::NotDeployed || need_gh;
    if needs_install {
        tracer.span("bootstrap.install", node, || install(&status, need_gh))?;
    } else if purpose != Purpose::Up {
        return Ok(status);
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
        let ready = probe::remote(node, purpose, tracer);
        ready.require_mode(mode)?;
        return Ok(ready);
    }
    Ok(status)
}
