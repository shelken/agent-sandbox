mod bootstrap;
pub(crate) mod bundle;
mod credentials;
mod install;
pub(crate) use bootstrap::up;
pub mod model;
pub mod nodes;
mod probe;
pub mod remote;
pub mod worker;

use std::fs;
use std::io::Read;
use std::process::{Command, Output};
use std::time::{Duration, Instant};

use clap::{Args, Subcommand};
use serde::Serialize;

use crate::bail;
use crate::config::Config;
use crate::error::Result;
use crate::obs::Tracer;
use crate::runtime::msb::Msb;
use crate::util::{non_empty_or_dash, output_detail};

pub use self::model::{
    AgentKind, DelegateMode, TaskStatus, normalize_repo, validate_git_ref_name, validate_task_id,
};
use self::model::{
    DispatchPayload, TaskLog, TaskMeta, WaitResult, dispatch_payload, generate_task_id,
    list_local_tasks, read_local_log, wait_local_task,
};
use self::remote::{fetch_remote_json, format_table, is_local_node, run_remote_sb};

pub fn parse_positive_f64(raw: &str) -> std::result::Result<f64, String> {
    let value: f64 = raw
        .parse()
        .map_err(|_| format!("需要大于 0 的秒数，收到: {raw}"))?;
    if !value.is_finite() || value <= 0.0 {
        return Err(format!("需要大于 0 的秒数，收到: {raw}"));
    }
    // 超出 Duration/Instant 可表示范围的值会在后续加法中 panic，这里提前拒绝
    let representable = Duration::try_from_secs_f64(value)
        .ok()
        .and_then(|dur| Instant::now().checked_add(dur))
        .is_some();
    if !representable {
        return Err(format!("秒数超出可表示范围，收到: {raw}"));
    }
    Ok(value)
}

pub fn parse_nonneg_f64(raw: &str) -> std::result::Result<f64, String> {
    let value: f64 = raw
        .parse()
        .map_err(|_| format!("需要非负的数字，收到: {raw}"))?;
    if !value.is_finite() || value < 0.0 {
        return Err(format!("需要非负的数字，收到: {raw}"));
    }
    Ok(value)
}

#[derive(Args)]
pub struct PollArgs {
    #[arg(
        long,
        default_value_t = 1800.0,
        value_parser = parse_positive_f64,
        help = "等待超时秒数"
    )]
    timeout: f64,

    #[arg(
        long,
        default_value_t = 3.0,
        value_parser = parse_positive_f64,
        help = "轮询间隔秒数"
    )]
    interval: f64,
}

#[derive(Args)]
pub struct RunArgs {
    #[arg(long, help = "执行节点（默认配置 defaultNode，传 local 在本机运行）")]
    node: Option<String>,

    #[arg(long, help = "仓库地址（默认当前目录 origin）")]
    repo: Option<String>,

    #[arg(long, help = "基准分支（默认当前分支）")]
    base: Option<String>,

    #[arg(long, help = "任务分支名（默认 delegate/<id>）")]
    branch: Option<String>,

    #[arg(long, value_enum, default_value_t = AgentKind::Pi, help = "执行的 Agent")]
    agent: AgentKind,

    #[arg(long, value_enum, default_value_t = DelegateMode::Pr, help = "交付模式")]
    mode: DelegateMode,

    #[arg(long, help = "阻塞等待任务进入终态")]
    wait: bool,

    #[command(flatten)]
    poll: PollArgs,

    #[arg(long, help = "以 JSON 输出结果")]
    json: bool,

    #[arg(short = 'f', long, help = "从文件读取任务描述，- 表示标准输入")]
    file: Option<String>,

    #[arg(help = "任务描述")]
    task: Option<String>,
}

#[derive(Args)]
pub struct WaitArgs {
    #[arg(help = "任务 ID")]
    task_id: String,

    #[arg(long, help = "执行节点")]
    node: Option<String>,

    #[command(flatten)]
    poll: PollArgs,

    #[arg(long, help = "以 JSON 输出结果")]
    json: bool,
}

#[derive(Args)]
pub struct LsArgs {
    #[arg(long, help = "执行节点")]
    node: Option<String>,

    #[arg(long, help = "以 JSON 输出结果")]
    json: bool,
}

#[derive(Args)]
pub struct LogArgs {
    #[arg(help = "任务 ID")]
    task_id: String,

    #[arg(long, help = "执行节点")]
    node: Option<String>,

    #[arg(long, help = "以 JSON 输出结果")]
    json: bool,
}

