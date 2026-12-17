use std::collections::BTreeMap;
use std::net::{Ipv4Addr, SocketAddrV4};

use serde::Deserialize;
use serde_json::{Map, Value, json};

use crate::bail;
use crate::error::{Result, SbError};

pub const DEFAULT_IMAGE: &str = "ghcr.io/shelken/agent-sandbox/guest@sha256:72ef569509d5a386f3f906c00bdf45e9d2faac74adac4daa31ede17d5e642a7b";

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(default)]
pub struct RawVolume {
    pub name: Option<String>,
    pub size: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(default)]
pub struct RawNetwork {
    pub policy: Option<String>,
    pub allow: Option<Vec<String>>,
    pub default_grant: Option<Vec<String>>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(default)]
pub struct RawSecret {
    pub allow: Option<Vec<String>>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(default)]
pub struct RawCeiling {
    pub image: Option<String>,
    pub cpus: Option<i64>,
    pub memory: Option<String>,
    pub volume: Option<RawVolume>,
    pub mount_roots: Option<Vec<String>>,
    pub network: Option<RawNetwork>,
    pub secrets: Option<BTreeMap<String, RawSecret>>,
    pub idle_timeout: Option<String>,
}

#[derive(Debug, Clone)]
pub struct Ceiling {
    pub image: String,
    pub cpus: i64,
    pub memory: String,
    pub volume_name: String,
    pub volume_size: String,
    pub mount_roots: Vec<String>,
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
        let volume = raw.volume.unwrap_or_default();
        let roots = raw
            .mount_roots
            .unwrap_or_else(|| vec!["~/workspace".to_string()]);
        ensure_non_empty(&roots, &format!("{location} 的 mount_roots"))?;
        let mount_roots = roots.iter().map(|root| expand_path(root, home)).collect();
        let (network, allow, default_grants) = match raw.network {
            Some(raw_network) => {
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
                (network, allow, default_grants)
            }
            None => {
                let allow = vec![
                    "public".to_string(),
                    "dns".to_string(),
                    "private".to_string(),
                ];
                let mut network = Map::new();
                network.insert("policy".to_string(), json!("public"));
                network.insert("allow".to_string(), json!(&allow));
                (network, allow, Vec::new())
            }
        };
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
            image: raw.image.unwrap_or_else(|| DEFAULT_IMAGE.to_string()),
            cpus: raw.cpus.unwrap_or(4),
            memory: raw.memory.unwrap_or_else(|| "8G".to_string()),
            volume_name: volume.name.unwrap_or_else(|| "sb-main-data".to_string()),
            volume_size: volume.size.unwrap_or_else(|| "8G".to_string()),
            mount_roots,
            network,
            default_grants,
            default_allow,
            secrets,
            idle_timeout: raw.idle_timeout,
        })
    }
}
