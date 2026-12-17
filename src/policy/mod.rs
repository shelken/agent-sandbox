pub mod approval;

use std::collections::BTreeSet;
use std::path::Path;
use std::process::Command;

use serde::{Deserialize, Serialize};

use crate::bail;
use crate::config::ceiling::{Ceiling, expand_path, under, valid_ip_or_port};
use crate::config::yaml::load_as;
use crate::error::Result;
use crate::util::real_path;

#[derive(Deserialize, Default)]
#[serde(default)]
struct SandboxYaml {
    imports: Vec<RawImport>,
    network: Vec<String>,
    paths: Vec<RawPath>,
}

#[derive(Deserialize)]
struct RawImport {
    src: String,
    target: String,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum RawPath {
    Simple(String),
    Detailed(DetailedPath),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DetailedPath {
    path: String,
    #[serde(default)]
    readonly: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct Import {
    pub src: String,
    pub target: String,
    pub dir: String,
    pub stage: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct PathGrant {
    pub path: String,
    pub readonly: bool,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Plan {
    pub project_root: String,
    pub git_common_dir: String,
    pub imports: Vec<Import>,
    pub network: Vec<String>,
    pub paths: Vec<PathGrant>,
    pub default_allow: Vec<String>,
}

fn git_line(cwd: &str, args: &[&str]) -> Option<String> {
    let output = Command::new("git")
        .arg("-C")
        .arg(cwd)
        .args(args)
        .output()
        .ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).trim().to_string())
}

fn under_any(roots: &[String], path: &str) -> bool {
    roots.iter().any(|root| under(root, path))
}

fn roots_text(ceiling: &Ceiling) -> String {
    if ceiling.mount_roots.is_empty() {
        "（无）".to_string()
    } else {
        ceiling.mount_roots.join("、")
    }
}

pub fn resolve_plan(cwd: &str, ceiling: &Ceiling, home: &str, config_source: &str) -> Result<Plan> {
    let allowed_roots: Vec<String> = ceiling
        .mount_roots
        .iter()
        .filter(|root| Path::new(root).is_dir())
        .map(|root| real_path(Path::new(root)))
        .collect();
    let in_git = git_line(cwd, &["rev-parse", "--is-inside-work-tree"]).is_some();
    let root = if in_git {
        git_line(cwd, &["rev-parse", "--show-toplevel"]).unwrap_or_else(|| cwd.to_string())
    } else {
        cwd.to_string()
    };
    let project_root = real_path(Path::new(&root));
    if !under_any(&allowed_roots, &project_root) {
        bail!(
            "当前项目根目录 {project_root} 超出沙箱能力上限 (未落在 {config_source} 的 mount_roots 挂载根内)；允许的挂载根: {}",
            roots_text(ceiling)
        );
    }
    let mut git_common_dir = String::new();
    if in_git
        && let Some(raw) =
            git_line(cwd, &["rev-parse", "--git-common-dir"]).filter(|raw| !raw.is_empty())
    {
        git_common_dir = real_path(&Path::new(cwd).join(raw));
    }
    if !git_common_dir.is_empty()
        && !under(&project_root, &git_common_dir)
        && !under_any(&allowed_roots, &git_common_dir)
    {
        bail!(
            "worktree 的 git common dir {git_common_dir} 超出沙箱能力上限 (未落在 {config_source} 的 mount_roots 挂载根内)；允许的挂载根: {}",
            roots_text(ceiling)
        );
    }
    let project_config = Path::new(&project_root).join(".sandbox.yaml");
    let project = if project_config.is_file() {
        load_as::<SandboxYaml>(&project_config)?
    } else {
        SandboxYaml::default()
    };
    let imports = resolve_imports(project.imports, &project_root, home)?;
    let paths = resolve_paths(project.paths, &project_root, home, &allowed_roots)?;
    let mut network = project.network;
    for target in &network {
        if !valid_ip_or_port(target) {
            bail!(".sandbox.yaml 的 network 只接受 IP 或 IP:端口: {target}");
        }
    }
    if !ceiling.default_grants.is_empty() {
        network.extend(ceiling.default_grants.iter().cloned());
        network.sort();
        network.dedup();
    }
    Ok(Plan {
        project_root,
        git_common_dir,
        imports,
        network,
        paths,
        default_allow: ceiling.default_allow.clone(),
    })
}

fn valid_import_target(target: &str) -> bool {
    let Some(rest) = target
        .strip_prefix("~/")
        .or_else(|| target.strip_prefix('/'))
    else {
        return false;
    };
    !rest.is_empty()
        && !rest.starts_with('/')
        && !target.ends_with('/')
        && !format!("/{target}/").contains("/../")
        && rest.contains('/')
}

fn resolve_imports(items: Vec<RawImport>, project_root: &str, home: &str) -> Result<Vec<Import>> {
    let mut imports = Vec::with_capacity(items.len());
    let mut seen = BTreeSet::new();
    for item in items {
        if item.src.is_empty() || item.target.is_empty() {
            bail!(".sandbox.yaml 的 imports 每项都要写 src 与 target");
        }
        if !valid_import_target(&item.target) {
            bail!(
                "imports 的 target 必须以 ~/ 或 / 开头、不含 ..、位于某个子目录内: {}",
                item.target
            );
        }
        let mut src_path = expand_path(&item.src, home);
        if !src_path.starts_with('/') {
            src_path = format!("{project_root}/{src_path}");
        }
        if !Path::new(&src_path).is_file() {
            bail!(".sandbox.yaml 中声明的导入文件不存在: {src_path}");
        }
        if !seen.insert(item.target.clone()) {
            bail!("imports 的 target 重复: {}", item.target);
        }
        let dir = item
            .target
            .rsplit_once('/')
            .map_or_else(|| item.target.clone(), |(prefix, _)| prefix.to_string());
        imports.push(Import {
            src: real_path(Path::new(&src_path)),
            target: item.target,
            dir,
            stage: 0,
        });
    }
    let dirs: Vec<String> = imports
        .iter()
        .map(|import| import.dir.clone())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    for import in &mut imports {
        import.stage = dirs
            .iter()
            .position(|dir| *dir == import.dir)
            .unwrap_or_default();
    }
    Ok(imports)
}

fn resolve_paths(
    items: Vec<RawPath>,
    project_root: &str,
    home: &str,
    allowed_roots: &[String],
) -> Result<Vec<PathGrant>> {
    let mut grants = Vec::with_capacity(items.len());
    for item in items {
        let (raw_path, readonly) = match item {
            RawPath::Simple(text) => match text.strip_suffix(":ro") {
                Some(path) => (path.to_string(), true),
                None => (text, false),
            },
            RawPath::Detailed(detail) => (detail.path, detail.readonly),
        };
        let mut path = expand_path(&raw_path, home);
        if !path.starts_with('/') {
            path = format!("{project_root}/{path}");
        }
        if !Path::new(&path).exists() {
            bail!(".sandbox.yaml 中声明的额外路径不存在: {path}");
        }
        let real = real_path(Path::new(&path));
        if !under_any(allowed_roots, &real) {
            bail!(".sandbox.yaml 中额外路径 {real} 超出能力上限 (未落在 mount_roots 内)");
        }
        grants.push(PathGrant {
            path: real,
            readonly,
        });
    }
    Ok(grants)
}

pub fn to_json(plan: &Plan) -> Result<String> {
    Ok(serde_json::to_string(plan)?)
}
