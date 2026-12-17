use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use clap::{Args, Subcommand};
use serde::{Deserialize, Serialize, Serializer};

use crate::bail;
use crate::config::Config;
use crate::error::Result;
use crate::runtime::locks::{FileLock, LockError};
use crate::runtime::msb::Msb;
use crate::runtime::{self, StatusData};
use crate::util::real_path;

use super::{
    TaskMeta, detail_or_code, format_table, is_local_node, local_short_hostname, lock_path,
    parse_iso_timestamp, parse_nonneg_f64, read_json, repo_cache_path, run_remote_sb, tasks_root,
    validate_task_id,
};

#[derive(Args)]
pub struct NodesArgs {
    #[arg(long, help = "目标节点（默认本机与配置的全部节点）")]
    node: Option<String>,

    #[arg(long, help = "以 JSON 输出结果")]
    json: bool,
}

#[derive(Args)]
pub struct GcArgs {
    #[arg(long, help = "目标节点（默认配置的 defaultNode，传 local 清理本机）")]
    node: Option<String>,

    #[arg(
        long,
        default_value_t = 7.0,
        value_parser = parse_nonneg_f64,
        help = "保留最近多少天内的任务"
    )]
    days: f64,

    #[arg(long, help = "同时清理未被引用的仓库缓存")]
    all_repos: bool,

    #[arg(long, help = "只统计将释放的空间，不实际删除")]
    dry_run: bool,

    #[arg(long, help = "以 JSON 输出结果")]
    json: bool,
}

#[derive(Subcommand)]
pub enum InternalNodeCommand {
    Status,
    Gc {
        #[arg(long, default_value_t = 7.0, value_parser = parse_nonneg_f64)]
        days: f64,

        #[arg(long)]
        all_repos: bool,

        #[arg(long)]
        dry_run: bool,
    },
}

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

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NodeStatus {
    pub node: String,
    pub reachable: bool,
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
    fn unreachable(node: &str, error: String) -> Self {
        Self {
            node: node.to_string(),
            reachable: false,
            error: Some(error),
            vm: None,
            vm_error: None,
            delegate: None,
            disk: None,
        }
    }
}

