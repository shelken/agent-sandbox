use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::Path;
use std::process::Child;

use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde::{Deserialize, Serialize, de::DeserializeOwned};

use super::credentials::{Runtime, valid_name};
use super::model::{DispatchPayload, TaskMeta, dispatch_payload, normalize_repo};
use crate::bail;
use crate::config::{Config, ceiling::Ceiling};
use crate::error::{Result, SbError};
use crate::obs::Tracer;
use crate::runtime::snapshot;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) enum SnapshotState {
    External,
    Portable(Option<String>),
}

impl SnapshotState {
    pub(super) fn local(cfg: &Config) -> Self {
        if cfg.external_publish {
            return Self::External;
        }
        let current = Path::new(&snapshot::delegated_root(cfg)).join("current");
        let version = fs::read_link(current)
            .ok()
            .and_then(|p| p.into_os_string().into_string().ok())
            .filter(|v| snapshot::check_version(cfg, v).is_ok());
        Self::Portable(version)
    }
}

#[derive(Serialize, Deserialize)]
pub(crate) struct RunContext {
    pub(super) ceiling: Ceiling,
    pub(super) version: Option<String>,
    pub(crate) secrets: BTreeMap<String, String>,
}

#[derive(Serialize, Deserialize)]
pub(super) struct Dispatch {
    task: DispatchPayload,
    runtime: Runtime,
    files: Option<BTreeMap<String, (String, bool)>>,
}

pub(crate) fn read_stdin<T: DeserializeOwned>() -> Result<T> {
    serde_json::from_reader(io::stdin().lock())
        .map_err(|_| SbError::msg("运行时数据缺失或格式不匹配"))
}

pub(super) fn send(child: &mut Child, data: &impl Serialize) -> Result<()> {
    let pipe = child
        .stdin
        .take()
        .ok_or_else(|| SbError::msg("运行时管道未打开"))?;
    serde_json::to_writer(pipe, data).map_err(|_| SbError::msg("运行时管道传输失败"))
}

impl RunContext {
    pub(super) fn validate(&self) -> Result<()> {
        if !self.ceiling.secrets.keys().eq(self.secrets.keys()) {
            bail!("凭据与声明的 VM 规则不匹配");
        }
        for (name, value) in &self.secrets {
            if value.is_empty() || value.contains(['\0', '\n', '\r']) || !valid_name(name) {
                bail!("无效的 VM 凭据");
            }
            let rule = self.ceiling.secrets[name]
                .as_object()
                .ok_or_else(|| SbError::msg("无效的凭据规则"))?;
            if !rule.contains_key("allow")
                || rule
                    .keys()
                    .any(|k| !matches!(k.as_str(), "allow" | "passthrough"))
            {
                bail!("远端凭据规则只允许 allow 和 passthrough");
            }
        }
        Ok(())
    }

    fn check_snapshot(&self, cfg: &Config) -> Result<()> {
        match (&self.version, cfg.external_publish) {
            (Some(version), false) => snapshot::check_version(cfg, version),
            (None, true) => snapshot::check_external_publish(cfg),
            _ => bail!("远端快照来源已改变，请重新派发"),
        }
    }

    pub(crate) fn apply(&self, cfg: &mut Config) -> Result<()> {
        self.validate()?;
        self.check_snapshot(cfg)?;
        if self.version.is_some() {
            cfg.publish_dir = snapshot::delegated_root(cfg);
            cfg.snapshot_version = self.version.clone();
        }
        cfg.ceiling = self.ceiling.clone();
        cfg.ceiling.mount_roots = vec![cfg.delegate_root_dir.clone()];
        cfg.host_credentials = false;
        cfg.host_secret_files.clear();
        cfg.snapshot_cmd.clear();
        Ok(())
    }
}

