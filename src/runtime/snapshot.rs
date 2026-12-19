use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use sha2::{Digest, Sha256};

use crate::bail;
use crate::config::Config;
use crate::error::{Result, SbError};
use crate::util::{is_executable, random_hex, real_path, sha256_hex};

const AGENT_WHITELIST: &[&str] = &[
    "settings.json",
    "models.json",
    "keybindings.json",
    "themes",
    "skills",
    "extensions",
];

const EXCLUDED: &[&str] = &["auth.json", "sessions", ".DS_Store", "__pycache__"];
const RETENTION: Duration = Duration::from_secs(7 * 24 * 60 * 60);
const EMBEDDED: &[(&str, &str)] = &[
    (
        "guest-status.sh",
        include_str!("../../guest/guest-status.sh"),
    ),
    ("launcher.sh", include_str!("../../guest/launcher.sh")),
    ("layout.sh", include_str!("../../guest/layout.sh")),
    ("netns.sh", include_str!("../../guest/netns.sh")),
    ("plan.sh", include_str!("../../guest/plan.sh")),
    ("registry.sh", include_str!("../../guest/registry.sh")),
    ("sync-guest.sh", include_str!("../../guest/sync-guest.sh")),
];

const GUEST_ENV: &str = r#"export HOME=/root
export SB_CONFIG_MOUNT=/run/sandbox-config
export SB_CONFIG_DIR="${SB_CONFIG_DIR:-$SB_CONFIG_MOUNT/current}"
export SB_CONTEXTS_DIR=/run/sandbox/contexts
export SB_DATA_DIR=/data
export SB_MISE_LAYER=/opt/sandbox-mise
export XDG_CONFIG_HOME="$SB_DATA_DIR/xdg/config"
export XDG_DATA_HOME="$SB_DATA_DIR/xdg/data"
export XDG_CACHE_HOME="$SB_DATA_DIR/xdg/cache"
export XDG_STATE_HOME="$SB_DATA_DIR/xdg/state"
export SB_MISE_DATA_DIR="$SB_MISE_LAYER/data"
export SB_MISE_CACHE_DIR="$SB_MISE_LAYER/cache"
export MISE_DATA_DIR="$SB_MISE_DATA_DIR"
export MISE_CACHE_DIR="$XDG_CACHE_HOME/mise"
export MISE_STATE_DIR="$XDG_STATE_HOME/mise"
export MISE_SHIMS_DIR="$XDG_DATA_HOME/mise/shims"
export MISE_SYSTEM_CONFIG_FILE="$SB_CONFIG_DIR/mise.toml"
export MISE_GLOBAL_CONFIG_FILE="$SB_DATA_DIR/mise/config.toml"
export GIT_SSL_CAINFO=/etc/ssl/certs/ca-certificates.crt
export PATH="$MISE_SHIMS_DIR:$SB_CONFIG_DIR/bin:/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin${PATH:+:$PATH}"
mkdir -p "$SB_DATA_DIR/mise" "$XDG_DATA_HOME/mise" "$XDG_CACHE_HOME/mise" "$XDG_CONFIG_HOME/mise" "$XDG_STATE_HOME/mise" "$MISE_SHIMS_DIR"
"#;

type Entry = (Vec<u8>, bool);
pub(crate) type Entries = BTreeMap<String, Entry>;

fn excluded(name: &str) -> bool {
    EXCLUDED.contains(&name)
        || name == ".env"
        || name.starts_with(".env.")
        || name.ends_with(".key")
        || name.ends_with(".pem")
}

fn is_broken_symlink(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|metadata| metadata.file_type().is_symlink())
        && !path.exists()
}

fn collect_files(
    path: &Path,
    rel: &str,
    seen: &mut HashSet<String>,
    out: &mut Vec<(String, PathBuf)>,
) -> Result<()> {
    if !seen.insert(real_path(path)) {
        return Ok(());
    }
    if path.is_file() {
        out.push((rel.to_string(), path.to_path_buf()));
        return Ok(());
    }
    if !path.is_dir() {
        return Ok(());
    }
    let mut names = Vec::new();
    for entry in fs::read_dir(path)? {
        names.push(entry?.file_name().to_string_lossy().into_owned());
    }
    names.sort();
    for name in names {
        let child = path.join(&name);
        if excluded(&name) || is_broken_symlink(&child) {
            continue;
        }
        collect_files(&child, &format!("{rel}/{name}"), seen, out)?;
    }
    Ok(())
}