fn serialize_days<SerializerType>(
    days: &f64,
    serializer: SerializerType,
) -> std::result::Result<SerializerType::Ok, SerializerType::Error>
where
    SerializerType: Serializer,
{
    if days.fract() == 0.0 && days.abs() <= i64::MAX as f64 {
        serializer.serialize_i64(*days as i64)
    } else {
        serializer.serialize_f64(*days)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GcSummary {
    pub node: String,
    pub dry_run: bool,
    #[serde(serialize_with = "serialize_days")]
    pub days: f64,
    pub removed_tasks: Vec<String>,
    pub removed_repos: Vec<String>,
    pub reclaimed_bytes: i64,
}

fn dir_size_bytes(path: &Path) -> i64 {
    if !path.exists() {
        return 0;
    }
    let mut total = 0;
    let mut stack = vec![path.to_path_buf()];
    while let Some(current) = stack.pop() {
        let Ok(entries) = fs::read_dir(&current) else {
            continue;
        };
        for entry in entries.flatten() {
            let Ok(metadata) = fs::symlink_metadata(entry.path()) else {
                continue;
            };
            if metadata.is_dir() {
                stack.push(entry.path());
            } else {
                total += metadata.len() as i64;
            }
        }
    }
    total
}

fn format_bytes(num_bytes: i64) -> String {
    let mut value = num_bytes.max(0) as f64;
    for unit in ["B", "K", "M", "G", "T"] {
        if value < 1024.0 || unit == "T" {
            if unit == "B" {
                return format!("{}B", value as i64);
            }
            return format!("{value:.1}{unit}");
        }
        value /= 1024.0;
    }
    format!("{num_bytes}B")
}

fn format_days(days: f64) -> String {
    if days.fract() == 0.0 && days.abs() <= i64::MAX as f64 {
        (days as i64).to_string()
    } else {
        days.to_string()
    }
}

fn text_or_dash(text: &str) -> String {
    if text.is_empty() {
        "-".to_string()
    } else {
        text.to_string()
    }
}

pub fn collect_local_node(cfg: &Config, msb: &Msb, node_name: &str) -> Result<NodeStatus> {
    let (vm, vm_error) = match runtime::status_data(cfg, msb) {
        Ok(data) => (Some(data), None),
        Err(error) => (None, Some(error.to_string())),
    };

    let task_root = tasks_root(cfg);
    let mut delegate = DelegateStats {
        root_dir: cfg.delegate_root_dir.clone(),
        tasks_total: 0,
        tasks_running: 0,
        tasks_failed: 0,
        worktrees: 0,
    };
    if let Ok(entries) = fs::read_dir(&task_root) {
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_dir() {
                continue;
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            if validate_task_id(&name).is_err() {
                continue;
            }
            delegate.tasks_total += 1;
            if path.join("work").is_dir() {
                delegate.worktrees += 1;
            }
            let Ok(meta) = read_json::<TaskMeta>(&path.join("meta.json")) else {
                continue;
            };
            match meta.status.as_str() {
                "queued" | "running" => delegate.tasks_running += 1,
                "failed" => delegate.tasks_failed += 1,
                _ => {}
            }
        }
    }

    let repos_root = Path::new(&cfg.delegate_root_dir).join("repos");
    let disk = DiskStats {
        tasks_bytes: dir_size_bytes(&task_root),
        repos_bytes: dir_size_bytes(&repos_root),
        msb_home_bytes: dir_size_bytes(Path::new(&cfg.msb_home)),
        mise_layer_bytes: dir_size_bytes(Path::new(&cfg.mise_host_dir)),
    };
    Ok(NodeStatus {
        node: node_name.to_string(),
        reachable: true,
        error: None,
        vm,
        vm_error,
        delegate: Some(delegate),
        disk: Some(disk),
    })
}

fn query_remote_node(node: &str) -> NodeStatus {
    let args = vec!["_node".to_string(), "status".to_string()];
    let output = match run_remote_sb(node, &args, None, &["-o", "ConnectTimeout=5"]) {
        Ok(output) => output,
        Err(error) => return NodeStatus::unreachable(node, error.to_string()),
    };
    if !output.status.success() {
        return NodeStatus::unreachable(node, detail_or_code(&output));
    }
    match serde_json::from_slice::<NodeStatus>(&output.stdout) {
        Ok(mut status) => {
            status.node = node.to_string();
            status.reachable = true;
            status
        }
        Err(error) => NodeStatus::unreachable(node, format!("无效 JSON: {error}")),
    }
}

fn find_bare_repos(repos_root: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    if !repos_root.is_dir() {
        return found;
    }
    let mut stack = vec![repos_root.to_path_buf()];
    while let Some(current) = stack.pop() {
        let Ok(entries) = fs::read_dir(&current) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(metadata) = fs::symlink_metadata(&path) else {
                continue;
            };
            if !metadata.is_dir() {
                continue;
            }
            if entry.file_name().to_string_lossy().ends_with(".git") {
                found.push(path);
            } else {
                stack.push(path);
            }
        }
    }
    found.sort();
    found
}

fn relative_path(path: &Path, root: &Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .to_string_lossy()
        .into_owned()
}

fn task_repo_path(cfg: &Config, meta: &TaskMeta) -> Option<PathBuf> {
    if meta.repo.is_empty() {
        return None;
    }
    let owner_repo = meta.owner_repo.as_deref().filter(|value| !value.is_empty());
    Some(repo_cache_path(
        &cfg.delegate_root_dir,
        &meta.repo,
        owner_repo,
    ))
}

fn task_timestamp(path: &Path, meta: Option<&TaskMeta>, now: f64) -> f64 {
    meta.and_then(|meta| meta.finished_at.as_deref())
        .and_then(parse_iso_timestamp)
        .or_else(|| meta.and_then(|meta| parse_iso_timestamp(&meta.created_at)))
        .or_else(|| {
            fs::metadata(path)
                .ok()
                .and_then(|metadata| metadata.modified().ok())
                .and_then(|modified| modified.duration_since(UNIX_EPOCH).ok())
                .map(|duration| duration.as_secs_f64())
        })
        .unwrap_or(now)
}

pub fn gc_local(
    cfg: &Config,
    days: f64,
    all_repos: bool,
    dry_run: bool,
    node_name: &str,
) -> Result<GcSummary> {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs_f64())
        .unwrap_or(0.0);
    let max_age_seconds = days * 86_400.0;
    let task_root = tasks_root(cfg);
    let repos_root = Path::new(&cfg.delegate_root_dir).join("repos");
    let mut removed_tasks: Vec<String> = Vec::new();
    let mut removed_repos: Vec<String> = Vec::new();
    let mut reclaimed_bytes: i64 = 0;
    let mut referenced_repos: HashSet<String> = HashSet::new();

    if task_root.is_dir() {
        let mut entries: Vec<_> = fs::read_dir(&task_root)?.flatten().collect();
        entries.sort_by_key(|entry| entry.file_name());
        for entry in entries {
            let path = entry.path();
            let Ok(metadata) = fs::symlink_metadata(&path) else {
                continue;
            };
            if !metadata.is_dir() {
                continue;
            }
            let task_id = entry.file_name().to_string_lossy().into_owned();
            if validate_task_id(&task_id).is_err() {
                continue;
            }
            let meta = read_json::<TaskMeta>(&path.join("meta.json")).ok();
            let status = meta.as_ref().map(|meta| meta.status.as_str()).unwrap_or("");
            let bare_path = meta.as_ref().and_then(|meta| task_repo_path(cfg, meta));

            if matches!(status, "queued" | "running") {
                if let Some(bare) = &bare_path {
                    referenced_repos.insert(real_path(bare));
                }
                continue;
            }

            let timestamp = task_timestamp(&path, meta.as_ref(), now);
            let mut eligible = days == 0.0 || (now - timestamp) > max_age_seconds;
            let meta_missing = meta.is_none();
            if meta_missing && (now - timestamp) < 60.0 {
                eligible = false;
            }
            if !eligible {
                if let Some(bare) = &bare_path {
                    referenced_repos.insert(real_path(bare));
                }
                continue;
            }

            let task_bytes = dir_size_bytes(&path);
            if !dry_run {
                let work_dir = path.join("work");
                if work_dir.is_dir()
                    && let Some(bare) = &bare_path
                    && bare.is_dir()
                {
                    match FileLock::acquire(&lock_path(bare), Duration::from_secs(30)) {
                        Ok(_lock) => {
                            let bare_text = bare.to_string_lossy().into_owned();
                            let work_text = work_dir.to_string_lossy().into_owned();
                            Command::new("git")
                                .args([
                                    "-C", &bare_text, "worktree", "remove", "--force", &work_text,
                                ])
                                .output()?;
                            if let Some(branch) = meta
                                .as_ref()
                                .map(|meta| meta.branch.as_str())
                                .filter(|branch| !branch.is_empty())
                            {
                                Command::new("git")
                                    .args(["-C", &bare_text, "branch", "-D", branch])
                                    .output()?;
                            }
                        }
                        Err(LockError::Timeout) => {
                            referenced_repos.insert(real_path(bare));
                            continue;
                        }
                        Err(LockError::Io(error)) => return Err(error),
                    }
                }
                fs::remove_dir_all(&path)?;
            }
            reclaimed_bytes += task_bytes;
            removed_tasks.push(task_id);
        }
    }

    let bare_repos = find_bare_repos(&repos_root);
    if !dry_run {
        for bare in &bare_repos {
            match FileLock::acquire(&lock_path(bare), Duration::from_secs(0)) {
                Ok(_lock) => {
                    let bare_text = bare.to_string_lossy().into_owned();
                    Command::new("git")
                        .args(["-C", &bare_text, "worktree", "prune"])
                        .output()?;
                }
                Err(LockError::Timeout) => continue,
                Err(LockError::Io(error)) => return Err(error),
            }
        }
    }

    if all_repos {
        for bare in &bare_repos {
            if referenced_repos.contains(&real_path(bare)) {
                continue;
            }
            if dry_run {
                reclaimed_bytes += dir_size_bytes(bare);
                removed_repos.push(relative_path(bare, &repos_root));
                continue;
            }
            match FileLock::acquire(&lock_path(bare), Duration::from_secs(0)) {
                Ok(_lock) => {
                    if !bare.is_dir() {
                        continue;
                    }
                    reclaimed_bytes += dir_size_bytes(bare);
                    fs::remove_dir_all(bare)?;
                    removed_repos.push(relative_path(bare, &repos_root));
                }
                Err(LockError::Timeout) => continue,
                Err(LockError::Io(error)) => return Err(error),
            }
        }
    }

    Ok(GcSummary {
        node: node_name.to_string(),
        dry_run,
        days,
        removed_tasks,
        removed_repos,
        reclaimed_bytes,
    })
}

