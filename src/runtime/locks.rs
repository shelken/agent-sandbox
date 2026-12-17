use std::ffi::CString;
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::thread::sleep;
use std::time::{Duration, Instant};

use crate::error::SbError;

pub enum LockError {
    Timeout,
    Io(SbError),
}

pub struct FileLock {
    fd: i32,
}

impl FileLock {
    pub fn acquire(path: &Path, timeout: Duration) -> Result<Self, LockError> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| LockError::Io(e.into()))?;
        }
        let raw_path = CString::new(path.as_os_str().as_bytes()).map_err(|_| {
            LockError::Io(SbError::msg(format!("无效的锁路径: {}", path.display())))
        })?;
        let fd = unsafe {
            libc::open(
                raw_path.as_ptr(),
                libc::O_RDWR | libc::O_CREAT | libc::O_APPEND | libc::O_CLOEXEC,
                0o644,
            )
        };
        if fd < 0 {
            return Err(LockError::Io(io::Error::last_os_error().into()));
        }
        let deadline = Instant::now() + timeout;
        loop {
            if unsafe { libc::flock(fd, libc::LOCK_EX | libc::LOCK_NB) } == 0 {
                return Ok(Self { fd });
            }
            let error = io::Error::last_os_error();
            if error.kind() != io::ErrorKind::WouldBlock {
                unsafe { libc::close(fd) };
                return Err(LockError::Io(error.into()));
            }
            if Instant::now() >= deadline {
                unsafe { libc::close(fd) };
                return Err(LockError::Timeout);
            }
            sleep(Duration::from_millis(100));
        }
    }
}

impl Drop for FileLock {
    fn drop(&mut self) {
        unsafe { libc::close(self.fd) };
    }
}
