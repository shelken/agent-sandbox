use std::cell::RefCell;
use std::collections::BTreeMap;
use std::fs;
use std::io::{self, IsTerminal, Write};
use std::os::fd::AsFd;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::thread::sleep;
use std::time::Duration;

use serde::Deserialize;
use serde_json::{Value, json};

use crate::bail;
use crate::config::Config;
use crate::error::{Result, SbError};
use crate::util::{exit_code, find_in_path, resolve_executable, write_atomic};

const MISSING: &str = "找不到 msb，请执行 mise use -g microsandbox";
const FINGERPRINT_LABEL: &str = "ceiling_fingerprint";

#[derive(Debug, Clone, Default, Deserialize)]
pub struct MsbResources {
    #[serde(default)]
    pub cpus: Option<Value>,
    #[serde(default)]
    pub memory_mib: Option<Value>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct MsbConfig {
    #[serde(default)]
    pub resources: Option<MsbResources>,
    #[serde(default)]
    pub labels: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct MsbInspect {
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub active_config: Option<MsbConfig>,
    #[serde(default)]
    pub config: Option<MsbConfig>,
}

impl MsbInspect {
    pub fn ceiling_fingerprint(&self) -> Option<&str> {
        self.config
            .as_ref()?
            .labels
            .get(FINGERPRINT_LABEL)
            .map(String::as_str)
            .filter(|label| !label.is_empty())
    }

    pub fn resource_cpus(&self) -> Option<&Value> {
        self.resource(|resources| resources.cpus.as_ref())
    }

    pub fn resource_memory_mib(&self) -> Option<&Value> {
        self.resource(|resources| resources.memory_mib.as_ref())
    }

    fn resource<'a>(
        &'a self,
        pick: impl Fn(&'a MsbResources) -> Option<&'a Value>,
    ) -> Option<&'a Value> {
        [self.active_config.as_ref(), self.config.as_ref()]
            .into_iter()
            .flatten()
            .filter_map(|config| config.resources.as_ref())
            .filter_map(pick)
            .find(|value| !value.is_null())
    }
}

pub fn strs(items: &[&str]) -> Vec<String> {
    items.iter().map(|item| item.to_string()).collect()
}

pub struct Msb<'a> {
    cfg: &'a Config,
    bin: RefCell<Option<String>>,
}

fn stderr_stdio() -> Result<Stdio> {
    let owned = io::stderr().as_fd().try_clone_to_owned()?;
    Ok(Stdio::from(owned))
}

impl<'a> Msb<'a> {
    pub fn new(cfg: &'a Config) -> Self {
        Self {
            cfg,
            bin: RefCell::new(None),
        }
    }

    fn config_path(&self) -> (String, bool) {
        if !self.cfg.msb_config.is_empty() {
            return (self.cfg.msb_config.clone(), true);
        }
        if let Ok(path) = std::env::var("MSB_CONFIG_PATH")
            && !path.is_empty()
        {
            return (path, true);
        }
        let default = format!("{}/microsandbox-config.json", self.cfg.msb_home);
        (default, false)
    }

    fn msb_env(&self) -> BTreeMap<String, String> {
        let mut env: BTreeMap<String, String> = std::env::vars().collect();
        env.insert("MSB_HOME".to_string(), self.cfg.msb_home.clone());
        let (path, explicit) = self.config_path();
        if explicit || Path::new(&path).is_file() {
            env.insert("MSB_CONFIG_PATH".to_string(), path);
        }
        env
    }

    fn ensure_config(&self) -> Result<()> {
        let (path, explicit) = self.config_path();
        if explicit || Path::new(&path).is_file() {
            return Ok(());
        }
        let path = Path::new(&path);
        let directory = path.parent().unwrap_or_else(|| Path::new("."));
        fs::create_dir_all(directory)?;
        let conf = json!({
            "version": 1,
            "home": self.cfg.msb_home,
            "paths": {
                "cache": format!("{}/.cache/microsandbox", self.cfg.home),
            },
            "sandbox_defaults": {
                "disable_metrics_sample": true,
            },
        });
        write_atomic(path, serde_json::to_string_pretty(&conf)?.as_bytes())
    }

    fn find(&self) -> Option<PathBuf> {
        let mut extra = Vec::new();
        if !self.cfg.home.is_empty() {
            extra.push(format!("{}/.local/share/mise/shims", self.cfg.home));
        }
        resolve_executable("msb", &extra)
    }

