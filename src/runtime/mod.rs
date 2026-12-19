pub mod locks;
pub mod mirror;
pub mod msb;
pub mod snapshot;
pub mod sync;
pub(crate) mod tools;

use std::ffi::OsStr;
use std::fs;
use std::path::Path;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::bail;
use crate::config::{
    Config, GUEST_CONFIG_MOUNT, GUEST_DATA_DIR, GUEST_LAUNCHER, GUEST_STATUS, MISE_GUEST_MOUNT,
    RUNTIME_MOUNT, VM_NAME,
};
use crate::error::{Result, SbError};
use crate::runtime::locks::{FileLock, LockError};
use crate::runtime::msb::Msb;
use crate::util::{PrivateTempFile, SigintGuard, exit_code, real_path, sha256_hex};

const MISE_PLACEHOLDER: &str = "__SB_MISE_HOST__";
const RUNTIME_PLACEHOLDER: &str = "__SB_RUNTIME_HOST__";

#[derive(Debug, Clone)]
pub struct Desired {
    pub volume: String,
    pub volume_size: String,
    pub mise_host_dir: String,
    pub runtime_host_dir: String,
    image: String,
    cpus: i64,
    memory: String,
    mount_nix_store: bool,
    config_mount: String,
    root_mounts: Vec<String>,
    network: Map<String, Value>,
    secrets: Map<String, Value>,
    idle_timeout: Option<String>,
}

impl Desired {
    fn conf_value(&self, mise_host: &str, runtime_host: &str) -> Value {
        let mut mounts = vec![json!({
            "named": self.volume,
            "target": GUEST_DATA_DIR,
        })];
        if self.mount_nix_store {
            mounts.push(Value::String(
                "/nix/store:/nix/store:ro,stat-virt=relaxed".to_string(),
            ));
        }
        mounts.push(Value::String(self.config_mount.clone()));
        mounts.push(Value::String(format!("{mise_host}:{MISE_GUEST_MOUNT}:rw")));
        mounts.push(Value::String(format!(
            "{runtime_host}:{RUNTIME_MOUNT}:ro,stat-virt=relaxed"
        )));
        mounts.extend(
            self.root_mounts
                .iter()
                .map(|root| Value::String(format!("{root}:{root}"))),
        );
        let mut conf = Map::new();
        conf.insert("image".to_string(), Value::String(self.image.clone()));
        conf.insert("cpus".to_string(), Value::from(self.cpus));
        conf.insert("memory".to_string(), Value::String(self.memory.clone()));
        conf.insert("mounts".to_string(), Value::Array(mounts));
        conf.insert("network".to_string(), Value::Object(self.network.clone()));
        if !self.secrets.is_empty() {
            conf.insert("secrets".to_string(), Value::Object(self.secrets.clone()));
        }
        if let Some(idle_timeout) = &self.idle_timeout {
            conf.insert(
                "idle_timeout".to_string(),
                Value::String(idle_timeout.clone()),
            );
        }
        Value::Object(conf)
    }

    pub fn fingerprint(&self) -> String {
        let conf = self.conf_value(MISE_PLACEHOLDER, RUNTIME_PLACEHOLDER);
        let canonical = serde_json::to_string(&conf).unwrap_or_default();
        sha256_hex(format!("{canonical}\n").as_bytes())
    }

    pub fn msb_conf(&self) -> Value {
        self.conf_value(&self.mise_host_dir, &self.runtime_host_dir)
    }
}

pub enum CountError {
    Busy(String),
    Other(SbError),
}

pub fn lifecycle_lock(cfg: &Config, action: &str) -> Result<FileLock> {
    let path = cfg.lock_dir().join("sb-main.lock");
    match FileLock::acquire(&path, Duration::from_secs(300)) {
        Ok(lock) => Ok(lock),
        Err(LockError::Timeout) => Err(SbError::msg(format!(
            "获取生命周期锁超时 (300s): {}，主 VM {VM_NAME} 生命周期锁被其他进程长期持有，放弃本次{action}",
            path.display()
        ))),
        Err(LockError::Io(error)) => Err(error),
    }
}

pub fn prepare(cfg: &Config) -> Result<()> {
    for root in &cfg.ceiling.mount_roots {
        fs::create_dir_all(root)?;
    }
    ensure_mise_dir(cfg, true)?;
    snapshot::ensure_published(cfg)?;
    snapshot::ensure_runtime(cfg)?;
    Ok(())
}