#[derive(Subcommand)]
pub enum DelegateCommand {
    /// 派发后台沙箱任务
    Run(RunArgs),
    /// 等待任务进入终态
    Wait(WaitArgs),
    /// 列出节点上的委派任务
    Ls(LsArgs),
    /// 查看任务详情与日志
    Log(LogArgs),
}

#[derive(Subcommand)]
pub enum InternalDelegateCommand {
    Dispatch,
    Worker {
        task_id: String,
        #[arg(long)]
        runtime: bool,
    },
    Ls,
    Log {
        task_id: String,
    },
    Wait {
        task_id: String,

        #[command(flatten)]
        poll: PollArgs,
    },
}

#[derive(Serialize)]
struct RunOutput {
    id: String,
    node: String,
    mode: DelegateMode,
    repo: String,
    base: String,
    branch: String,
    agent: AgentKind,
    status: TaskStatus,
}

fn git_capture(args: &[&str]) -> Result<Output> {
    Ok(Command::new("git").args(args).output()?)
}

fn derive_local_repo() -> Result<String> {
    let output = git_capture(&["config", "--get", "remote.origin.url"])?;
    let repo = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if !output.status.success() || repo.is_empty() {
        bail!("当前目录不是 Git 仓库或未配置 origin 远程，请用 --repo 指定");
    }
    Ok(repo)
}

fn derive_local_base() -> Result<String> {
    let output = git_capture(&["symbolic-ref", "--short", "HEAD"])?;
    let base = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if !output.status.success() || base.is_empty() {
        bail!("当前目录处于 detached HEAD 或无法识别分支，请用 --base 指定基准分支");
    }
    Ok(base)
}

fn check_base_pushed(base: &str) -> Result<()> {
    let local_ref = format!("refs/heads/{base}");
    if git_capture(&["rev-parse", "--verify", "-q", &local_ref])?
        .status
        .success()
    {
        let upstream_ref = format!("{base}@{{u}}");
        if !git_capture(&["rev-parse", "--abbrev-ref", &upstream_ref])?
            .status
            .success()
        {
            bail!("分支 {base} 没有上游，节点拿不到它。请先执行: git push -u origin {base}");
        }
        let range = format!("{base}@{{u}}..{local_ref}");
        let ahead_result = git_capture(&["rev-list", "--count", &range])?;
        if !ahead_result.status.success() {
            let stderr = String::from_utf8_lossy(&ahead_result.stderr);
            bail!("无法检查分支 {base} 与上游的提交差异: {}", stderr.trim());
        }
        let ahead: i32 = String::from_utf8_lossy(&ahead_result.stdout)
            .trim()
            .parse()
            .unwrap_or(0);
        if ahead > 0 {
            bail!("分支 {base} 有 {ahead} 个未推送提交，节点拿不到它们。请先执行: git push");
        }
        return Ok(());
    }
    let remote_ref = format!("refs/remotes/origin/{base}");
    if !git_capture(&["rev-parse", "--verify", "-q", &remote_ref])?
        .status
        .success()
    {
        bail!("找不到基准分支 {base}（本地分支与 origin/{base} 均不存在）");
    }
    Ok(())
}

fn do_wait(
    cfg: &Config,
    node: &str,
    task_id: &str,
    timeout_s: f64,
    interval_s: f64,
    as_json: bool,
) -> Result<i32> {
    validate_task_id(task_id)?;
    let result: WaitResult = if is_local_node(node) {
        wait_local_task(cfg, task_id, timeout_s, interval_s)?
    } else {
        let timeout = timeout_s.to_string();
        let interval = interval_s.to_string();
        fetch_remote_json(
            node,
            [
                "_delegate",
                "wait",
                task_id,
                "--timeout",
                timeout.as_str(),
                "--interval",
                interval.as_str(),
            ],
            None,
            &["-o", "ServerAliveInterval=30"],
        )?
    };
    let meta = &result.meta;
    if as_json {
        println!("{}", serde_json::to_string_pretty(&result)?);
    } else {
        let mut summary = format!("任务 {task_id}: status={}", meta.status);
        if let Some(pr_url) = meta.pr_url.as_deref().filter(|url| !url.is_empty()) {
            summary.push_str(&format!(" pr={pr_url}"));
        } else if let Some(reason) = meta.reason.as_deref().filter(|reason| !reason.is_empty()) {
            summary.push_str(&format!(" reason={reason}"));
        }
        println!("{summary}");
        if meta.mode == DelegateMode::Report
            && meta.status == TaskStatus::Completed
            && !result.output.trim().is_empty()
        {
            println!("{}", result.output.trim_end());
        }
    }
    Ok(i32::from(!meta.status.is_success()))
}

