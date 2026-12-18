use std::io::{self, IsTerminal, Write};

use crate::bail;
use crate::error::{Result, SbError};
use crate::obs::Tracer;

use super::nodes::NodeState;
use super::probe::{Platform, ProbeReport, probe_remote};
use super::remote::{run_remote_sb_to_stderr, run_remote_script_to_stderr};

pub const BOOTSTRAP_SCRIPT: &str = include_str!("scripts/bootstrap.sh");

pub fn sb_mise_spec() -> String {
    let repo = env!("CARGO_PKG_REPOSITORY")
        .trim_end_matches('/')
        .strip_prefix("https://github.com/")
        .unwrap_or("shelken/agent-sandbox");
    format!("github:{repo}@{}", env!("CARGO_PKG_VERSION"))
}

#[derive(Debug, Clone)]
pub struct BootstrapPlan {
    pub platform: Platform,
    pub install_mise: bool,
    pub mise_tools: Vec<(&'static str, String)>,
}

impl BootstrapPlan {
    pub fn from_report(report: &ProbeReport) -> Option<Self> {
        let platform = report.platform?;
        if report.has_sb && report.has_msb {
            return None;
        }
        let mut mise_tools = Vec::new();
        if !report.has_sb {
            mise_tools.push(("sb", sb_mise_spec()));
        }
        if !report.has_msb {
            mise_tools.push(("msb", "microsandbox".to_string()));
        }
        if !report.has_gh {
            mise_tools.push(("gh", "gh".to_string()));
        }
        Some(Self {
            platform,
            install_mise: !report.has_mise,
            mise_tools,
        })
    }

    pub fn script_args(&self) -> Vec<String> {
        let mut args = vec![
            self.platform.label().to_string(),
            if self.install_mise { "1" } else { "0" }.to_string(),
        ];
        args.extend(self.mise_tools.iter().map(|(_, spec)| spec.clone()));
        args
    }

    pub fn missing_names(&self) -> Vec<&'static str> {
        let mut names = Vec::new();
        if self.install_mise {
            names.push("mise");
        }
        names.extend(self.mise_tools.iter().map(|(name, _)| *name));
        names
    }
}

pub fn ensure_remote_ready(node: &str, tracer: &Tracer) -> Result<()> {
    let (status, report) = probe_remote(node, tracer);
    match status.state {
        NodeState::Ready => Ok(()),
        NodeState::Unreachable => bail!(
            "节点 {node} 不可达: {}",
            status.error.as_deref().unwrap_or("SSH 连接失败")
        ),
        NodeState::Unhealthy => bail!(
            "节点 {node} 运行时异常: {}",
            status.error.as_deref().unwrap_or("运行时异常")
        ),
        NodeState::NotDeployed => {
            let plan = report
                .as_ref()
                .and_then(BootstrapPlan::from_report)
                .ok_or_else(|| SbError::msg(format!("节点 {node} 探活结果不完整")))?;
            run_bootstrap(node, &plan, tracer)
        }
    }
}

fn run_bootstrap(node: &str, plan: &BootstrapPlan, tracer: &Tracer) -> Result<()> {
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
        eprintln!("  - mise (官方预编译二进制 + SHA-256 校验)");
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

    let args = plan.script_args();
    let rc = tracer.span("bootstrap.install", node, || {
        run_remote_script_to_stderr(node, BOOTSTRAP_SCRIPT, &args, &[])
    })?;
    if rc != 0 {
        bail!("节点 {node} 自动补齐失败 (rc={rc})");
    }

    eprintln!("[sb] 正在节点 {node} 上执行 sb doctor 验收...");
    let doctor_rc = tracer.span("bootstrap.doctor", node, || {
        run_remote_sb_to_stderr(node, ["doctor"], &[])
    })?;
    if doctor_rc != 0 {
        bail!("节点 {node} 安装完成但 sb doctor 验收失败 (rc={doctor_rc})");
    }

    let (after, _) = probe_remote(node, tracer);
    if after.state != NodeState::Ready {
        bail!(
            "节点 {node} 补齐后未进入就绪状态: {}",
            after.error.as_deref().unwrap_or("状态异常")
        );
    }
    eprintln!("[sb] 节点 {node} ({}) 已就绪", plan.platform.label());
    Ok(())
}