    pub fn bin(&self) -> Result<String> {
        if let Some(found) = self.bin.borrow().as_ref() {
            return Ok(found.clone());
        }
        let found = self
            .find()
            .ok_or_else(|| SbError::msg(MISSING))?
            .to_string_lossy()
            .into_owned();
        *self.bin.borrow_mut() = Some(found.clone());
        Ok(found)
    }

    pub fn ensure_installed(&self) -> Result<()> {
        if self.bin.borrow().is_some() || self.find().is_some() {
            return Ok(());
        }
        let Some(mise) = find_in_path("mise") else {
            return Err(SbError::msg(MISSING));
        };
        if !io::stdin().is_terminal() || !io::stderr().is_terminal() {
            return Err(SbError::msg(MISSING));
        }
        eprint!("缺少 msb，执行 mise use -g microsandbox 安装？[y/N] ");
        io::stderr().flush()?;
        let mut answer = String::new();
        io::stdin().read_line(&mut answer)?;
        if !matches!(answer.trim().to_lowercase().as_str(), "y" | "yes") {
            return Err(SbError::msg("已取消，未安装 microsandbox"));
        }
        let status = Command::new(&mise)
            .args(["use", "-g", "microsandbox"])
            .current_dir(&self.cfg.home)
            .stdout(stderr_stdio()?)
            .status()?;
        if !status.success() {
            bail!("安装 microsandbox 失败");
        }
        let output = Command::new(&mise).args(["which", "msb"]).output()?;
        let found = if output.status.success() {
            String::from_utf8_lossy(&output.stdout).trim().to_string()
        } else {
            String::new()
        };
        if found.is_empty() {
            bail!("安装 microsandbox 失败");
        }
        *self.bin.borrow_mut() = Some(found);
        Ok(())
    }

    fn spawn_and_status(
        &self,
        cmd: &[String],
        env: &BTreeMap<String, String>,
        to_stderr: bool,
    ) -> Result<i32> {
        let mut command = Command::new(&cmd[0]);
        command.args(&cmd[1..]).env_clear().envs(env);
        if to_stderr {
            command.stdout(stderr_stdio()?);
        }
        let status = command.status()?;
        Ok(exit_code(&status))
    }

    pub fn run(&self, args: &[String], to_stderr: bool) -> Result<i32> {
        if args[0] != "doctor" {
            self.ensure_config()?;
        }
        let mut env = self.msb_env();
        let mut cmd = vec![self.bin()?];
        cmd.extend_from_slice(args);
        if matches!(args[0].as_str(), "create" | "start") && self.cfg.host_credentials {
            for (name, path) in &self.cfg.host_secret_files {
                let text = fs::read_to_string(path).map_err(|error| {
                    SbError::msg(format!("读不到宿主凭据 {name}（{path}）：{error}"))
                })?;
                env.insert(name.clone(), text.trim().to_string());
            }
            let mut extra = Vec::new();
            if !self.cfg.home.is_empty() {
                extra.push(format!("{}/.nix-profile/bin", self.cfg.home));
            }
            if let Ok(user) = std::env::var("USER")
                && !user.is_empty()
            {
                extra.push(format!("/etc/profiles/per-user/{user}/bin"));
            }
            if let Some(sec_run) = resolve_executable("sec-run", &extra) {
                cmd.insert(0, sec_run.to_string_lossy().into_owned());
            }
        }
        self.spawn_and_status(&cmd, &env, to_stderr)
    }

    pub fn capture(&self, args: &[String]) -> Result<Output> {
        let mut command = Command::new(self.bin()?);
        command.args(args).env_clear().envs(self.msb_env());
        Ok(command.output()?)
    }

    pub fn inspect(&self, name: &str) -> Result<Option<MsbInspect>> {
        let output = self.capture(&strs(&["inspect", name, "--format", "json"]))?;
        if !output.status.success() {
            return Ok(None);
        }
        Ok(serde_json::from_slice(&output.stdout).ok())
    }

    pub fn must(&self, args: &[String], to_stderr: bool) -> Result<()> {
        let rc = self.run(args, to_stderr)?;
        if rc != 0 {
            bail!("msb {} 失败 (退出码 {rc})", args[0]);
        }
        Ok(())
    }

    pub fn status(&self, name: &str) -> Result<String> {
        Ok(self
            .inspect(name)?
            .map(|state| state.status)
            .unwrap_or_default())
    }

    pub fn wait_running(&self, name: &str) -> Result<()> {
        for _ in 0..30 {
            if self.status(name)? == "Running" {
                return Ok(());
            }
            sleep(Duration::from_millis(500));
        }
        bail!("等待 VM {name} 达到 Running 状态超时");
    }
}
