use std::ffi::CStr;
use std::fmt::Write as _;
use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::{ExitStatus, Output};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use sha2::{Digest, Sha256};

use crate::error::Result;

pub fn sha256_hex(data: &[u8]) -> String {
    format!("{:x}", Sha256::digest(data))
}

fn fill_random(buffer: &mut [u8]) {
    let filled = fs::File::open("/dev/urandom")
        .and_then(|mut file| file.read_exact(buffer))
        .is_ok();
    if filled {
        return;
    }
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos() as u64)
        .unwrap_or_default();
    for (index, byte) in buffer.iter_mut().enumerate() {
        *byte = (nanos >> ((index % 8) * 8)) as u8
            ^ (std::process::id() as u8).wrapping_add(index as u8);
    }
}

pub fn random_u64() -> u64 {
    let mut buffer = [0u8; 8];
    fill_random(&mut buffer);
    u64::from_ne_bytes(buffer)
}

pub fn random_hex(bytes: usize) -> String {
    let mut buffer = vec![0u8; bytes];
    fill_random(&mut buffer);
    let mut out = String::with_capacity(bytes * 2);
    for byte in buffer {
        write!(out, "{byte:02x}").expect("写入 String 不会失败");
    }
    out
}

pub fn output_detail(output: &Output) -> String {
    let stderr = String::from_utf8_lossy(&output.stderr);
    let stderr = stderr.trim();
    if !stderr.is_empty() {
        return stderr.to_string();
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stdout = stdout.trim();
    if !stdout.is_empty() {
        return stdout.to_string();
    }
    format!("退出码 {}", exit_code(&output.status))
}

pub fn non_empty_or_dash(text: &str) -> &str {
    if text.is_empty() { "-" } else { text }
}

fn utc_format(pattern: &CStr) -> String {
    let mut time = unsafe { std::mem::zeroed::<libc::tm>() };
    let mut buffer = [0 as libc::c_char; 32];
    unsafe {
        let now = libc::time(std::ptr::null_mut());
        libc::gmtime_r(&now, &mut time);
        libc::strftime(buffer.as_mut_ptr(), buffer.len(), pattern.as_ptr(), &time);
        CStr::from_ptr(buffer.as_ptr())
            .to_string_lossy()
            .into_owned()
    }
}

pub fn utc_now_iso() -> String {
    utc_format(c"%Y-%m-%dT%H:%M:%SZ")
}

pub fn utc_compact_stamp() -> String {
    utc_format(c"%Y%m%d-%H%M%S")
}

pub fn exit_code(status: &ExitStatus) -> i32 {
    status
        .code()
        .unwrap_or_else(|| -status.signal().unwrap_or(0))
}

pub fn is_executable(path: &Path) -> bool {
    fs::metadata(path)
        .is_ok_and(|metadata| metadata.is_file() && metadata.permissions().mode() & 0o111 != 0)
}

pub fn find_in_path(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .filter(|directory| !directory.as_os_str().is_empty())
        .map(|directory| directory.join(name))
        .find(|candidate| is_executable(candidate))
}

pub fn resolve_executable<P: AsRef<Path>>(name: &str, extra: &[P]) -> Option<PathBuf> {
    find_in_path(name).or_else(|| {
        extra
            .iter()
            .map(AsRef::as_ref)
            .filter(|directory| !directory.as_os_str().is_empty())
            .map(|directory| directory.join(name))
            .find(|candidate| is_executable(candidate))
    })
}

pub fn real_path(path: &Path) -> String {
    if let Ok(real) = fs::canonicalize(path) {
        return real.to_string_lossy().into_owned();
    }
    let absolute = std::env::current_dir().unwrap_or_default().join(path);
    let mut suffix = Vec::new();
    let mut current = absolute.as_path();
    while let Some(parent) = current.parent() {
        if let Ok(real) = fs::canonicalize(current) {
            let mut resolved = real;
            for part in suffix.iter().rev() {
                resolved.push(part);
            }
            return resolved.to_string_lossy().into_owned();
        }
        if let Some(name) = current.file_name() {
            suffix.push(name.to_os_string());
        }
        current = parent;
    }
    absolute.to_string_lossy().into_owned()
}

pub fn write_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    let temporary = path.with_file_name(format!(".sb-tmp-{}", random_hex(6)));
    let written = fs::write(&temporary, bytes).and_then(|()| fs::rename(&temporary, path));
    if written.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    Ok(written?)
}

// 0600 独占创建临时文件，写入后原子 rename 到目标，避免内容以默认 umask 权限落地
pub fn write_atomic_private(path: &Path, bytes: &[u8]) -> Result<()> {
    let temporary = path.with_file_name(format!(".sb-tmp-{}", random_hex(6)));
    write_private_create(&temporary, bytes)?;
    if let Err(error) = fs::rename(&temporary, path) {
        let _ = fs::remove_file(&temporary);
        return Err(error.into());
    }
    Ok(())
}

fn write_private_create(path: &Path, bytes: &[u8]) -> std::result::Result<(), std::io::Error> {
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)?;
    if let Err(error) = file.write_all(bytes) {
        let _ = fs::remove_file(path);
        return Err(error);
    }
    Ok(())
}