fn collect_agent(home: &Path) -> Result<(BTreeMap<String, Entry>, Vec<String>)> {
    let root = home.join(".pi").join("agent");
    let mut entries = BTreeMap::new();
    let mut declared = Vec::new();
    if !root.is_dir() {
        return Ok((entries, declared));
    }
    let mut seen = HashSet::new();
    for name in AGENT_WHITELIST {
        let src = root.join(name);
        if is_broken_symlink(&src) {
            continue;
        }
        let mut found = Vec::new();
        collect_files(&src, name, &mut seen, &mut found)?;
        for (rel, path) in &found {
            let data = fs::read(path)?;
            entries.insert(format!(".pi/agent/{rel}"), (data, is_executable(path)));
        }
        if !found.is_empty() {
            declared.push(format!(".pi/agent/{name}"));
        }
    }
    declared.sort();
    Ok((entries, declared))
}

fn config_entries(cfg: &Config, source: &Path) -> Result<BTreeMap<String, Entry>> {
    let mut entries = BTreeMap::new();
    entries.insert(
        "guest-env.sh".to_string(),
        (GUEST_ENV.as_bytes().to_vec(), false),
    );

    let mut tool_lines = vec!["[tools]".to_string()];
    for (name, version) in &cfg.tools {
        tool_lines.push(format!(
            "{} = {}",
            serde_json::to_string(name)?,
            serde_json::to_string(version)?
        ));
    }
    entries.insert(
        "mise.toml".to_string(),
        (format!("{}\n", tool_lines.join("\n")).into_bytes(), false),
    );
    entries.insert(
        "post-install.sh".to_string(),
        (b"#!/usr/bin/env bash\nset -euo pipefail\n".to_vec(), true),
    );

    let (agent_entries, declared) = collect_agent(source)?;
    let has_agent = !agent_entries.is_empty();
    entries.extend(agent_entries);
    entries.insert(
        "declared-paths".to_string(),
        (
            declared
                .iter()
                .map(|path| format!("{path}\n"))
                .collect::<String>()
                .into_bytes(),
            false,
        ),
    );
    entries.insert(
        "writable-roots".to_string(),
        (
            if has_agent {
                b".pi\n".to_vec()
            } else {
                Vec::new()
            },
            false,
        ),
    );
    Ok(entries)
}

fn runtime_entries() -> Result<BTreeMap<String, Entry>> {
    let mut entries = BTreeMap::new();
    if let Some(dir) = std::env::var_os("SB_GUEST_DIR")
        && !dir.is_empty()
    {
        let dir = PathBuf::from(dir);
        if !dir.is_dir() {
            bail!("找不到 guest 脚本目录: {}", dir.display());
        }
        let mut names = Vec::new();
        for entry in fs::read_dir(&dir)? {
            let name = entry?.file_name().to_string_lossy().into_owned();
            if name.ends_with(".sh") {
                names.push(name);
            }
        }
        names.sort();
        for name in names {
            let data = fs::read(dir.join(&name))?;
            entries.insert(name, (data, true));
        }
        return Ok(entries);
    }
    for (name, content) in EMBEDDED {
        entries.insert((*name).to_string(), (content.as_bytes().to_vec(), true));
    }
    Ok(entries)
}

fn chmod_dirs(root: &Path) -> Result<()> {
    fs::set_permissions(root, fs::Permissions::from_mode(0o755))?;
    for entry in fs::read_dir(root)? {
        let entry = entry?;
        if entry.file_type()?.is_dir() {
            chmod_dirs(&entry.path())?;
        }
    }
    Ok(())
}

fn populate(tmp: &Path, entries: &BTreeMap<String, Entry>) -> Result<()> {
    for (rel, (data, executable)) in entries {
        let destination = tmp.join(rel);
        if let Some(parent) = destination.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(&destination, data)?;
        let mode = if *executable { 0o755 } else { 0o644 };
        fs::set_permissions(&destination, fs::Permissions::from_mode(mode))?;
    }
    chmod_dirs(tmp)
}

pub(crate) fn version(entries: &Entries) -> String {
    let mut hasher = Sha256::new();
    for (rel, (data, executable)) in entries {
        hasher.update(rel.as_bytes());
        hasher.update(b"\0");
        hasher.update(if *executable { b"1" } else { b"0" });
        hasher.update(sha256_hex(data).as_bytes());
        hasher.update(b"\n");
    }
    let digest = format!("{:x}", hasher.finalize());
    format!("v-{}", &digest[..16])
}