fn cmd_run(cfg: &Config, tracer: &Tracer, args: RunArgs) -> Result<i32> {
    let RunArgs {
        node,
        repo,
        base,
        branch,
        agent,
        mode,
        wait,
        poll,
        json: as_json,
        file,
        task,
    } = args;
    let PollArgs { timeout, interval } = poll;
    let node = node.unwrap_or_else(|| cfg.delegate_default_node.clone());
    let task_text = match (task, file) {
        (Some(_), Some(_)) => bail!("任务描述文本与 -f 不能同时指定"),
        (None, None) => bail!("必须提供任务描述文本或使用 -f 指定文件"),
        (Some(task), None) => task,
        (None, Some(file)) if file == "-" => {
            let mut text = String::new();
            std::io::stdin().read_to_string(&mut text)?;
            text
        }
        (None, Some(file)) => match fs::read_to_string(&file) {
            Ok(text) => text,
            Err(error) => bail!("无法读取任务文件 {file}: {error}"),
        },
    };
    if task_text.trim().is_empty() {
        bail!("任务描述不能为空");
    }

    let auto_repo = repo.is_none();
    let raw_repo = repo.map_or_else(derive_local_repo, Ok)?;
    let (norm_repo, owner_repo) = normalize_repo(&raw_repo, mode)?;
    let raw_base = base.map_or_else(derive_local_base, Ok)?;
    let base = validate_git_ref_name(&raw_base, "--base")?;
    if auto_repo {
        check_base_pushed(&base)?;
    }
    let task_id = generate_task_id();
    let branch = validate_git_ref_name(
        &branch.unwrap_or_else(|| format!("delegate/{task_id}")),
        "--branch",
    )?;
    let payload = DispatchPayload {
        id: task_id.clone(),
        node: node.clone(),
        mode,
        repo: norm_repo.clone(),
        owner_repo: owner_repo.clone(),
        base: base.clone(),
        branch: branch.clone(),
        agent,
        task: task_text,
    };
    if is_local_node(&node) {
        dispatch_payload(cfg, &payload, None)?;
    } else {
        if !cfg.delegate_nodes.contains(&node) {
            bail!("远端派发将传递运行时凭据，请先在 delegate.nodes 中登记节点 {node}");
        }
        let status = bootstrap::prepare(&node, probe::Purpose::Dispatch(mode), tracer)?;
        let Some(state) = status.snapshot else {
            bail!("节点 {node} 不支持运行时下发，请升级远端 sb");
        };
        let input = tracer.span("delegate.bundle", &node, || {
            bundle::Dispatch::encode(cfg, payload, state, tracer)
        })?;
        let output = tracer.span("delegate.dispatch", &node, || {
            run_remote_sb(&node, ["_delegate", "dispatch"], Some(&input), &["-T"])
        })?;
        if !output.status.success() {
            bail!("向节点 {node} 派发任务失败: {}", output_detail(&output));
        }
    }
    if wait {
        return do_wait(cfg, &node, &task_id, timeout, interval, as_json);
    }
    if as_json {
        let output = RunOutput {
            id: task_id,
            node,
            mode,
            repo: norm_repo,
            base,
            branch,
            agent,
            status: TaskStatus::Queued,
        };
        println!("{}", serde_json::to_string_pretty(&output)?);
    } else {
        let repo_label = owner_repo.as_deref().unwrap_or(&norm_repo);
        eprintln!(
            "[sb] 已派发到 {node} (mode={mode}, repo={repo_label}, branch={branch}); 查看: sb delegate log {task_id} --node {node} | 等待: sb delegate wait {task_id} --node {node}"
        );
        println!("{task_id}");
    }
    Ok(0)
}

fn cmd_ls(cfg: &Config, args: LsArgs) -> Result<i32> {
    let LsArgs {
        node,
        json: as_json,
    } = args;
    let node = node.unwrap_or_else(|| cfg.delegate_default_node.clone());
    let tasks: Vec<TaskMeta> = if is_local_node(&node) {
        list_local_tasks(cfg)?
    } else {
        fetch_remote_json(&node, ["_delegate", "ls"], None, &[])?
    };
    if as_json {
        println!("{}", serde_json::to_string_pretty(&tasks)?);
        return Ok(0);
    }
    let rows: Vec<Vec<String>> = tasks
        .iter()
        .map(|task| {
            let result = if task.mode == DelegateMode::Pr {
                non_empty_or_dash(task.pr_url.as_deref().unwrap_or("")).to_string()
            } else if task.status == TaskStatus::Completed {
                "report".to_string()
            } else {
                "-".to_string()
            };
            vec![
                non_empty_or_dash(&task.id).to_string(),
                task.mode.to_string(),
                task.status.to_string(),
                non_empty_or_dash(task.reason.as_deref().unwrap_or("")).to_string(),
                non_empty_or_dash(&task.branch).to_string(),
                result,
            ]
        })
        .collect();
    println!(
        "{}",
        format_table(
            &["ID", "MODE", "STATUS", "REASON", "BRANCH", "RESULT"],
            &rows
        )
    );
    Ok(0)
}

