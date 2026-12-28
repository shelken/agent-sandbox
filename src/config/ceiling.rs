use std::collections::BTreeMap;
use std::net::{Ipv4Addr, SocketAddrV4};

use serde::Deserialize;
use serde_json::{Map, Value, json};

use crate::bail;
use crate::error::{Result, SbError};

pub const DEFAULT_IMAGE: &str = "ghcr.io/shelken/agent-sandbox/guest@sha256:ff2dcd52f944850de074c0e278f3968f49e154b4f409f5cbfc5f752c6d50e26a";

#[derive(Debug, Clone, Deserialize)]
pub struct RawVolume {
    pub name: String,
    pub size: String,
}

fn default_volume() -> RawVolume {
    RawVolume {
        name: "sb-main-data".to_string(),
        size: "8G".to_string(),
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct RawNetwork {
    pub policy: Option<String>,
    pub allow: Option<Vec<String>>,
    pub default_grant: Option<Vec<String>>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

fn default_network() -> RawNetwork {
    RawNetwork {
        policy: Some("public".to_string()),
        allow: Some(vec![
            "public".to_string(),
            "dns".to_string(),
            "private".to_string(),
        ]),
        default_grant: None,
        extra: Map::new(),
    }
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(default)]
pub struct RawSecret {
    pub allow: Option<Vec<String>>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

// mount_roots 省略时回退 ~/workspace，但显式写 null（或空值）必须解析为空数组以拒绝所有项目
fn deserialize_null_as_empty<'de, D>(
    deserializer: D,
) -> std::result::Result<Option<Vec<String>>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let roots: Option<Vec<String>> = Deserialize::deserialize(deserializer)?;
    Ok(Some(roots.unwrap_or_default()))
}

// 省略时回退 None，显式写 null 时报错（与旧版 ceiling.py 的 required 校验一致）
fn deserialize_present_string<'de, D>(
    deserializer: D,
) -> std::result::Result<Option<String>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    String::deserialize(deserializer).map(Some)
}