pub fn cmd_nodes(cfg: &Config, msb: &Msb, args: NodesArgs) -> Result<i32> {
    let NodesArgs {
        node: target_node,
        json: as_json,
    } = args;

    let targets: Vec<String> = match target_node {
        Some(node) => vec![node],
        None => {
            let local_name = local_short_hostname();
            let mut targets = vec!["local".to_string()];
            let mut seen = HashSet::from(["local".to_string(), local_name]);
            for node in &cfg.delegate_nodes {
                if seen.insert(node.clone()) {
                    targets.push(node.clone());
                }
            }
            targets
        }
    };

    let results: Vec<NodeStatus> = targets
        .iter()
        .map(|node| {
            if is_local_node(node) {
                collect_local_node(cfg, msb, node)
            } else {
                Ok(query_remote_node(node))
            }
        })
        .collect::<Result<Vec<_>>>()?;

    if as_json {
        println!("{}", serde_json::to_string_pretty(&results)?);
        return Ok(0);
    }

    let mut rows: Vec<Vec<String>> = Vec::new();
    for item in &results {
        let name = item.node.clone();
        if !item.reachable {
            let mut row = vec![name.clone(), "no".to_string()];
            row.extend(std::iter::repeat_n("-".to_string(), 6));
            rows.push(row);
            if let Some(error) = item.error.as_deref().filter(|error| !error.is_empty()) {
                eprintln!("[sb] 节点 {name} 不可达: {error}");
            }
            continue;
        }
        let (vm_status, spec, context) = match item.vm.as_ref() {
            Some(vm) => {
                let status = text_or_dash(&vm.status);
                let cpus = text_or_dash(&vm.cpus);
                let memory = text_or_dash(&vm.memory);
                let spec = if cpus != "-" || memory != "-" {
                    format!("{cpus}c/{memory}")
                } else {
                    "-".to_string()
                };
                (status, spec, text_or_dash(&vm.busy_label))
            }
            None => ("error".to_string(), "-".to_string(), "-".to_string()),
        };
        let tasks_column = match item.delegate.as_ref() {
            Some(delegate) => format!("{}/{}", delegate.tasks_running, delegate.tasks_total),
            None => "0/0".to_string(),
        };
        let delegate_disk = match item.disk.as_ref() {
            Some(disk) => format_bytes(disk.tasks_bytes + disk.repos_bytes),
            None => format_bytes(0),
        };
        let vm_disk = match item.disk.as_ref() {
            Some(disk) => format_bytes(disk.msb_home_bytes + disk.mise_layer_bytes),
            None => format_bytes(0),
        };
        rows.push(vec![
            name,
            "yes".to_string(),
            vm_status,
            spec,
            context,
            tasks_column,
            delegate_disk,
            vm_disk,
        ]);
    }
    println!(
        "{}",
        format_table(
            &[
                "NODE",
                "REACHABLE",
                "VM",
                "SPEC",
                "CTX",
                "TASKS(RUN/ALL)",
                "DELEGATE_DISK",
                "VM_DISK",
            ],
            &rows
        )
    );
    Ok(0)
}

