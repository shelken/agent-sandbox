use std::path::Path;
use std::time::Duration;

use crate::config::{Config, GUEST_SYNC, VM_NAME};
use crate::error::Result;
use crate::runtime::locks::{FileLock, LockError};
use crate::runtime::mirror;
use crate::runtime::msb::Msb;

pub fn run_locked(cfg: &Config, msb: &Msb, to_stderr: bool) -> Result<i32> {
    let lock_path = Path::new(&cfg.mise_host_dir).join(".sync.lock");
    let _lock = match FileLock::acquire(&lock_path, Duration::from_secs(600)) {
        Ok(lock) => lock,
        Err(LockError::Timeout) => {
            eprintln!(
                "[-] 错误: 获取共用 mise 目录写锁超时 (600s): {}",
                lock_path.display()
            );
            return Ok(1);
        }
        Err(LockError::Io(error)) => return Err(error),
    };
    let mut args = vec![
        "exec".to_string(),
        VM_NAME.to_string(),
        "--stream".to_string(),
        "--no-stdin".to_string(),
    ];
    args.extend(mirror::exec_env_args(cfg)?);
    args.extend(["--".to_string(), "bash".to_string(), GUEST_SYNC.to_string()]);
    msb.run(&args, to_stderr)
}