fn ensure_mise_dir(cfg: &Config, create: bool) -> Result<()> {
    let path = Path::new(&cfg.mise_host_dir);
    if cfg.external_publish {
        if path.is_dir() {
            return Ok(());
        }
        return Err(SbError::msg(format!(
            "共用 mise 目录不存在：{}，请先初始化共用 mise 目录",
            cfg.mise_host_dir
        )));
    }
    if create {
        for subdirectory in ["", "data", "cache"] {
            fs::create_dir_all(path.join(subdirectory))?;
        }
    }
    Ok(())
}

pub fn desired(cfg: &Config) -> Result<Desired> {
    let ceiling = &cfg.ceiling;
    let roots: Vec<String> = ceiling
        .mount_roots
        .iter()
        .map(|root| real_path(Path::new(root)))
        .collect();
    if cfg.external_publish {
        snapshot::check_external_publish(cfg)?;
        ensure_mise_dir(cfg, false)?;
    }
    let config_mount = format!(
        "{}:{}:ro,stat-virt=relaxed",
        real_path(Path::new(&cfg.publish_dir)),
        GUEST_CONFIG_MOUNT
    );
    Ok(Desired {
        volume: ceiling.volume_name.clone(),
        volume_size: ceiling.volume_size.clone(),
        mise_host_dir: real_path(Path::new(&cfg.mise_host_dir)),
        runtime_host_dir: real_path(Path::new(&cfg.runtime_dir)),
        image: ceiling.image.clone(),
        cpus: ceiling.cpus,
        memory: ceiling.memory.clone(),
        mount_nix_store: cfg.mount_nix_store,
        config_mount,
        root_mounts: roots,
        network: ceiling.network.clone(),
        secrets: ceiling.secrets.clone(),
        idle_timeout: ceiling
            .idle_timeout
            .clone()
            .filter(|value| !value.is_empty()),
    })
}

fn count_running_contexts(msb: &Msb) -> std::result::Result<i64, CountError> {
    query_contexts(msb, "--check-busy")
}

fn query_contexts(msb: &Msb, action: &str) -> std::result::Result<i64, CountError> {
    let output = msb
        .capture(["exec", VM_NAME, "--", "bash", GUEST_LAUNCHER, action])
        .map_err(CountError::Other)?;
    let suffix = stderr_suffix(&output.stderr);
    if !output.status.success() {
        return Err(CountError::Busy(format!(
            "guest 查询退出码 {}{suffix}",
            exit_code(&output.status)
        )));
    }
    let output_text: String = String::from_utf8_lossy(&output.stdout)
        .split_whitespace()
        .collect();
    let invalid_output = || format!("guest 返回非数字输出 [{output_text}]{suffix}");
    if output_text.is_empty() || !output_text.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(CountError::Busy(invalid_output()));
    }
    output_text
        .parse::<i64>()
        .map_err(|_| CountError::Busy(invalid_output()))
}

pub fn count_contexts(msb: &Msb) -> std::result::Result<i64, CountError> {
    if msb.status(VM_NAME).map_err(CountError::Other)? != "Running" {
        return Ok(0);
    }
    count_running_contexts(msb)
}

fn stderr_suffix(stderr: &[u8]) -> String {
    let text: String = String::from_utf8_lossy(stderr)
        .chars()
        .take(400)
        .collect::<String>()
        .replace('\n', " ");
    if text.is_empty() {
        String::new()
    } else {
        format!("，stderr: {text}")
    }
}

pub fn missing_tools(msb: &Msb) -> Result<Vec<String>> {
    let output = msb.capture(["exec", VM_NAME, "--", "bash", GUEST_STATUS])?;
    if !output.status.success() {
        bail!(
            "查询 {VM_NAME} 缺失工具失败 (rc={})",
            exit_code(&output.status)
        );
    }
    let text = String::from_utf8_lossy(&output.stdout);
    Ok(text.split_whitespace().map(str::to_string).collect())
}

pub fn ensure(cfg: &Config, msb: &Msb) -> Result<()> {
    let _lock = lifecycle_lock(cfg, "启动/重建")?;
    ensure_locked(cfg, msb)
}

pub fn ensure_running(cfg: &Config, msb: &Msb) -> Result<()> {
    match msb.inspect(VM_NAME)? {
        None => {
            eprintln!("[sb] VM {VM_NAME} 尚未创建，正在自动启动...");
            ensure(cfg, msb)?;
        }
        Some(state) if state.status != "Running" => {
            eprintln!("[sb] VM {VM_NAME} 处于停止状态，正在启动...");
            let _lock = lifecycle_lock(cfg, "启动")?;
            msb.must(["start", VM_NAME], false)?;
            msb.wait_running(VM_NAME)?;
        }
        Some(_) => {}
    }
    Ok(())
}

