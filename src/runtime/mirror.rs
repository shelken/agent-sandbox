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

fn read_optional(path: &str, label: &str) -> Result<Option<String>> {
    if path.is_empty() {
        return Ok(None);
    }
    match std::fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(SbError::msg(format!("读不到{label}（{path}）：{error}"))),
    }
}

fn mise_env_args(path: &str) -> Result<Vec<String>> {
    let Some(text) = read_optional(path, "mise 下载改写规则")? else {
        return Ok(Vec::new());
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
    for quote in ['"', '\''] {
        if let Some(inner) = value
            .strip_prefix(quote)
            .and_then(|rest| rest.strip_suffix(quote))
        {
            return inner;
        }
    }
    value
}

fn npm_env_args(path: &str) -> Result<Vec<String>> {
    let Some(text) = read_optional(path, "npm 镜像配置")? else {
        return Ok(Vec::new());
    };
    let registry = text
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#') && !line.starts_with(';'))
        .filter_map(|line| line.split_once('='))
        .filter(|(key, _)| key.trim() == "registry")
        .map(|(_, value)| strip_quotes(value.trim()))
        .rfind(|value| !value.is_empty())
        .unwrap_or("");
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
    if let Some(version) = &cfg.snapshot_version {
        args.extend([
            "-e".into(),
            format!(
                "SB_CONFIG_DIR={}/{version}",
                crate::config::GUEST_CONFIG_MOUNT
            ),
        ]);
    }
    Ok(args)
}
