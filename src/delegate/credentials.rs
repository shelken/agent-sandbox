use std::collections::BTreeMap;
use std::fs;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::process::Command;

use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde::{Deserialize, Serialize};

use super::bundle::RunContext;
use super::model::DispatchPayload;
use crate::bail;
use crate::config::Config;
use crate::error::{Result, SbError};
use crate::runtime::msb::Msb;

#[derive(Serialize, Deserialize)]
pub(super) struct Runtime {
    pub run: RunContext,
    pub github: Option<String>,
}

fn read_value(command: &mut Command) -> Option<String> {
    let output = command.output().ok()?;
    if !output.status.success() {
        return None;
    }
    let value = String::from_utf8(output.stdout).ok()?.trim().to_owned();
    (!value.is_empty()).then_some(value)
}

fn credential(cfg: &Config, name: &str) -> Result<Option<String>> {
    if let Some(path) = cfg.host_secret_files.get(name) {
        let value = fs::read_to_string(path)
            .map_err(|_| SbError::msg(format!("无法读取宿主凭据 {name}")))?;
        return Ok(Some(value.trim().to_owned()));
    }
    if let Ok(value) = std::env::var(name)
        && !value.is_empty()
    {
        return Ok(Some(value));
    }
    if cfg.host_credentials
        && let Some(sec_run) = Msb::new(cfg).find_sec_run()
    {
        return Ok(read_value(
            Command::new(sec_run).args(["/usr/bin/printenv", name]),
        ));
    }
    Ok(None)
}

pub(super) fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with(|c: char| c.is_ascii_digit())
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

impl Runtime {
    pub(super) fn collect(cfg: &Config, task: &DispatchPayload) -> Result<Self> {
        let mut secrets = BTreeMap::new();
        for name in cfg.ceiling.secrets.keys() {
            if !valid_name(name) {
                bail!("无效的 VM 凭据名");
            }
            let value = credential(cfg, name)?
                .ok_or_else(|| SbError::msg(format!("缺少宿主凭据 {name}")))?;
            secrets.insert(name.clone(), value);
        }
        let github = if task.owner_repo.is_some() {
            let token = match secrets.get("GITHUB_TOKEN") {
                Some(value) => Some(value.clone()),
                None => credential(cfg, "GITHUB_TOKEN")?,
            };
            token
                .or_else(|| std::env::var("GH_TOKEN").ok().filter(|s| !s.is_empty()))
                .or_else(|| {
                    read_value(Command::new("gh").args([
                        "auth",
                        "token",
                        "--hostname",
                        "github.com",
                    ]))
                })
        } else {
            None
        };
        if task.mode == super::DelegateMode::Pr && github.is_none() {
            bail!("PR 任务缺少 GitHub 凭据");
        }
        let run = RunContext {
            ceiling: cfg.ceiling.clone(),
            version: None,
            secrets,
        };
        run.validate()?;
        Ok(Self { run, github })
    }

    pub(super) fn authenticate(&self, command: &mut Command) {
        let git = command.get_program() == "git";
        command.env_remove("GH_TOKEN").env_remove("GITHUB_TOKEN");
        if git {
            command
                .env("GIT_TERMINAL_PROMPT", "0")
                .env("GIT_CONFIG_COUNT", "1")
                .env("GIT_CONFIG_KEY_0", "credential.helper")
                .env("GIT_CONFIG_VALUE_0", "");
        }
        let Some(token) = &self.github else {
            return;
        };
        if git {
            let mut args = command.get_args();
            let operation = match args.next().and_then(|arg| arg.to_str()) {
                Some("-C") => args.nth(1).and_then(|arg| arg.to_str()),
                other => other,
            };
            if !matches!(operation, Some("clone" | "fetch" | "push")) {
                return;
            }
            let basic = STANDARD.encode(format!("x-access-token:{token}"));
            command
                .env("GIT_CONFIG_COUNT", "2")
                .env("GIT_CONFIG_KEY_1", "http.https://github.com/.extraheader")
                .env(
                    "GIT_CONFIG_VALUE_1",
                    format!("Authorization: Basic {basic}"),
                );
        } else {
            command.env("GH_TOKEN", token);
        }
    }

    pub(super) fn copy_redacted(&self, input: impl Read, mut output: impl Write) -> io::Result<()> {
        let mut reader = BufReader::new(input);
        let mut line = Vec::new();
        while reader.read_until(b'\n', &mut line)? != 0 {
            output.write_all(self.redact(&String::from_utf8_lossy(&line)).as_bytes())?;
            line.clear();
        }
        Ok(())
    }

    pub(super) fn redact(&self, text: &str) -> String {
        let mut clean = text.to_owned();
        if let Some(token) = &self.github {
            clean = clean.replace(
                &STANDARD.encode(format!("x-access-token:{token}")),
                "[redacted]",
            );
        }
        for value in self.run.secrets.values().chain(&self.github) {
            clean = clean.replace(value, "[redacted]");
        }
        clean
    }
}