fn publish_versioned(root_dir: &str, entries: &Entries) -> Result<String> {
    let version = version(entries);

    let root = Path::new(root_dir);
    let current = root.join("current");
    let version_dir = root.join(&version);
    fs::create_dir_all(root)?;

    let current_is_version = fs::symlink_metadata(&current)
        .is_ok_and(|metadata| metadata.file_type().is_symlink())
        && fs::read_link(&current).is_ok_and(|target| target == Path::new(&version));
    if !(version_dir.is_dir() && current_is_version) {
        let token = random_hex(6);
        let tmp = root.join(format!(".{version}.tmp.{}.{token}", std::process::id()));
        fs::create_dir(&tmp)?;
        if let Err(error) = populate(&tmp, entries) {
            let _ = fs::remove_dir_all(&tmp);
            return Err(error);
        }
        if version_dir.is_dir() {
            let _ = fs::remove_dir_all(&tmp);
        } else if let Err(error) = fs::rename(&tmp, &version_dir) {
            let _ = fs::remove_dir_all(&tmp);
            if !version_dir.is_dir() {
                return Err(error.into());
            }
        }

        let link = root.join(format!(".current.new.{}.{token}", std::process::id()));
        let linked =
            std::os::unix::fs::symlink(&version, &link).and_then(|()| fs::rename(&link, &current));
        if linked.is_err() {
            let _ = fs::remove_file(&link);
        }
        linked?;
    }

    if let Some(cutoff) = SystemTime::now().checked_sub(RETENTION) {
        for entry in fs::read_dir(root)? {
            let entry = entry?;
            let name = entry.file_name().to_string_lossy().into_owned();
            if !name.starts_with("v-") || name == version {
                continue;
            }
            let path = entry.path();
            let Ok(metadata) = fs::symlink_metadata(&path) else {
                continue;
            };
            if !metadata.is_dir() {
                continue;
            }
            if metadata.modified().is_ok_and(|modified| modified < cutoff) {
                let _ = fs::remove_dir_all(&path);
            }
        }
    }
    Ok(root_dir.to_string())
}

pub(crate) fn check_external_publish(cfg: &Config) -> Result<()> {
    let current = Path::new(&cfg.publish_dir).join("current");
    if !current.is_dir() {
        return Err(SbError::msg(format!(
            "沙箱配置尚未发布：{} 不存在，请先发布沙箱配置",
            current.display()
        )));
    }
    Ok(())
}

pub(crate) fn portable(cfg: &Config) -> Result<Entries> {
    if !cfg.external_publish {
        return config_entries(cfg, Path::new(&cfg.home));
    }
    let source = Path::new(&cfg.publish_dir).join("current").canonicalize()?;
    let mut entries = config_entries(cfg, &source)?;
    if cfg.tools.is_empty() {
        let file = source.join("mise.toml");
        let mut table: toml::Table = toml::from_str(&fs::read_to_string(file)?)
            .map_err(|_| SbError::msg("无法读取已发布的 mise 工具清单"))?;
        table.retain(|key, _| key == "tools");
        let text = toml::to_string(&table).map_err(|_| SbError::msg("无法生成通用工具清单"))?;
        entries.insert("mise.toml".into(), (text.into_bytes(), false));
    }
    Ok(entries)
}

pub(crate) fn delegated_root(cfg: &Config) -> String {
    format!("{}/delegate-config", cfg.msb_home)
}

pub(crate) fn receive(cfg: &Config, expected: &str, entries: &Entries) -> Result<()> {
    if cfg.external_publish || version(entries) != expected {
        bail!("远端快照来源或版本不匹配");
    }
    for rel in entries.keys() {
        if rel
            .split('/')
            .any(|part| matches!(part, "" | "." | "..") || excluded(part))
        {
            bail!("无效的快照相对路径");
        }
    }
    publish_versioned(&delegated_root(cfg), entries)?;
    Ok(())
}

pub(crate) fn check_version(cfg: &Config, version: &str) -> Result<()> {
    let Some(hash) = version.strip_prefix("v-") else {
        bail!("无效的快照版本");
    };
    if hash.len() != 16 || !hash.bytes().all(|b| b.is_ascii_hexdigit()) {
        bail!("无效的快照版本");
    }
    let dir = Path::new(&delegated_root(cfg)).join(version);
    if !dir.is_dir() || dir.is_symlink() {
        bail!("远端缺少指定快照，请重新派发");
    }
    Ok(())
}

pub fn ensure_published(cfg: &Config) -> Result<String> {
    if let Some(version) = &cfg.snapshot_version {
        check_version(cfg, version)?;
        return Ok(cfg.publish_dir.clone());
    }
    if cfg.external_publish {
        check_external_publish(cfg)?;
        return Ok(cfg.publish_dir.clone());
    }
    publish_versioned(
        &cfg.publish_dir,
        &config_entries(cfg, Path::new(&cfg.home))?,
    )
}

pub fn ensure_runtime(cfg: &Config) -> Result<String> {
    publish_versioned(&cfg.runtime_dir, &runtime_entries()?)
}
