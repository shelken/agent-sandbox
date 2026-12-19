use std::cell::OnceCell;
use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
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
use crate::util::{exit_code, find_in_path, resolve_executable, write_atomic_private};

const MISSING: &str = "找不到 msb，请执行 mise use -g microsandbox";
const FINGERPRINT_LABEL: &str = "ceiling_fingerprint";

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct MsbResources {
    pub cpus: Option<Value>,
    pub memory_mib: Option<Value>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct MsbConfig {
    pub resources: Option<MsbResources>,
    pub labels: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct MsbInspect {
    pub status: String,
    pub active_config: Option<MsbConfig>,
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

pub struct Msb<'a> {
    cfg: &'a Config,
    bin: OnceCell<PathBuf>,
    pub(super) runtime_secrets: Option<&'a BTreeMap<String, String>>,
}

fn stderr_stdio() -> Result<Stdio> {
    let owned = io::stderr().as_fd().try_clone_to_owned()?;
    Ok(Stdio::from(owned))
}

impl<'a> Msb<'a> {
    pub fn new(cfg: &'a Config) -> Self {
        Self {
            cfg,
            bin: OnceCell::new(),
            runtime_secrets: None,
        }
    }

    pub(crate) fn for_dispatch(cfg: &'a Config, secrets: &'a BTreeMap<String, String>) -> Self {
        Self {
            runtime_secrets: Some(secrets),
            ..Self::new(cfg)
        }
    }

    fn config_path(&self) -> (String, bool) {
        if !self.cfg.msb_config.is_empty() {
            return (self.cfg.msb_config.clone(), true);
        }
        let default = format!("{}/microsandbox-config.json", self.cfg.msb_home);
        (default, false)
    }

    fn apply_env(&self, command: &mut Command) {
        command.env("MSB_HOME", &self.cfg.msb_home);
        let (path, explicit) = self.config_path();
        if explicit || Path::new(&path).is_file() {
            command.env("MSB_CONFIG_PATH", path);
        }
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
        write_atomic_private(path, serde_json::to_string_pretty(&conf)?.as_bytes())
    }

    fn find(&self) -> Option<PathBuf> {
        if let Some(path) = super::tools::find("msb") {
            return Some(path);
        }
        if self.cfg.home.is_empty() {
            return None;
        }
        let shim = Path::new(&self.cfg.home).join(".local/share/mise/shims/msb");
        let output = Command::new(&shim)
            .env("MISE_AUTO_INSTALL", "false")
            .arg("--version")
            .output()
            .ok()?;
        output.status.success().then_some(shim)
    }

    pub(crate) fn find_sec_run(&self) -> Option<PathBuf> {
        let mut extra = Vec::new();
        if !self.cfg.home.is_empty() {
            extra.push(PathBuf::from(format!("{}/.nix-profile/bin", self.cfg.home)));
        }
        if let Ok(user) = std::env::var("USER")
            && !user.is_empty()
        {
            extra.push(PathBuf::from(format!("/etc/profiles/per-user/{user}/bin")));
        }
        resolve_executable("sec-run", &extra)
    }

    pub fn bin(&self) -> Result<&Path> {
        let path = match self.bin.get() {
            Some(path) => path,
            None => {
                let found = self.find().ok_or_else(|| SbError::msg(MISSING))?;
                self.bin.get_or_init(|| found)
            }
        };
        Ok(path)
    }

    pub fn ensure_installed(&self) -> Result<()> {
        if self.bin().is_ok() {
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
        let _ = self.bin.set(PathBuf::from(found));
        Ok(())
    }

    fn run_args(&self, args: &[OsString], to_stderr: bool) -> Result<i32> {
        let subcmd = args.first().and_then(|arg| arg.to_str()).unwrap_or("");
        if subcmd != "doctor" {
            self.ensure_config()?;
        }
        let starting = matches!(subcmd, "create" | "start");
        let wrap_credentials =
            starting && self.cfg.host_credentials && self.runtime_secrets.is_none();
        let mut command = if wrap_credentials && let Some(sec_run) = self.find_sec_run() {
            let mut command = Command::new(sec_run);
            command.arg(self.bin()?);
            command
        } else {
            Command::new(self.bin()?)
        };
        command.args(args);
        self.apply_env(&mut command);
        if wrap_credentials {
            for (name, path) in &self.cfg.host_secret_files {
                let text = fs::read_to_string(path).map_err(|error| {
                    SbError::msg(format!("读不到宿主凭据 {name}（{path}）：{error}"))
                })?;
                command.env(name, text.trim());
            }
        }
        if starting && let Some(secrets) = self.runtime_secrets {
            command.envs(secrets);
        }
        if to_stderr {
            command.stdout(stderr_stdio()?);
        }
        let status = command.status()?;
        let rc = exit_code(&status);
        // 进程被信号终止时按 POSIX 惯例返回 128+信号号（如 SIGINT=130），exit_code 的负值
        // 只供 worker.rs 记录 agent_rc 用
        Ok(if rc < 0 { 128 - rc } else { rc })
    }

    pub fn run(
        &self,
        args: impl IntoIterator<Item = impl AsRef<OsStr>>,
        to_stderr: bool,
    ) -> Result<i32> {
        let args: Vec<OsString> = args
            .into_iter()
            .map(|arg| arg.as_ref().to_os_string())
            .collect();
        self.run_args(&args, to_stderr)
    }

    pub fn capture(&self, args: impl IntoIterator<Item = impl AsRef<OsStr>>) -> Result<Output> {
        let mut command = Command::new(self.bin()?);
        command.args(args);
        self.apply_env(&mut command);
        Ok(command.output()?)
    }

    fn inspect_output(&self, name: &str) -> Result<Option<Output>> {
        let _ = self.bin()?;
        let (_, explicit) = self.config_path();
        // 未显式指定 msb_config 且 MSB_HOME 尚未创建时，跳过调用 msb inspect，避免只读查询建出空 db 目录
        if !explicit && !Path::new(&self.cfg.msb_home).is_dir() {
            return Ok(None);
        }
        Ok(Some(self.capture(["inspect", name, "--format", "json"])?))
    }

    pub fn inspect(&self, name: &str) -> Result<Option<MsbInspect>> {
        let Some(output) = self.inspect_output(name)? else {
            return Ok(None);
        };
        if !output.status.success() {
            return Ok(None);
        }
        Ok(serde_json::from_slice(&output.stdout).ok())
    }

    pub(super) fn inspect_for_probe(&self, name: &str) -> Result<Option<MsbInspect>> {
        let Some(output) = self.inspect_output(name)? else {
            return Ok(None);
        };
        if !output.status.success() {
            // inspect 的非零退出码同时表示 VM 不存在和运行时故障。
            let list = self.capture(["list", "--quiet"])?;
            let names = String::from_utf8_lossy(&list.stdout);
            if list.status.success() && !names.lines().any(|line| line.trim() == name) {
                return Ok(None);
            }
            bail!("msb inspect 失败: {}", crate::util::output_detail(&output));
        }
        let state: MsbInspect = serde_json::from_slice(&output.stdout)?;
        if state.status.is_empty() {
            bail!("msb inspect 未返回 VM 状态");
        }
        Ok(Some(state))
    }

    pub fn must(
        &self,
        args: impl IntoIterator<Item = impl AsRef<OsStr>>,
        to_stderr: bool,
    ) -> Result<()> {
        let args: Vec<OsString> = args
            .into_iter()
            .map(|arg| arg.as_ref().to_os_string())
            .collect();
        let subcmd = args.first().and_then(|arg| arg.to_str()).unwrap_or("");
        let rc = self.run_args(&args, to_stderr)?;
        if rc != 0 {
            bail!("msb {subcmd} 失败 (退出码 {rc})");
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