pub fn cmd_gc(cfg: &Config, _msb: &Msb, args: GcArgs) -> Result<i32> {
    let GcArgs {
        node,
        days,
        all_repos,
        dry_run,
        json: as_json,
    } = args;
    let node = node.unwrap_or_else(|| cfg.delegate_default_node.clone());

    let summary = if is_local_node(&node) {
        gc_local(cfg, days, all_repos, dry_run, &node)?
    } else {
        let mut remote_args = vec![
            "_node".to_string(),
            "gc".to_string(),
            "--days".to_string(),
            format_days(days),
        ];
        if all_repos {
            remote_args.push("--all-repos".to_string());
        }
        if dry_run {
            remote_args.push("--dry-run".to_string());
        }
        let output = run_remote_sb(&node, &remote_args, None, &[])?;
        if !output.status.success() {
            bail!("节点 {node} 执行 gc 失败: {}", detail_or_code(&output));
        }
        let mut remote_summary: GcSummary = match serde_json::from_slice(&output.stdout) {
            Ok(summary) => summary,
            Err(error) => bail!("节点 {node} 返回了无效 JSON: {error}"),
        };
        remote_summary.node = node.clone();
        remote_summary
    };

    if as_json {
        println!("{}", serde_json::to_string_pretty(&summary)?);
        return Ok(0);
    }

    let prefix = if summary.dry_run { "[dry-run] " } else { "" };
    let outcome = if summary.dry_run {
        "清理汇总"
    } else {
        "清理完成"
    };
    let reclaimed = if summary.dry_run {
        "预计释放"
    } else {
        "释放"
    };
    let days_label = format_days(days);
    println!(
        "{prefix}节点 {} {outcome} (保留 {days_label} 天内任务): 任务 {} 个, 仓库缓存 {} 个, {reclaimed} {}",
        summary.node,
        summary.removed_tasks.len(),
        summary.removed_repos.len(),
        format_bytes(summary.reclaimed_bytes)
    );
    if !summary.removed_tasks.is_empty() {
        println!("任务: {}", summary.removed_tasks.join(", "));
    }
    if !summary.removed_repos.is_empty() {
        println!("仓库: {}", summary.removed_repos.join(", "));
    }
    Ok(0)
}

pub fn cmd_internal(cfg: &Config, msb: &Msb, command: InternalNodeCommand) -> Result<i32> {
    match command {
        InternalNodeCommand::Status => {
            let data = collect_local_node(cfg, msb, &local_short_hostname())?;
            println!("{}", serde_json::to_string(&data)?);
            Ok(0)
        }
        InternalNodeCommand::Gc {
            days,
            all_repos,
            dry_run,
        } => {
            let summary = gc_local(cfg, days, all_repos, dry_run, &local_short_hostname())?;
            println!("{}", serde_json::to_string(&summary)?);
            Ok(0)
        }
    }
}
