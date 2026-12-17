use serde::Deserialize;
use serde_json::Value;

use crate::config::Config;
use crate::error::{Result, SbError};

#[derive(Deserialize)]
struct MiseMirror {
    #[serde(default)]
    settings: Option<MiseSettings>,
}

#[derive(Deserialize)]
struct MiseSettings {
    #[serde(default)]
    url_replacements: Option<Value>,
}

fn mise_env_args(path: &str) -> Result<Vec<String>> {
    if path.is_empty() {
        return Ok(Vec::new());
    }
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => {
            return Err(SbError::msg(format!(
                "读不到 mise 下载改写规则（{path}）：{error}"
            )));
        }
    };
    let mirror: MiseMirror = toml::from_str(&text)
        .map_err(|error| SbError::msg(format!("读不到 mise 下载改写规则（{path}）：{error}")))?;
    let rules = mirror
        .settings
        .and_then(|settings| settings.url_replacements)
        .ok_or_else(|| {
            SbError::msg(format!(
                "读不到 mise 下载改写规则（{path}）：缺少 settings.url_replacements"
            ))
        })?;
    let json = serde_json::to_string(&rules)?;
    Ok(vec![
        "-e".to_string(),
        format!("MISE_URL_REPLACEMENTS={json}"),
    ])
}

fn strip_quotes(value: &str) -> &str {
    if value.len() >= 2 {
        let bytes = value.as_bytes();
        if bytes[0] == bytes[value.len() - 1] && matches!(bytes[0], b'"' | b'\'') {
            return &value[1..value.len() - 1];
        }
    }
    value
}

fn npm_env_args(path: &str) -> Result<Vec<String>> {
    if path.is_empty() {
        return Ok(Vec::new());
    }
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => {
            return Err(SbError::msg(format!(
                "读不到 npm 镜像配置（{path}）：{error}"
            )));
        }
    };
    let mut registry = String::new();
    for line in text.lines() {
        let stripped = line.trim();
        if stripped.is_empty() || stripped.starts_with('#') || stripped.starts_with(';') {
            continue;
        }
        if let Some((key, value)) = stripped.split_once('=')
            && key.trim() == "registry"
        {
            let parsed = strip_quotes(value.trim());
            if !parsed.is_empty() {
                registry = parsed.to_string();
            }
        }
    }
    if registry.is_empty() {
        return Ok(Vec::new());
    }
    Ok(vec![
        "-e".to_string(),
        format!("NPM_CONFIG_REGISTRY={registry}"),
        "-e".to_string(),
        format!("PNPM_CONFIG_REGISTRY={registry}"),
    ])
}

pub fn exec_env_args(cfg: &Config) -> Result<Vec<String>> {
    let mut args = mise_env_args(&cfg.mise_url_replacements_file)?;
    args.extend(npm_env_args(&cfg.npm_rc_file)?);
    Ok(args)
}
