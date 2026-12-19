pub mod ceiling;
pub mod yaml;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::Deserialize;
use serde_json::Value;

use ceiling::{Ceiling, RawCeiling, ensure_non_empty, expand_path};
use yaml::load_as;

use crate::bail;
use crate::error::{Result, SbError};

pub const VM_NAME: &str = "sb-main";
pub const RUNTIME_MOUNT: &str = "/opt/sb/runtime";
pub const GUEST_LAUNCHER: &str = "/opt/sb/runtime/current/launcher.sh";
pub const GUEST_STATUS: &str = "/opt/sb/runtime/current/guest-status.sh";
pub const GUEST_SYNC: &str = "/opt/sb/runtime/current/sync-guest.sh";
pub const GUEST_CONFIG_MOUNT: &str = "/run/sandbox-config";
pub const GUEST_CONTEXTS_DIR: &str = "/run/sandbox/contexts";
pub const GUEST_DATA_DIR: &str = "/data";
pub const MISE_GUEST_MOUNT: &str = "/opt/sandbox-mise";

#[derive(Deserialize, Default)]
#[serde(default)]
struct RawMise {
    host_dir: Option<String>,
    url_replacements_file: Option<String>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct RawDelegate {
    default_node: Option<String>,
    nodes: Option<Vec<String>>,
    root_dir: Option<String>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct RawConfig {
    #[serde(flatten)]
    ceiling: RawCeiling,
    mount_nix_store: Option<bool>,
    publish_dir: Option<Value>,
    msb_home: Option<String>,
    msb_config: Option<String>,
    mise: Option<RawMise>,
    delegate: Option<RawDelegate>,
    host_credentials: Option<bool>,
    host_secret_files: Option<BTreeMap<String, String>>,
    snapshot_cmd: Option<Vec<String>>,
    npm_rc_file: Option<String>,
    tools: Option<BTreeMap<String, String>>,
}

#[derive(Debug, Clone)]
pub struct Config {
    pub msb_home: String,
    pub msb_config: String,
    pub publish_dir: String,
    pub runtime_dir: String,
    pub config_source: String,
    pub external_publish: bool,
    pub(crate) snapshot_version: Option<String>,
    pub mount_nix_store: bool,
    pub mise_host_dir: String,
    pub mise_url_replacements_file: String,
    pub npm_rc_file: String,
    pub host_credentials: bool,
    pub host_secret_files: BTreeMap<String, String>,
    pub snapshot_cmd: Vec<String>,
    pub delegate_default_node: String,
    pub delegate_nodes: Vec<String>,
    pub delegate_root_dir: String,
    pub tools: BTreeMap<String, String>,
    pub home: String,
    pub ceiling: Ceiling,
}

fn string_map(
    raw: Option<BTreeMap<String, String>>,
    label: &str,
    home: &str,
    expand: bool,
) -> Result<BTreeMap<String, String>> {
    let mut out = BTreeMap::new();
    for (key, value) in raw.unwrap_or_default() {
        if key.is_empty() {
            bail!("{label} 的键不能为空");
        }
        let value = if expand {
            expand_path(&value, home)
        } else {
            value
        };
        out.insert(key, value);
    }
    Ok(out)
}

fn env_or(env: &BTreeMap<String, String>, key: &str, fallback: String) -> String {
    env.get(key)
        .filter(|value| !value.is_empty())
        .cloned()
        .unwrap_or(fallback)
}

fn opt_path(raw: Option<String>, home: &str) -> String {
    expand_path(raw.as_deref().unwrap_or(""), home)
}

const ENV_KEYS: [&str; 5] = [
    "HOME",
    "SB_CONFIG",
    "XDG_CONFIG_HOME",
    "MSB_HOME",
    "MSB_CONFIG_PATH",
];

fn utf8_env_value(raw: &std::ffi::OsStr, key: &str) -> Result<String> {
    raw.to_str()
        .map(str::to_string)
        .ok_or_else(|| SbError::msg(format!("环境变量 {key} 的值不是合法 UTF-8，无法解析")))
}

impl Config {
    pub fn approval_dir(&self) -> PathBuf {
        Path::new(&self.msb_home).join("approvals")
    }

    pub fn lock_dir(&self) -> PathBuf {
        Path::new(&self.msb_home).join("locks")
    }

    pub fn load() -> Result<Self> {
        // 只读取关心的键，避免无关的非 UTF-8 环境变量让整个 CLI 无法启动
        let mut env = BTreeMap::new();
        for key in ENV_KEYS {
            if let Some(raw) = std::env::var_os(key) {
                env.insert(key.to_string(), utf8_env_value(&raw, key)?);
            }
        }
        Self::load_from_env(&env)
    }

    pub fn load_from_env(env: &BTreeMap<String, String>) -> Result<Self> {
        let home = env.get("HOME").map(String::as_str).unwrap_or("");
        if let Some(explicit) = env.get("SB_CONFIG") {
            if explicit.is_empty() {
                bail!("SB_CONFIG 不能为空；请提供统一配置文件路径");
            }
            if !Path::new(explicit).is_file() {
                bail!("找不到 SB_CONFIG 指定的配置文件: {explicit}");
            }
            let raw: RawConfig = load_as(Path::new(explicit))?;
            return Self::build(raw, env, home, explicit, explicit);
        }
        let base = env
            .get("XDG_CONFIG_HOME")
            .filter(|value| !value.is_empty())
            .cloned()
            .unwrap_or_else(|| format!("{home}/.config"));
        let path = Path::new(&base).join("sb/config.yaml");
        let location = path.to_string_lossy().into_owned();
        let (raw, source) = if path.is_file() {
            (load_as::<RawConfig>(&path)?, location.clone())
        } else {
            (RawConfig::default(), "~/.config/sb/config.yaml".to_string())
        };
        Self::build(raw, env, home, &location, &source)
    }

    fn build(
        raw: RawConfig,
        env: &BTreeMap<String, String>,
        home: &str,
        location: &str,
        config_source: &str,
    ) -> Result<Self> {
        let ceiling = Ceiling::from_raw(raw.ceiling, home, location)?;
        let mount_nix_store = raw.mount_nix_store.unwrap_or(false);
        let publish = match raw.publish_dir {
            Some(Value::String(text)) => (!text.is_empty()).then(|| expand_path(&text, home)),
            Some(Value::Bool(false)) | Some(Value::Null) | None => None,
            Some(_) => bail!("{location} 的 publish_dir 必须是字符串"),
        };
        let external = Path::new(home).join(".config/sandbox");
        let (publish_dir, external_publish) = if let Some(directory) = publish {
            (directory, mount_nix_store)
        } else if mount_nix_store && external.join("current").is_dir() {
            (format!("{home}/.config/sandbox"), true)
        } else {
            (format!("{home}/Data/sandboxes/config"), false)
        };
        let default_msb_home = format!("{home}/Data/sandboxes/msb");
        let msb_home_value = env_or(
            env,
            "MSB_HOME",
            raw.msb_home
                .filter(|v| !v.is_empty())
                .unwrap_or(default_msb_home),
        );
        let msb_home = expand_path(&msb_home_value, home);
        let raw_msb_config = opt_path(raw.msb_config, home);
        let msb_config = env_or(env, "MSB_CONFIG_PATH", raw_msb_config);

        let mise = raw.mise.unwrap_or_default();
        let default_mise = format!(
            "{home}/Data/sandboxes/mise/{}-linux",
            std::env::consts::ARCH
        );
        let mise_host_dir = expand_path(
            mise.host_dir
                .as_deref()
                .filter(|v| !v.is_empty())
                .unwrap_or(&default_mise),
            home,
        );
        let mise_url_replacements_file = opt_path(mise.url_replacements_file, home);
        let delegate = raw.delegate.unwrap_or_default();
        let default_root = match ceiling.mount_roots.first() {
            Some(root) => format!("{root}/.delegate"),
            None => format!("{home}/Code/.delegate"),
        };
        let delegate_root_dir = expand_path(
            delegate
                .root_dir
                .as_deref()
                .filter(|v| !v.is_empty())
                .unwrap_or(&default_root),
            home,
        );
        let delegate_nodes = delegate.nodes.unwrap_or_default();
        ensure_non_empty(&delegate_nodes, &format!("{location} 的 delegate.nodes"))?;
        let snapshot_cmd = raw.snapshot_cmd.unwrap_or_default();
        ensure_non_empty(&snapshot_cmd, &format!("{location} 的 snapshot_cmd"))?;
        let host_secret_files = string_map(
            raw.host_secret_files,
            &format!("{location} 的 host_secret_files"),
            home,
            true,
        )?;
        let tools = string_map(raw.tools, &format!("{location} 的 tools"), home, false)?;

        Ok(Self {
            msb_home: msb_home.clone(),
            msb_config,
            publish_dir,
            runtime_dir: format!("{msb_home}/runtime"),
            config_source: config_source.to_string(),
            external_publish,
            snapshot_version: None,
            mount_nix_store,
            mise_host_dir,
            mise_url_replacements_file,
            npm_rc_file: opt_path(raw.npm_rc_file, home),
            host_credentials: raw.host_credentials.unwrap_or(false),
            host_secret_files,
            snapshot_cmd,
            delegate_default_node: delegate
                .default_node
                .filter(|v| !v.is_empty())
                .unwrap_or_else(|| "local".to_string()),
            delegate_nodes,
            delegate_root_dir,
            tools,
            home: home.to_string(),
            ceiling,
        })
    }
}
