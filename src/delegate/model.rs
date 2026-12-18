use std::fmt;
use std::fs::{self, OpenOptions};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::bail;
use crate::config::Config;
use crate::error::Result;
use crate::runtime::StatusData;
use crate::util::{
    is_executable, random_hex, sha256_hex, utc_compact_stamp, utc_now_iso, write_atomic,
};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DelegateStats {
    pub root_dir: String,
    pub tasks_total: i64,
    pub tasks_running: i64,
    pub tasks_failed: i64,
    pub worktrees: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiskStats {
    pub tasks_bytes: i64,
    pub repos_bytes: i64,
    pub msb_home_bytes: i64,
    pub mise_layer_bytes: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NodeState {
    #[default]
    Ready,
    NotDeployed,
    Unhealthy,
    Unreachable,
}

impl fmt::Display for NodeState {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Ready => "ready",
            Self::NotDeployed => "not_deployed",
            Self::Unhealthy => "unhealthy",
            Self::Unreachable => "unreachable",
        })
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct NodeStatus {
    pub node: String,
    pub reachable: bool,
    #[serde(default)]
    pub state: NodeState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub platform: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub missing_tools: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default)]
    pub vm: Option<StatusData>,
    #[serde(default)]
    pub vm_error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delegate: Option<DelegateStats>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disk: Option<DiskStats>,
}

impl NodeStatus {
    pub fn unreachable(node: &str, error: String) -> Self {
        Self {
            node: node.to_string(),
            state: NodeState::Unreachable,
            error: Some(error),
            ..Self::default()
        }
    }

    pub fn not_deployed(
        node: &str,
        platform: String,
        missing_tools: Vec<String>,
        reason: String,
    ) -> Self {
        Self {
            node: node.to_string(),
            reachable: true,
            state: NodeState::NotDeployed,
            platform: Some(platform),
            missing_tools,
            error: Some(reason),
            ..Self::default()
        }
    }

    pub fn unhealthy(node: &str, platform: Option<String>, reason: String) -> Self {
        Self {
            node: node.to_string(),
            reachable: true,
            state: NodeState::Unhealthy,
            platform,
            error: Some(reason),
            ..Self::default()
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, clap::ValueEnum)]
#[serde(rename_all = "lowercase")]
pub enum AgentKind {
    Pi,
    Omp,
}

impl AgentKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Pi => "pi",
            Self::Omp => "omp",
        }
    }
}

impl fmt::Display for AgentKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, clap::ValueEnum)]
#[serde(rename_all = "lowercase")]
pub enum DelegateMode {
    Pr,
    Report,
}

impl DelegateMode {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Pr => "pr",
            Self::Report => "report",
        }
    }
}

impl fmt::Display for DelegateMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskStatus {
    Queued,
    Running,
    PrOpened,
    Completed,
    Failed,
}

impl TaskStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Running => "running",
            Self::PrOpened => "pr_opened",
            Self::Completed => "completed",
            Self::Failed => "failed",
        }
    }

    pub fn is_terminal(self) -> bool {
        matches!(self, Self::PrOpened | Self::Completed | Self::Failed)
    }

    pub fn is_active(self) -> bool {
        matches!(self, Self::Queued | Self::Running)
    }

    pub fn is_success(self) -> bool {
        matches!(self, Self::PrOpened | Self::Completed)
    }
}

impl fmt::Display for TaskStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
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
    pub mode: DelegateMode,
    pub repo: String,
    pub owner_repo: Option<String>,
    pub base: String,
    pub branch: String,
    pub agent: AgentKind,
    pub status: TaskStatus,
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
    pub mode: DelegateMode,
    pub repo: String,
    pub owner_repo: Option<String>,
    pub base: String,
    pub branch: String,
    pub agent: AgentKind,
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

