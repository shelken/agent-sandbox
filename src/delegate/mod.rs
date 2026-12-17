pub mod nodes;
pub mod worker;

use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use clap::{Args, Subcommand};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::bail;
use crate::config::Config;
use crate::error::Result;
use crate::runtime::msb::Msb;
pub use crate::util::parse_iso_timestamp;
use crate::util::{
    exit_code, is_executable, random_hex, sha256_hex, shell_quote, utc_compact_stamp, utc_now_iso,
};

const REMOTE_PATH_EXPORT: &str = "export PATH=\"$HOME/.nix-profile/bin:/etc/profiles/per-user/${USER:-$(id -un)}/bin:/run/current-system/sw/bin:/nix/var/nix/profiles/default/bin:$HOME/.local/share/mise/shims:$PATH\"";

pub fn parse_positive_f64(raw: &str) -> std::result::Result<f64, String> {
    let value: f64 = raw
        .parse()
        .map_err(|_| format!("需要大于 0 的秒数，收到: {raw}"))?;
    if !value.is_finite() || value <= 0.0 {
        return Err(format!("需要大于 0 的秒数，收到: {raw}"));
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
pub struct RunArgs {
    #[arg(long, help = "执行节点（默认配置 defaultNode，传 local 在本机运行）")]
    node: Option<String>,

    #[arg(long, help = "仓库地址（默认当前目录 origin）")]
    repo: Option<String>,

    #[arg(long, help = "基准分支（默认当前分支）")]
    base: Option<String>,

    #[arg(long, help = "任务分支名（默认 delegate/<id>）")]
    branch: Option<String>,

    #[arg(long, default_value = "pi", help = "执行的 Agent：pi | omp")]
    agent: String,

    #[arg(long, default_value = "pr", help = "交付模式：pr | report")]
    mode: String,

    #[arg(long, help = "阻塞等待任务进入终态")]
    wait: bool,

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
    },
    Ls,
    Log {
        task_id: String,
    },
    Wait {
        task_id: String,

        #[arg(long, default_value_t = 1800.0, value_parser = parse_positive_f64)]
        timeout: f64,

        #[arg(long, default_value_t = 3.0, value_parser = parse_positive_f64)]
        interval: f64,
    },
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Timings {
    pub fetch_s: Option<f64>,
    pub agent_s: Option<f64>,
    pub deliver_s: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskMeta {
    pub id: String,
    pub node: String,
    pub mode: String,
    pub repo: String,
    pub owner_repo: Option<String>,
    pub base: String,
    pub branch: String,
    pub agent: String,
    pub status: String,
    pub reason: Option<String>,
    pub agent_rc: Option<i32>,
    pub pr_url: Option<String>,
    pub created_at: String,
    pub started_at: Option<String>,
    pub finished_at: Option<String>,
    #[serde(default)]
    pub timings: Timings,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DispatchPayload {
    pub id: String,
    pub node: String,
    pub mode: String,
    pub repo: String,
    pub owner_repo: Option<String>,
    pub base: String,
    pub branch: String,
    pub agent: String,
    pub task: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskLog {
    pub meta: TaskMeta,
    pub output: String,
    pub log: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WaitResult {
    pub meta: TaskMeta,
    pub output: String,
}

#[derive(Serialize)]
struct RunOutput {
    id: String,
    node: String,
    mode: String,
    repo: String,
    base: String,
    branch: String,
    agent: String,
    status: &'static str,
}

pub fn generate_task_id() -> String {
    format!("{}-{}", utc_compact_stamp(), random_hex(2))
}

pub fn validate_task_id(task_id: &str) -> Result<&str> {
    let bytes = task_id.as_bytes();
    let valid = bytes.len() == 20
        && bytes[..8].iter().all(u8::is_ascii_digit)
        && bytes[8] == b'-'
        && bytes[9..15].iter().all(u8::is_ascii_digit)
        && bytes[15] == b'-'
        && bytes[16..]
            .iter()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(byte));
    if !valid {
        bail!("非法任务 ID: {task_id}");
    }
    Ok(task_id)
}

pub fn validate_git_ref_name(name: &str, label: &str) -> Result<String> {
    let invalid = name.is_empty()
        || name.starts_with(['-', '/', '.'])
        || name.ends_with(['/', '.'])
        || name.ends_with(".lock")
        || name.contains("//")
        || name.contains("..")
        || name.contains("@{")
        || name == "@"
        || name.chars().any(|character| {
            character.is_whitespace()
                || (character as u32) < 32
                || character as u32 == 127
                || "~^:?*[\\".contains(character)
        })
        || name
            .split('/')
            .any(|part| part.starts_with('.') || part.ends_with(".lock"));
    if invalid {
        bail!("非法的 {label} 名称: {name}");
    }
    Ok(name.to_string())
}

pub fn local_short_hostname() -> String {
    let mut buffer = [0 as libc::c_char; 256];
    if unsafe { libc::gethostname(buffer.as_mut_ptr(), buffer.len()) } != 0 {
        return String::new();
    }
    let bytes: Vec<u8> = buffer
        .iter()
        .take_while(|&&character| character != 0)
        .map(|&character| character as u8)
        .collect();
    String::from_utf8_lossy(&bytes)
        .split('.')
        .next()
        .unwrap_or("")
        .to_string()
}

pub fn is_local_node(node: &str) -> bool {
    node == "local" || node == local_short_hostname()
}

pub fn remote_sb_command(args: &[String]) -> String {
    let quoted = args
        .iter()
        .map(|arg| shell_quote(arg))
        .collect::<Vec<_>>()
        .join(" ");
    format!("{REMOTE_PATH_EXPORT}; exec sb {quoted}")
}

pub fn run_remote_sb(
    node: &str,
    sb_args: &[String],
    input_text: Option<&str>,
    ssh_options: &[&str],
) -> Result<Output> {
    let mut command = Command::new("ssh");
    command.arg("-o").arg("BatchMode=yes");
    for option in ssh_options {
        command.arg(option);
    }
    command.arg(node).arg(remote_sb_command(sb_args));
    command.stdin(if input_text.is_some() {
        Stdio::piped()
    } else {
        Stdio::null()
    });
    command.stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(error) => bail!("无法执行 ssh 连接节点 {node}: {error}"),
    };
    if let Some(input) = input_text
        && let Some(mut stdin) = child.stdin.take()
    {
        let data = input.as_bytes().to_vec();
        thread::spawn(move || {
            let _ = stdin.write_all(&data);
        });
    }
    match child.wait_with_output() {
        Ok(output) => Ok(output),
        Err(error) => bail!("无法执行 ssh 连接节点 {node}: {error}"),
    }
}

fn github_owner_repo(raw: &str) -> Option<(&str, &str)> {
    let rest = raw
        .strip_prefix("git@github.com:")
        .or_else(|| raw.strip_prefix("ssh://git@github.com/"))
        .or_else(|| raw.strip_prefix("https://github.com/"))?;
    let trimmed = rest.strip_suffix('/').unwrap_or(rest);
    let candidate = trimmed.strip_suffix(".git").unwrap_or(trimmed);
    let (owner, repo) = candidate.split_once('/')?;
    if repo.contains('/') || owner.is_empty() || repo.is_empty() {
        return None;
    }
    let valid = |part: &str| {
        part.chars().all(|character| {
            character.is_ascii_alphanumeric() || matches!(character, '_' | '.' | '-')
        })
    };
    (valid(owner) && valid(repo)).then_some((owner, repo))
}

pub fn normalize_repo(url: &str, mode: &str) -> Result<(String, Option<String>)> {
    let raw = url.trim();
    if let Some((owner, repo)) = github_owner_repo(raw) {
        if matches!(owner, "." | "..") || matches!(repo, "." | "..") {
            bail!("非法仓库地址: {url}");
        }
        let owner_repo = format!("{owner}/{repo}");
        return Ok((
            format!("https://github.com/{owner_repo}.git"),
            Some(owner_repo),
        ));
    }
    if mode == "pr" {
        bail!("pr 模式仅支持 GitHub 仓库，当前地址: {url}");
    }
    if raw.is_empty() {
        bail!("仓库地址不能为空");
    }
    Ok((raw.to_string(), None))
}

pub fn repo_cache_path(root_dir: &str, repo: &str, owner_repo: Option<&str>) -> PathBuf {
    if let Some((owner, name)) = owner_repo.and_then(|value| value.split_once('/')) {
        return Path::new(root_dir)
            .join("repos/github.com")
            .join(owner)
            .join(format!("{name}.git"));
    }
    let digest = &sha256_hex(repo.as_bytes())[..16];
    Path::new(root_dir)
        .join("repos/other")
        .join(format!("{digest}.git"))
}

pub fn tasks_root(cfg: &Config) -> PathBuf {
    Path::new(&cfg.delegate_root_dir).join("tasks")
}

pub fn task_dir_path(cfg: &Config, task_id: &str) -> Result<PathBuf> {
    validate_task_id(task_id)?;
    Ok(tasks_root(cfg).join(task_id))
}

pub(crate) fn lock_path(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_os_string();
    name.push(".lock");
    PathBuf::from(name)
}

pub fn write_json_atomic<T: Serialize>(path: &Path, data: &T) -> Result<()> {
    let mut text = serde_json::to_string_pretty(data)?;
    text.push('\n');
    crate::util::write_atomic(path, text.as_bytes())
}

pub fn read_json<T: DeserializeOwned>(path: &Path) -> Result<T> {
    Ok(serde_json::from_str(&fs::read_to_string(path)?)?)
}

pub fn read_text_if_exists(path: &Path) -> Result<String> {
    match fs::read_to_string(path) {
        Ok(text) => Ok(text),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
        Err(error) => Err(error.into()),
    }
}

fn build_prompt(task_text: &str, mode: &str, base: &str, branch: &str) -> String {
    let body = task_text.trim_end();
    let footer = if mode == "pr" {
        format!(
            "委派执行约定（PR 模式）：\n\
             - 当前位于从 `{base}` 切出的分支 `{branch}`，只需在当前分支完成修改并执行 `git commit`。\n\
             - 不要执行 `git push`，也不要自行创建 PR，外层脚本会在你结束后推送并打开 PR。\n\
             - 最终回答请简洁总结改动内容与验证结果，该内容将直接作为 PR 正文。"
        )
    } else {
        "委派执行约定（只读报告模式）：\n\
         - 本任务以只读报告交付，不需要提交或推送代码改动。\n\
         - 最终回答将作为报告全文返回给调用方，请直接输出清晰、结构化的结论。"
            .to_string()
    };
    format!("{body}\n\n---\n{footer}\n")
}

fn extract_pr_title(prompt_text: &str) -> String {
    for line in prompt_text.lines() {
        let trimmed = line.trim().trim_start_matches('#').trim_start();
        if !trimmed.is_empty() {
            return trimmed.chars().take(70).collect();
        }
    }
    "Delegated task".to_string()
}

pub fn format_table(headers: &[&str], rows: &[Vec<String>]) -> String {
    let mut widths: Vec<usize> = headers
        .iter()
        .map(|header| header.chars().count())
        .collect();
    for row in rows {
        for (index, cell) in row.iter().enumerate() {
            widths[index] = widths[index].max(cell.chars().count());
        }
    }
    let render = |cells: &[String]| {
        cells
            .iter()
            .enumerate()
            .map(|(index, cell)| {
                let padding = widths[index].saturating_sub(cell.chars().count());
                format!("{cell}{}", " ".repeat(padding))
            })
            .collect::<Vec<_>>()
            .join("  ")
            .trim_end()
            .to_string()
    };
    let headers: Vec<String> = headers.iter().map(|header| header.to_string()).collect();
    let mut lines = vec![render(&headers)];
    for row in rows {
        lines.push(render(row));
    }
    lines.join("\n")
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

pub fn dispatch_payload(cfg: &Config, payload: &DispatchPayload) -> Result<TaskMeta> {
    validate_task_id(&payload.id)?;
    if !matches!(payload.mode.as_str(), "pr" | "report") {
        bail!("不支持的交付模式: {}", payload.mode);
    }
    if !matches!(payload.agent.as_str(), "pi" | "omp") {
        bail!("不支持的 Agent: {}", payload.agent);
    }
    if payload.task.trim().is_empty() {
        bail!("任务描述不能为空");
    }
    let base = validate_git_ref_name(&payload.base, "base")?;
    let branch = validate_git_ref_name(&payload.branch, "branch")?;
    let tdir = task_dir_path(cfg, &payload.id)?;
    if tdir.exists() {
        bail!("任务目录已存在: {}", payload.id);
    }
    let root = tasks_root(cfg);
    fs::create_dir_all(&root)?;
    let tmp_dir = root.join(format!(".{}.tmp-{}", payload.id, random_hex(4)));
    fs::create_dir_all(&tmp_dir)?;

    let meta = TaskMeta {
        id: payload.id.clone(),
        node: payload.node.clone(),
        mode: payload.mode.clone(),
        repo: payload.repo.clone(),
        owner_repo: payload.owner_repo.clone(),
        base: base.clone(),
        branch: branch.clone(),
        agent: payload.agent.clone(),
        status: "queued".to_string(),
        reason: None,
        agent_rc: None,
        pr_url: None,
        created_at: utc_now_iso(),
        started_at: None,
        finished_at: None,
        timings: Timings::default(),
    };
    let staged = (|| -> Result<()> {
        fs::write(
            tmp_dir.join("prompt.md"),
            build_prompt(&payload.task, &payload.mode, &base, &branch),
        )?;
        write_json_atomic(&tmp_dir.join("meta.json"), &meta)?;
        fs::rename(&tmp_dir, &tdir)?;
        Ok(())
    })();
    if let Err(error) = staged {
        let _ = fs::remove_dir_all(&tmp_dir);
        return Err(error);
    }

    let exe = std::env::current_exe()?;
    let exe_text = exe.to_string_lossy().into_owned();
    let (program, prefix): (&str, Vec<String>) =
        if cfg!(target_os = "macos") && is_executable(Path::new("/usr/bin/caffeinate")) {
            (
                "/usr/bin/caffeinate",
                vec!["-i".to_string(), exe_text.clone()],
            )
        } else {
            (&exe_text, Vec::new())
        };
    let mut command = Command::new(program);
    command.args(prefix);
    command
        .arg("_delegate")
        .arg("worker")
        .arg(&meta.id)
        .stdin(Stdio::null());
    let log_out = OpenOptions::new()
        .create(true)
        .append(true)
        .open(tdir.join("log"))?;
    let log_err = log_out.try_clone()?;
    command.stdout(Stdio::from(log_out));
    command.stderr(Stdio::from(log_err));
    unsafe {
        command.pre_exec(|| {
            if libc::setsid() == -1 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    command.spawn()?;
    Ok(meta)
}

fn list_local_tasks(cfg: &Config) -> Vec<TaskMeta> {
    let Ok(entries) = fs::read_dir(tasks_root(cfg)) else {
        return Vec::new();
    };
    let mut items: Vec<TaskMeta> = entries
        .flatten()
        .filter_map(|entry| {
            let path = entry.path();
            let name = path.file_name()?.to_str()?;
            if !path.is_dir() || validate_task_id(name).is_err() {
                return None;
            }
            read_json(&path.join("meta.json")).ok()
        })
        .collect();
    items.sort_by_key(|item| std::cmp::Reverse((item.created_at.clone(), item.id.clone())));
    items
}

fn read_local_log(cfg: &Config, task_id: &str) -> Result<TaskLog> {
    let tdir = task_dir_path(cfg, task_id)?;
    let meta_path = tdir.join("meta.json");
    if !meta_path.is_file() {
        bail!("任务不存在: {task_id}");
    }
    Ok(TaskLog {
        meta: read_json(&meta_path)?,
        output: read_text_if_exists(&tdir.join("output.md"))?,
        log: read_text_if_exists(&tdir.join("log"))?,
    })
}

fn is_terminal_status(status: &str) -> bool {
    matches!(status, "pr_opened" | "completed" | "failed")
}

fn wait_local_task(
    cfg: &Config,
    task_id: &str,
    timeout_s: f64,
    interval_s: f64,
) -> Result<WaitResult> {
    let tdir = task_dir_path(cfg, task_id)?;
    let meta_path = tdir.join("meta.json");
    if !meta_path.is_file() {
        bail!("任务不存在: {task_id}");
    }
    let deadline = Instant::now() + Duration::from_secs_f64(timeout_s);
    loop {
        let meta: TaskMeta = read_json(&meta_path)?;
        if is_terminal_status(&meta.status) {
            return Ok(WaitResult {
                meta,
                output: read_text_if_exists(&tdir.join("output.md"))?,
            });
        }
        if Instant::now() >= deadline {
            bail!(
                "等待任务 {task_id} 超时 ({timeout_s}s)，当前状态: {}",
                meta.status
            );
        }
        let remaining = deadline
            .saturating_duration_since(Instant::now())
            .as_secs_f64();
        thread::sleep(Duration::from_secs_f64(interval_s.min(remaining.max(0.05))));
    }
}

pub(crate) fn detail_or_code(output: &Output) -> String {
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    let chosen = if stderr.is_empty() { stdout } else { stderr };
    let detail = chosen.trim();
    if detail.is_empty() {
        format!("退出码 {}", exit_code(&output.status))
    } else {
        detail.to_string()
    }
}

fn fetch_remote_json<T: DeserializeOwned>(
    node: &str,
    sb_args: &[String],
    input_text: Option<&str>,
    ssh_options: &[&str],
) -> Result<T> {
    let output = run_remote_sb(node, sb_args, input_text, ssh_options)?;
    if !output.status.success() {
        bail!("节点 {node} 执行失败: {}", detail_or_code(&output));
    }
    match serde_json::from_slice(&output.stdout) {
        Ok(value) => Ok(value),
        Err(error) => bail!("节点 {node} 返回了无效 JSON: {error}"),
    }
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
        let args = vec![
            "_delegate".to_string(),
            "wait".to_string(),
            task_id.to_string(),
            "--timeout".to_string(),
            timeout_s.to_string(),
            "--interval".to_string(),
            interval_s.to_string(),
        ];
        fetch_remote_json(node, &args, None, &["-o", "ServerAliveInterval=30"])?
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
        if meta.mode == "report" && meta.status == "completed" && !result.output.trim().is_empty() {
            println!("{}", result.output.trim_end());
        }
    }
    Ok(i32::from(!matches!(
        meta.status.as_str(),
        "pr_opened" | "completed"
    )))
}

fn cmd_run(cfg: &Config, args: RunArgs) -> Result<i32> {
    let RunArgs {
        node,
        repo,
        base,
        branch,
        agent,
        mode,
        wait,
        timeout,
        interval,
        json: as_json,
        file,
        task,
    } = args;
    let node = node.unwrap_or_else(|| cfg.delegate_default_node.clone());
    if task.is_some() && file.is_some() {
        bail!("任务描述文本与 -f 不能同时指定");
    }
    if task.is_none() && file.is_none() {
        bail!("必须提供任务描述文本或使用 -f 指定文件");
    }
    let task_text = match file {
        Some(file) if file == "-" => {
            let mut text = String::new();
            std::io::stdin().read_to_string(&mut text)?;
            text
        }
        Some(file) => match fs::read_to_string(&file) {
            Ok(text) => text,
            Err(error) => bail!("无法读取任务文件 {file}: {error}"),
        },
        None => task.unwrap_or_default(),
    };
    if task_text.trim().is_empty() {
        bail!("任务描述不能为空");
    }
    if !matches!(agent.as_str(), "pi" | "omp") {
        bail!("不支持的 --agent: {agent}（仅支持 pi 或 omp）");
    }
    if !matches!(mode.as_str(), "pr" | "report") {
        bail!("不支持的 --mode: {mode}（仅支持 pr 或 report）");
    }

    let auto_repo = repo.is_none();
    let raw_repo = match repo {
        Some(repo) => repo,
        None => derive_local_repo()?,
    };
    let (norm_repo, owner_repo) = normalize_repo(&raw_repo, &mode)?;
    let base = validate_git_ref_name(
        &match base {
            Some(base) => base,
            None => derive_local_base()?,
        },
        "--base",
    )?;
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
        mode: mode.clone(),
        repo: norm_repo.clone(),
        owner_repo: owner_repo.clone(),
        base: base.clone(),
        branch: branch.clone(),
        agent: agent.clone(),
        task: task_text,
    };
    if is_local_node(&node) {
        dispatch_payload(cfg, &payload)?;
    } else {
        let remote_args = vec!["_delegate".to_string(), "dispatch".to_string()];
        let input = serde_json::to_string(&payload)?;
        let output = run_remote_sb(&node, &remote_args, Some(&input), &[])?;
        if !output.status.success() {
            bail!("向节点 {node} 派发任务失败: {}", detail_or_code(&output));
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
            status: "queued",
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

fn cell(value: &str) -> String {
    if value.is_empty() {
        "-".to_string()
    } else {
        value.to_string()
    }
}

fn cmd_ls(cfg: &Config, args: LsArgs) -> Result<i32> {
    let LsArgs {
        node,
        json: as_json,
    } = args;
    let node = node.unwrap_or_else(|| cfg.delegate_default_node.clone());
    let tasks: Vec<TaskMeta> = if is_local_node(&node) {
        list_local_tasks(cfg)
    } else {
        let remote_args = vec!["_delegate".to_string(), "ls".to_string()];
        fetch_remote_json(&node, &remote_args, None, &[])?
    };
    if as_json {
        println!("{}", serde_json::to_string_pretty(&tasks)?);
        return Ok(0);
    }
    let rows: Vec<Vec<String>> = tasks
        .iter()
        .map(|task| {
            let result = if task.mode == "pr" {
                cell(task.pr_url.as_deref().unwrap_or(""))
            } else if task.status == "completed" {
                "report".to_string()
            } else {
                "-".to_string()
            };
            vec![
                cell(&task.id),
                cell(&task.mode),
                cell(&task.status),
                cell(task.reason.as_deref().unwrap_or("")),
                cell(&task.branch),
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

fn print_meta(meta: &TaskMeta) {
    println!("id: {}", meta.id);
    println!("node: {}", meta.node);
    println!("mode: {}", meta.mode);
    println!("repo: {}", meta.repo);
    println!("base: {}", meta.base);
    println!("branch: {}", meta.branch);
    println!("agent: {}", meta.agent);
    println!("status: {}", meta.status);
    if let Some(reason) = meta.reason.as_deref().filter(|value| !value.is_empty()) {
        println!("reason: {reason}");
    }
    if let Some(rc) = meta.agent_rc {
        println!("agent_rc: {rc}");
    }
    if let Some(pr_url) = meta.pr_url.as_deref().filter(|value| !value.is_empty()) {
        println!("pr_url: {pr_url}");
    }
    println!("created_at: {}", meta.created_at);
    if let Some(started_at) = meta.started_at.as_deref().filter(|value| !value.is_empty()) {
        println!("started_at: {started_at}");
    }
    if let Some(finished_at) = meta
        .finished_at
        .as_deref()
        .filter(|value| !value.is_empty())
    {
        println!("finished_at: {finished_at}");
    }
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
        let remote_args = vec![
            "_delegate".to_string(),
            "log".to_string(),
            task_id.to_string(),
        ];
        fetch_remote_json(&node, &remote_args, None, &[])?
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
        timeout,
        interval,
        json: as_json,
    } = args;
    let node = node.unwrap_or_else(|| cfg.delegate_default_node.clone());
    let task_id = validate_task_id(&task_id)?;
    do_wait(cfg, &node, task_id, timeout, interval, as_json)
}

pub fn cmd_delegate(cfg: &Config, _msb: &Msb, command: DelegateCommand) -> Result<i32> {
    match command {
        DelegateCommand::Run(args) => cmd_run(cfg, args),
        DelegateCommand::Wait(args) => cmd_wait(cfg, args),
        DelegateCommand::Ls(args) => cmd_ls(cfg, args),
        DelegateCommand::Log(args) => cmd_log(cfg, args),
    }
}

pub fn cmd_internal(cfg: &Config, msb: &Msb, command: InternalDelegateCommand) -> Result<i32> {
    match command {
        InternalDelegateCommand::Dispatch => {
            let mut input = String::new();
            std::io::stdin().read_to_string(&mut input)?;
            let payload: DispatchPayload = match serde_json::from_str(&input) {
                Ok(payload) => payload,
                Err(error) => bail!("dispatch 参数不是合法 JSON: {error}"),
            };
            println!(
                "{}",
                serde_json::to_string(&dispatch_payload(cfg, &payload)?)?
            );
            Ok(0)
        }
        InternalDelegateCommand::Worker { task_id } => {
            worker::run_worker(cfg, msb, validate_task_id(&task_id)?)
        }
        InternalDelegateCommand::Ls => {
            println!("{}", serde_json::to_string(&list_local_tasks(cfg))?);
            Ok(0)
        }
        InternalDelegateCommand::Log { task_id } => {
            let task_id = validate_task_id(&task_id)?;
            println!("{}", serde_json::to_string(&read_local_log(cfg, task_id)?)?);
            Ok(0)
        }
        InternalDelegateCommand::Wait {
            task_id,
            timeout,
            interval,
        } => {
            let task_id = validate_task_id(&task_id)?;
            let result = wait_local_task(cfg, task_id, timeout, interval)?;
            println!("{}", serde_json::to_string(&result)?);
            Ok(0)
        }
    }
}