fn print_optional(label: &str, value: Option<&str>) {
    if let Some(value) = value.filter(|value| !value.is_empty()) {
        println!("{label}: {value}");
    }
}

fn print_meta(meta: &TaskMeta) {
    println!("id: {}", meta.id);
    println!("node: {}", meta.node);
    println!("mode: {}", meta.mode);
    println!("repo: {}", meta.repo);
    println!("base: {}", meta.base);
    println!("branch: {}", meta.branch);
    println!("agent: {}", meta.agent);
    println!("status: {}", meta.status);
    print_optional("reason", meta.reason.as_deref());
    if let Some(rc) = meta.agent_rc {
        println!("agent_rc: {rc}");
    }
    print_optional("pr_url", meta.pr_url.as_deref());
    println!("created_at: {}", meta.created_at);
    print_optional("started_at", meta.started_at.as_deref());
    print_optional("finished_at", meta.finished_at.as_deref());
}

fn cmd_log(cfg: &Config, args: LogArgs) -> Result<i32> {
    let LogArgs {
        task_id,
        node,
        json: as_json,
    } = args;
    let node = node.unwrap_or_else(|| cfg.delegate_default_node.clone());
    let task_id = validate_task_id(&task_id)?;
    let data: TaskLog = if is_local_node(&node) {
        read_local_log(cfg, task_id)?
    } else {
        fetch_remote_json(&node, ["_delegate", "log", task_id], None, &[])?
    };
    if as_json {
        println!("{}", serde_json::to_string_pretty(&data)?);
        return Ok(0);
    }
    print_meta(&data.meta);
    println!("\n== output ==");
    if !data.output.is_empty() {
        println!("{}", data.output.trim_end());
    }
    println!("\n== log ==");
    if !data.log.is_empty() {
        println!("{}", data.log.trim_end());
    }
    Ok(0)
}

fn cmd_wait(cfg: &Config, args: WaitArgs) -> Result<i32> {
    let WaitArgs {
        task_id,
        node,
        poll,
        json: as_json,
    } = args;
    let PollArgs { timeout, interval } = poll;
    let node = node.unwrap_or_else(|| cfg.delegate_default_node.clone());
    let task_id = validate_task_id(&task_id)?;
    do_wait(cfg, &node, task_id, timeout, interval, as_json)
}

pub fn cmd_delegate(cfg: &Config, tracer: &Tracer, command: DelegateCommand) -> Result<i32> {
    match command {
        DelegateCommand::Run(args) => cmd_run(cfg, tracer, args),
        DelegateCommand::Wait(args) => cmd_wait(cfg, args),
        DelegateCommand::Ls(args) => cmd_ls(cfg, args),
        DelegateCommand::Log(args) => cmd_log(cfg, args),
    }
}

pub fn cmd_internal(cfg: &Config, msb: &Msb, command: InternalDelegateCommand) -> Result<i32> {
    match command {
        InternalDelegateCommand::Dispatch => {
            let delivery: bundle::Dispatch = bundle::read_stdin()?;
            let meta = delivery.accept(cfg)?;
            println!("{}", serde_json::to_string(&meta)?);
            Ok(0)
        }
        InternalDelegateCommand::Worker { task_id, runtime } => {
            let bundle = runtime.then(bundle::read_stdin).transpose()?;
            worker::run_worker(cfg, msb, validate_task_id(&task_id)?, bundle)
        }
        InternalDelegateCommand::Ls => {
            println!("{}", serde_json::to_string(&list_local_tasks(cfg)?)?);
            Ok(0)
        }
        InternalDelegateCommand::Log { task_id } => {
            let task_id = validate_task_id(&task_id)?;
            println!("{}", serde_json::to_string(&read_local_log(cfg, task_id)?)?);
            Ok(0)
        }
        InternalDelegateCommand::Wait { task_id, poll } => {
            let PollArgs { timeout, interval } = poll;
            let task_id = validate_task_id(&task_id)?;
            let result = wait_local_task(cfg, task_id, timeout, interval)?;
            println!("{}", serde_json::to_string(&result)?);
            Ok(0)
        }
    }
}