pub struct LocalTaskEntry {
    pub id: String,
    pub dir: PathBuf,
    pub meta: Option<TaskMeta>,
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

pub fn normalize_repo(url: &str, mode: DelegateMode) -> Result<(String, Option<String>)> {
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
    if mode == DelegateMode::Pr {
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
    write_atomic(path, text.as_bytes())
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

fn read_optional_meta(path: &Path) -> Result<Option<TaskMeta>> {
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    Ok(serde_json::from_str(&text).ok())
}

pub fn iter_local_tasks(cfg: &Config) -> Result<Vec<LocalTaskEntry>> {
    let root = tasks_root(cfg);
    let entries = match fs::read_dir(&root) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error.into()),
    };
    let mut tasks = Vec::new();
    for entry in entries {
        let entry = entry?;
        let dir = entry.path();
        match fs::symlink_metadata(&dir) {
            Ok(metadata) if metadata.is_dir() => {}
            // 任务目录被并发删除时跳过，其余元数据错误照常传播
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error.into()),
            Ok(_) => continue,
        }
        let Ok(id) = entry.file_name().into_string() else {
            continue;
        };
        if validate_task_id(&id).is_err() {
            continue;
        }
        let meta = read_optional_meta(&dir.join("meta.json"))?;
        tasks.push(LocalTaskEntry { id, dir, meta });
    }
    tasks.sort_by(|left, right| left.id.cmp(&right.id));
    Ok(tasks)
}

pub fn list_local_tasks(cfg: &Config) -> Result<Vec<TaskMeta>> {
    let mut items: Vec<TaskMeta> = iter_local_tasks(cfg)?
        .into_iter()
        .filter_map(|entry| entry.meta)
        .collect();
    items.sort_by_key(|item| std::cmp::Reverse((item.created_at.clone(), item.id.clone())));
    Ok(items)
}

pub fn read_local_log(cfg: &Config, task_id: &str) -> Result<TaskLog> {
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

pub fn wait_local_task(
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
    let deadline = Duration::try_from_secs_f64(timeout_s)
        .ok()
        .and_then(|dur| Instant::now().checked_add(dur))
        .ok_or_else(|| {
            crate::error::SbError::msg(format!("秒数超出可表示范围，收到: {timeout_s}"))
        })?;
    let interval = (interval_s.is_finite() && interval_s > 0.0)
        .then(|| Duration::try_from_secs_f64(interval_s).ok())
        .flatten()
        .ok_or_else(|| {
            crate::error::SbError::msg(format!("需要大于 0 的秒数，收到: {interval_s}"))
        })?;
    let min_sleep = Duration::from_millis(50);
    loop {
        let meta: TaskMeta = read_json(&meta_path)?;
        if meta.status.is_terminal() {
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
        let remaining = deadline.saturating_duration_since(Instant::now());
        thread::sleep(interval.min(remaining.max(min_sleep)));
    }
}

fn build_prompt(task_text: &str, mode: DelegateMode, base: &str, branch: &str) -> String {
    let body = task_text.trim_end();
    let footer = if mode == DelegateMode::Pr {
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

pub fn extract_pr_title(prompt_text: &str) -> String {
    for line in prompt_text.lines() {
        let trimmed = line.trim().trim_start_matches('#').trim_start();
        if !trimmed.is_empty() {
            return trimmed.chars().take(70).collect();
        }
    }
    "Delegated task".to_string()
}

pub fn dispatch_payload(cfg: &Config, payload: &DispatchPayload) -> Result<TaskMeta> {
    validate_task_id(&payload.id)?;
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
        mode: payload.mode,
        repo: payload.repo.clone(),
        owner_repo: payload.owner_repo.clone(),
        base: base.clone(),
        branch: branch.clone(),
        agent: payload.agent,
        status: TaskStatus::Queued,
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
            build_prompt(&payload.task, payload.mode, &base, &branch),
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
    let mut command =
        if cfg!(target_os = "macos") && is_executable(Path::new("/usr/bin/caffeinate")) {
            let mut command = Command::new("/usr/bin/caffeinate");
            command.arg("-i").arg(&exe);
            command
        } else {
            Command::new(&exe)
        };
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