#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
pub enum RawPath {
    Simple(String),
    Detailed(DetailedPath),
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DetailedPath {
    path: String,
    #[serde(default)]
    readonly: bool,
}

impl RawPath {
    pub fn parts(&self) -> (&str, bool) {
        match self {
            Self::Simple(text) => match text.strip_suffix(":ro") {
                Some(path) => (path, true),
                None => (text, false),
            },
            Self::Detailed(detail) => (&detail.path, detail.readonly),
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct RawCeiling {
    #[serde(default = "default_image")]
    pub image: String,
    #[serde(default = "default_cpus")]
    pub cpus: i64,
    #[serde(default = "default_memory")]
    pub memory: String,
    #[serde(default = "default_volume")]
    pub volume: RawVolume,
    #[serde(default, deserialize_with = "deserialize_null_as_empty")]
    pub mount_roots: Option<Vec<String>>,
    #[serde(default)]
    pub shared_paths: Vec<RawPath>,
    pub worktree_root: Option<String>,
    #[serde(default = "default_network")]
    pub network: RawNetwork,
    pub secrets: Option<BTreeMap<String, RawSecret>>,
    #[serde(default, deserialize_with = "deserialize_present_string")]
    pub idle_timeout: Option<String>,
}

impl Default for RawCeiling {
    // RawConfig::default()（无配置文件时）依赖它，字段默认必须与 serde default 一致
    fn default() -> Self {
        Self {
            image: default_image(),
            cpus: default_cpus(),
            memory: default_memory(),
            volume: default_volume(),
            mount_roots: None,
            shared_paths: Vec::new(),
            worktree_root: None,
            network: default_network(),
            secrets: None,
            idle_timeout: None,
        }
    }
}

fn default_image() -> String {
    DEFAULT_IMAGE.to_string()
}

fn default_cpus() -> i64 {
    4
}

fn default_memory() -> String {
    "8G".to_string()
}

#[derive(Debug, Clone)]
pub struct Ceiling {
    pub image: String,
    pub cpus: i64,
    pub memory: String,
    pub volume_name: String,
    pub volume_size: String,
    pub mount_roots: Vec<String>,
    pub shared_paths: Vec<RawPath>,
    pub worktree_root: Option<String>,
    pub network: Map<String, Value>,
    pub default_grants: Vec<String>,
    pub default_allow: Vec<String>,
    pub secrets: Map<String, Value>,
    pub idle_timeout: Option<String>,
}

pub fn expand_path(path: &str, home: &str) -> String {
    let expanded = if path == "~" {
        home.to_string()
    } else if let Some(rest) = path.strip_prefix("~/") {
        format!("{home}/{rest}")
    } else {
        path.to_string()
    };
    expanded.replace("${HOME}", home)
}

pub fn under(root: &str, path: &str) -> bool {
    path == root || path.starts_with(&format!("{root}/"))
}

pub fn valid_ip_port(target: &str) -> bool {
    target.parse::<SocketAddrV4>().is_ok()
}

pub fn valid_ip_or_port(target: &str) -> bool {
    target.parse::<Ipv4Addr>().is_ok() || valid_ip_port(target)
}

pub(crate) fn ensure_non_empty(items: &[String], label: &str) -> Result<()> {
    if items.iter().any(String::is_empty) {
        return Err(SbError::msg(format!("{label} 不能包含空字符串")));
    }
    Ok(())
}

impl Ceiling {
    pub fn from_raw(raw: RawCeiling, home: &str, location: &str) -> Result<Self> {
        let volume = raw.volume;
        if volume.name.is_empty() || volume.size.is_empty() {
            bail!("{location} 的 volume.name 与 volume.size 不能为空");
        }
        let roots = raw
            .mount_roots
            .unwrap_or_else(|| vec!["~/workspace".to_string()]);
        ensure_non_empty(&roots, &format!("{location} 的 mount_roots"))?;
        let mount_roots = roots.iter().map(|root| expand_path(root, home)).collect();
        let raw_network = raw.network;
        let mut network = Map::new();
        if let Some(policy) = raw_network.policy {
            network.insert("policy".to_string(), Value::String(policy));
        }
        let allow = match raw_network.allow {
            Some(items) => {
                ensure_non_empty(&items, &format!("{location} 的 network.allow"))?;
                network.insert("allow".to_string(), json!(&items));
                items
            }
            None => Vec::new(),
        };
        let default_grants = match raw_network.default_grant {
            Some(grants) => {
                for grant in &grants {
                    if !valid_ip_port(grant) {
                        bail!("{location} network.default_grant 只接受 IP:端口: {grant}");
                    }
                }
                grants
            }
            None => Vec::new(),
        };
        network.extend(raw_network.extra);
        let default_allow = allow
            .iter()
            .filter(|item| item.starts_with("host:tcp:"))
            .cloned()
            .collect();
        let mut secrets = Map::new();
        for (name, secret) in raw.secrets.unwrap_or_default() {
            let Some(allow) = secret.allow.filter(|items| !items.is_empty()) else {
                bail!(
                    "{location} 的 secrets.{name} 至少要有一个 allow 目标，msb 不接受没有替换目标的 secret"
                );
            };
            ensure_non_empty(&allow, &format!("{location} 的 secrets.{name}.allow"))?;
            let mut value = secret.extra;
            value.insert("allow".to_string(), json!(allow));
            secrets.insert(name, Value::Object(value));
        }
        Ok(Self {
            image: raw.image,
            cpus: raw.cpus,
            memory: raw.memory,
            volume_name: volume.name,
            volume_size: volume.size,
            mount_roots,
            shared_paths: raw.shared_paths,
            worktree_root: raw.worktree_root.map(|root| expand_path(&root, home)),
            network,
            default_grants,
            default_allow,
            secrets,
            idle_timeout: raw.idle_timeout,
        })
    }
}