fn ensure_locked(cfg: &Config, msb: &Msb) -> Result<()> {
    prepare(cfg)?;
    let want = desired(cfg)?;
    let fingerprint = match msb.runtime_secrets {
        Some(secrets) => sha256_hex(&serde_json::to_vec(&(
            want.fingerprint(),
            &cfg.ceiling.default_grants,
            &cfg.ceiling.default_allow,
            secrets,
        ))?),
        None => want.fingerprint(),
    };

    if !msb
        .capture(["volume", "inspect", want.volume.as_str()])?
        .status
        .success()
    {
        eprintln!(
            "[sb] 数据卷 {} 不存在，正在创建 (ext4 disk, 大小: {})...",
            want.volume, want.volume_size
        );
        let create_volume = [
            "volume",
            "create",
            want.volume.as_str(),
            "--kind",
            "disk",
            "--size",
            want.volume_size.as_str(),
        ];
        msb.must(create_volume, true)?;
    }

    reuse(cfg, msb, &want, &fingerprint)
}

fn create_vm(msb: &Msb, want: &Desired, fingerprint: &str) -> Result<()> {
    let conf_json = serde_json::to_string_pretty(&want.msb_conf())?;
    // 覆盖 msb create 期间的 SIGINT，确保 Ctrl-C 时 PrivateTempFile::drop 正常删掉含配置的临时文件
    let _guard = SigintGuard::install();
    let conf_file = PrivateTempFile::create("sb-sb-main-", ".json", conf_json.as_bytes())?;
    let label = format!("ceiling_fingerprint={fingerprint}");
    msb.must(
        [
            OsStr::new("create"),
            OsStr::new("--name"),
            OsStr::new(VM_NAME),
            OsStr::new("--conf"),
            conf_file.path().as_os_str(),
            OsStr::new("--label"),
            OsStr::new(&label),
        ],
        true,
    )
}

fn reuse(cfg: &Config, msb: &Msb, want: &Desired, fingerprint: &str) -> Result<()> {
    let Some(state) = msb.inspect(VM_NAME)? else {
        eprintln!(
            "[sb] 正在创建主 VM: {VM_NAME} (上限指纹: {})...",
            &fingerprint[..12]
        );
        create_vm(msb, want, fingerprint)?;
        msb.wait_running(VM_NAME)?;
        eprintln!("[sb] 主 VM {VM_NAME} 创建并启动成功");
        eprintln!("[sb] 首次创建自动执行 sb sync 补齐工具...");
        if sync::run_locked(cfg, msb, true)? != 0 {
            eprintln!("[sb] 首次工具自动补齐未全部完成 (可稍后通过 sb sync 补齐)");
        }
        return Ok(());
    };
    let existing = state.ceiling_fingerprint().unwrap_or("");
    if existing == fingerprint {
        if state.status == "Running" {
            eprintln!("[sb] 主 VM {VM_NAME} 正在运行且能力上限一致，复用现有 VM");
        } else {
            eprintln!("[sb] 主 VM {VM_NAME} 已存在但处于停止状态，正在启动...");
            msb.must(["start", VM_NAME], true)?;
            msb.wait_running(VM_NAME)?;
            eprintln!("[sb] 主 VM {VM_NAME} 启动成功");
        }
        return Ok(());
    }
    let busy = if state.status == "Running" {
        match count_running_contexts(msb) {
            Ok(count) => count,
            Err(CountError::Busy(error)) => {
                return Err(SbError::msg(format!(
                    "无法确认主 VM {VM_NAME} 是否有上下文在运行，本次不重建。原因: {error}；若刚从旧版升级，先执行 sb down 停止旧 VM 后重试"
                )));
            }
            Err(CountError::Other(error)) => return Err(error),
        }
    } else {
        0
    };
    if busy > 0 {
        return Err(SbError::msg(format!(
            "能力上限已变，主 VM 有 {busy} 个上下文在运行，全部退出后再启动即按新上限重建。"
        )));
    }
    eprintln!(
        "[sb] 检测到能力上限变化且主 VM {VM_NAME} 空闲，正在重建 (保留数据盘 {})...",
        want.volume
    );
    msb.capture(["stop", VM_NAME])?;
    msb.capture(["rm", "--force", VM_NAME])?;
    create_vm(msb, want, fingerprint)?;
    msb.wait_running(VM_NAME)?;
    eprintln!("[sb] 主 VM {VM_NAME} 重建完成并已启动");
    Ok(())
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct StatusData {
    pub vm_name: String,
    pub status: String,
    pub cpus: String,
    pub memory: String,
    pub vm_fingerprint: String,
    pub current_fingerprint: String,
    pub ceiling_match: String,
    #[serde(default)]
    pub busy_contexts: Option<i64>,
    pub busy_label: String,
    #[serde(default)]
    pub missing_tools: Option<Vec<String>>,
    pub missing_label: String,
}

fn value_display(value: Option<&Value>) -> String {
    match value {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Number(number)) => number.to_string(),
        Some(Value::Bool(boolean)) => boolean.to_string(),
        Some(Value::Null) | None => "-".to_string(),
        Some(other) => other.to_string(),
    }
}

