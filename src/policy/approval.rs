use std::fs;
use std::path::Path;

use serde::Serialize;

use crate::config::Config;
use crate::config::yaml::canonical_json;
use crate::error::Result;
use crate::policy::Plan;
use crate::util::sha256_hex;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ApprovalState {
    None,
    Approved,
    Unapproved,
}

pub fn content_hash(path: &Path) -> Result<String> {
    Ok(sha256_hex(&canonical_json(path)?))
}

pub fn state(cfg: &Config, project_root: &str) -> Result<ApprovalState> {
    let path = Path::new(project_root).join(".sandbox.yaml");
    if !path.is_file() {
        return Ok(ApprovalState::None);
    }
    let hash = content_hash(&path)?;
    let approved = Path::new(&cfg.approval_dir()).join(hash).is_file();
    Ok(if approved {
        ApprovalState::Approved
    } else {
        ApprovalState::Unapproved
    })
}

pub fn approve(cfg: &Config, project_root: &str) -> Result<String> {
    let hash = content_hash(&Path::new(project_root).join(".sandbox.yaml"))?;
    fs::create_dir_all(cfg.approval_dir())?;
    fs::File::create(Path::new(&cfg.approval_dir()).join(&hash))?;
    Ok(hash)
}

fn state_text(state: ApprovalState) -> &'static str {
    match state {
        ApprovalState::Approved => "已批准",
        ApprovalState::Unapproved => "未批准，确认以上内容后执行 sb trust",
        ApprovalState::None => "无 .sandbox.yaml，不需要批准",
    }
}

fn section(lines: &mut Vec<String>, title: &str, rows: Vec<String>) {
    lines.push(title.to_string());
    if rows.is_empty() {
        lines.push("  无".to_string());
    } else {
        lines.extend(rows.into_iter().map(|row| format!("  {row}")));
    }
}

pub fn render(cfg: &Config, plan: &Plan) -> Result<String> {
    let project_root = &plan.project_root;
    let mut lines = vec![format!("项目根: {project_root}")];
    if !plan.git_common_dir.is_empty()
        && plan.git_common_dir != *project_root
        && !plan.git_common_dir.starts_with(&format!("{project_root}/"))
    {
        lines.push(format!("git common dir: {}", plan.git_common_dir));
    }
    let paths = plan
        .paths
        .iter()
        .map(|grant| {
            let suffix = if grant.readonly { "（只读）" } else { "" };
            format!("{}{suffix}", grant.path)
        })
        .collect();
    section(&mut lines, "额外路径:", paths);
    let imports = plan
        .imports
        .iter()
        .map(|import| format!("{} → {}", import.src, import.target))
        .collect();
    section(&mut lines, "导入文件:", imports);
    let network = plan
        .network
        .iter()
        .map(|target| {
            let origin = if cfg.ceiling.default_grants.contains(target) {
                "（sb.yaml 默认放行）"
            } else {
                "（项目声明）"
            };
            format!("{target}{origin}")
        })
        .collect();
    section(&mut lines, "放行的私网目标:", network);
    section(&mut lines, "放行的宿主端口:", plan.default_allow.clone());
    let approval_state = state(cfg, project_root)?;
    lines.push(format!("批准状态: {}", state_text(approval_state)));
    Ok(lines.join("\n"))
}