impl Dispatch {
    pub(super) fn encode(
        cfg: &Config,
        task: DispatchPayload,
        state: SnapshotState,
        tracer: &Tracer,
    ) -> Result<String> {
        let mut runtime = Runtime::collect(cfg, &task)?;
        let mut files = None;
        if let SnapshotState::Portable(current) = state {
            let entries = snapshot::portable(cfg)?;
            validate_entries(&entries, &runtime)?;
            let version = snapshot::version(&entries);
            if current.as_ref() != Some(&version) {
                tracer.event("snapshot", "upload");
                files = Some(
                    entries
                        .into_iter()
                        .map(|(path, (bytes, mode))| (path, (STANDARD.encode(bytes), mode)))
                        .collect(),
                );
            } else {
                tracer.event("snapshot", "cached");
            }
            runtime.run.version = Some(version);
        } else {
            tracer.event("snapshot", "external");
        }
        let delivery = Self {
            task,
            runtime,
            files,
        };
        delivery.validate()?;
        Ok(serde_json::to_string(&delivery)?)
    }

    fn validate(&self) -> Result<()> {
        self.runtime.run.validate()?;
        let task = &self.task;
        if normalize_repo(&task.repo, task.mode)? != (task.repo.clone(), task.owner_repo.clone()) {
            bail!("仓库信息不匹配");
        }
        if task.repo.starts_with('-') {
            bail!("无效的仓库地址");
        }
        if let Some(url) = task
            .repo
            .strip_prefix("https://")
            .or_else(|| task.repo.strip_prefix("http://"))
            && (url.split('/').next().is_some_and(|host| host.contains('@')) || url.contains('?'))
        {
            bail!("仓库地址不能携带凭据或查询参数");
        }
        if let Some(token) = &self.runtime.github
            && (token.is_empty() || token.contains(['\0', '\n', '\r']))
        {
            bail!("无效的 GitHub 凭据");
        }
        let public = serde_json::to_value((task, &self.runtime.run.ceiling))?;
        if !safe_json(&public, &self.runtime, false) {
            bail!("任务或规则中含运行时凭据，拒绝派发");
        }
        Ok(())
    }

    pub(super) fn accept(self, cfg: &Config) -> Result<TaskMeta> {
        self.validate()?;
        if let Some(files) = self.files {
            let version = self
                .runtime
                .run
                .version
                .as_deref()
                .ok_or_else(|| SbError::msg("缺少快照版本"))?;
            let mut entries = snapshot::Entries::new();
            for (rel, (text, mode)) in files {
                let data = STANDARD
                    .decode(text)
                    .map_err(|_| SbError::msg("无效的快照内容"))?;
                entries.insert(rel, (data, mode));
            }
            validate_entries(&entries, &self.runtime)?;
            snapshot::receive(cfg, version, &entries)?;
        }
        self.runtime.run.check_snapshot(cfg)?;
        dispatch_payload(cfg, &self.task, Some(&self.runtime))
    }
}

fn safe_json(value: &serde_json::Value, runtime: &Runtime, agent_config: bool) -> bool {
    use serde_json::Value;
    match value {
        Value::Object(map) => map.iter().all(|(key, value)| {
            if agent_config
                && matches!(
                    key.to_ascii_lowercase().as_str(),
                    "apikey" | "api_key" | "token" | "authorization" | "password" | "secret"
                )
            {
                return value
                    .as_str()
                    .and_then(|s| s.strip_prefix('$'))
                    .is_some_and(|name| runtime.run.secrets.contains_key(name));
            }
            runtime.redact(key) == *key && safe_json(value, runtime, agent_config)
        }),
        Value::Array(items) => items
            .iter()
            .all(|item| safe_json(item, runtime, agent_config)),
        Value::String(text) => runtime.redact(text) == *text,
        _ => true,
    }
}

fn validate_entries(entries: &snapshot::Entries, runtime: &Runtime) -> Result<()> {
    for (name, (bytes, _)) in entries {
        if matches!(
            name.as_str(),
            ".pi/agent/models.json" | ".pi/agent/settings.json"
        ) {
            let value =
                serde_json::from_slice(bytes).map_err(|_| SbError::msg("无效的 Agent 配置"))?;
            if !safe_json(&value, runtime, true) {
                bail!("Agent 配置中的凭据必须引用已声明的环境变量");
            }
        }
        let text = String::from_utf8_lossy(bytes);
        if text.contains("/nix/store/")
            || runtime.redact(&text) != text
            || runtime.redact(name) != *name
        {
            bail!("通用快照包含本机专属路径或运行时凭据，拒绝同步");
        }
    }
    Ok(())
}