fn memory_label(value: Option<&Value>) -> String {
    let Some(Value::Number(number)) = value else {
        return value_display(value);
    };
    let Some(mebibytes) = number.as_i64() else {
        return value_display(value);
    };
    if mebibytes % 1024 == 0 {
        format!("{}G", mebibytes / 1024)
    } else {
        format!("{mebibytes}M")
    }
}

pub fn status_data(cfg: &Config, msb: &Msb) -> Result<StatusData> {
    status_from_inspect(cfg, msb, msb.inspect(VM_NAME)?)
}

pub fn node_status_data(cfg: &Config, msb: &Msb, brief: bool) -> Result<StatusData> {
    let state = msb.inspect_for_probe(VM_NAME)?;
    if brief {
        return Ok(StatusData {
            status: state.map_or_else(|| "Not created".into(), |vm| vm.status),
            ..StatusData::default()
        });
    }
    status_from_inspect(cfg, msb, state)
}

fn status_from_inspect(
    cfg: &Config,
    msb: &Msb,
    state: Option<msb::MsbInspect>,
) -> Result<StatusData> {
    let mut data = StatusData {
        vm_name: VM_NAME.to_string(),
        status: "Not created".to_string(),
        cpus: "-".to_string(),
        memory: "-".to_string(),
        vm_fingerprint: "-".to_string(),
        busy_contexts: Some(0),
        busy_label: "idle".to_string(),
        missing_label: "-".to_string(),
        ..StatusData::default()
    };

    if let Some(state) = state {
        data.status = state.status.clone();
        data.cpus = value_display(state.resource_cpus());
        data.memory = memory_label(state.resource_memory_mib());
        data.vm_fingerprint = state.ceiling_fingerprint().unwrap_or("-").to_string();
        if state.status == "Running" {
            // 状态查询只计数，生命周期检查才清理失效的上下文。
            match query_contexts(msb, "--count-live") {
                Ok(count) => {
                    data.busy_contexts = Some(count);
                    if count > 0 {
                        data.busy_label = format!("busy ({count})");
                    }
                }
                Err(CountError::Busy(error)) => {
                    data.busy_contexts = None;
                    data.busy_label = format!("unknown ({error})");
                }
                Err(CountError::Other(error)) => return Err(error),
            }
        }
    }

    let (current_fingerprint, current_known) = match desired(cfg) {
        Ok(want) => (want.fingerprint(), true),
        Err(error) => (format!("不可用 ({error})"), false),
    };
    let ceiling_match = if data.status == "Not created" {
        "not_created"
    } else if !current_known {
        "unknown"
    } else if data.vm_fingerprint != "-" && data.vm_fingerprint == current_fingerprint {
        "consistent"
    } else {
        "inconsistent"
    };

    if data.status == "Running" {
        let tools = missing_tools(msb)?;
        data.missing_label = if tools.is_empty() {
            "无".to_string()
        } else {
            tools.join(", ")
        };
        data.missing_tools = Some(tools);
    } else if data.status != "Not created" {
        data.missing_label = "未知 (VM 未运行)".to_string();
    }

    data.current_fingerprint = current_fingerprint;
    data.ceiling_match = ceiling_match.to_string();
    Ok(data)
}

pub fn status_report(cfg: &Config, msb: &Msb) -> Result<String> {
    let data = status_data(cfg, msb)?;
    Ok(format!(
        "VM 名称: {}\nVM 状态: {}\nVM 规格: cpus={}, memory={}\n运行指纹: {}\n当前指纹: {}\n上限一致: {}\n运行状态: {}\n缺失工具: {}",
        data.vm_name,
        data.status,
        data.cpus,
        data.memory,
        data.vm_fingerprint,
        data.current_fingerprint,
        data.ceiling_match,
        data.busy_label,
        data.missing_label
    ))
}