// RAII 私有临时文件：Drop 时自动删除，0600 独占创建防止 /tmp 下的符号链接与竞争
pub struct PrivateTempFile {
    path: PathBuf,
}

impl PrivateTempFile {
    pub fn create(prefix: &str, suffix: &str, bytes: &[u8]) -> Result<Self> {
        let path = std::env::temp_dir().join(format!("{prefix}{}{suffix}", random_hex(8)));
        write_private_create(&path, bytes)?;
        Ok(Self { path })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for PrivateTempFile {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

pub struct SigintGuard {
    old: libc::sigaction,
}

static SIGINT_RECEIVED: AtomicBool = AtomicBool::new(false);

extern "C" fn ignore_sigint(_: libc::c_int) {
    // async-signal-safe: 只置原子标志
    SIGINT_RECEIVED.store(true, Ordering::Relaxed);
}

impl SigintGuard {
    pub fn install() -> Self {
        SIGINT_RECEIVED.store(false, Ordering::Relaxed);
        // 不能用 SIG_IGN：它会被 exec 继承，导致沙箱内子进程无法被 Ctrl-C 中断。
        unsafe {
            // SAFETY: sigaction 结构体由 libc 初始化与读取，作用域内指针均有效。
            let mut action: libc::sigaction = std::mem::zeroed();
            action.sa_sigaction = ignore_sigint as *const () as usize;
            libc::sigemptyset(&mut action.sa_mask);
            action.sa_flags = 0;
            let mut old: libc::sigaction = std::mem::zeroed();
            libc::sigaction(libc::SIGINT, &action, &mut old);
            Self { old }
        }
    }

    pub fn interrupted(&self) -> bool {
        SIGINT_RECEIVED.load(Ordering::Relaxed)
    }
}

impl Drop for SigintGuard {
    fn drop(&mut self) {
        // SAFETY: self.old 来自 install 时 libc::sigaction 的有效快照。
        unsafe {
            libc::sigaction(libc::SIGINT, &self.old, std::ptr::null_mut());
        }
    }
}

pub fn shell_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

fn parse_iso_field(text: &str, start: usize, end: usize) -> Option<i32> {
    let part = text.get(start..end)?;
    part.bytes()
        .all(|byte| byte.is_ascii_digit())
        .then(|| part.parse().ok())
        .flatten()
}

fn parse_iso_zone(zone: &str) -> Option<i64> {
    if zone == "Z" || zone == "z" {
        return Some(0);
    }
    let sign = match zone.as_bytes().first()? {
        b'+' => 1,
        b'-' => -1,
        _ => return None,
    };
    let digits: String = zone[1..].chars().filter(|ch| *ch != ':').collect();
    if digits.len() != 4 || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let hours: i64 = digits[..2].parse().ok()?;
    let minutes: i64 = digits[2..].parse().ok()?;
    (hours <= 23 && minutes <= 59).then_some(sign * (hours * 3600 + minutes * 60))
}

pub fn parse_iso_timestamp(raw: &str) -> Option<f64> {
    let text = raw.trim();
    let bytes = text.as_bytes();
    if bytes.len() < 19
        || bytes[4] != b'-'
        || bytes[7] != b'-'
        || !matches!(bytes[10], b'T' | b' ')
        || bytes[13] != b':'
        || bytes[16] != b':'
    {
        return None;
    }
    let mut time = unsafe { std::mem::zeroed::<libc::tm>() };
    time.tm_year = parse_iso_field(text, 0, 4)? - 1900;
    time.tm_mon = parse_iso_field(text, 5, 7)? - 1;
    time.tm_mday = parse_iso_field(text, 8, 10)?;
    time.tm_hour = parse_iso_field(text, 11, 13)?;
    time.tm_min = parse_iso_field(text, 14, 16)?;
    time.tm_sec = parse_iso_field(text, 17, 19)?;
    let mut index = 19;
    let mut fraction = 0.0;
    if bytes.get(index) == Some(&b'.') {
        let digits = text[20..].bytes().take_while(u8::is_ascii_digit).count();
        if digits == 0 {
            return None;
        }
        fraction = format!("0.{}", &text[20..20 + digits]).parse().ok()?;
        index = 20 + digits;
    }
    let offset = if index == bytes.len() {
        0
    } else {
        parse_iso_zone(&text[index..])?
    };
    let original = (
        time.tm_year,
        time.tm_mon,
        time.tm_mday,
        time.tm_hour,
        time.tm_min,
        time.tm_sec,
    );
    let stamp = unsafe { libc::timegm(&mut time) };
    let mut check = unsafe { std::mem::zeroed::<libc::tm>() };
    unsafe { libc::gmtime_r(&stamp, &mut check) };
    let same = check.tm_year == original.0
        && check.tm_mon == original.1
        && check.tm_mday == original.2
        && check.tm_hour == original.3
        && check.tm_min == original.4
        && check.tm_sec == original.5;
    same.then_some(stamp as f64 - offset as f64 + fraction)
}
