//! 单实例保护：用数据目录里的文件锁，避免重复双击启动多个进程抢同一个库。
//!
//! - 锁由操作系统持有：进程崩溃/被杀时自动释放，不会留下「幽灵锁」
//! - 第二个实例启动时不抢数据库，而是读取第一个实例写下的 `server.url`
//!   并直接打开浏览器，用户体验就是「又点了一次，页面打开了」
//!
//! Unix 用 `flock`，Windows 用 `LockFileEx`；其它平台退化为不做限制。

use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

/// 锁文件名（位于数据目录）。
pub const LOCK_FILE: &str = "wormail.lock";
/// 正在运行的实例把真实访问地址写在这里（端口降级后也能拿到）。
pub const URL_FILE: &str = "server.url";

pub struct InstanceGuard {
    // 持有文件句柄即持有锁，drop 时释放
    _file: File,
    path: PathBuf,
}

impl InstanceGuard {
    pub fn path(&self) -> &Path {
        &self.path
    }
}

pub enum Instance {
    /// 拿到锁，可以继续启动
    Acquired(InstanceGuard),
    /// 已有实例在运行（附它的访问地址，可能没有）
    AlreadyRunning(Option<String>),
}

impl Instance {
    pub fn acquire(data_dir: &Path) -> std::io::Result<Instance> {
        std::fs::create_dir_all(data_dir)?;
        let path = data_dir.join(LOCK_FILE);
        let mut file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&path)?;

        if !try_lock(&file)? {
            return Ok(Instance::AlreadyRunning(read_url(data_dir)));
        }

        // 记下 PID，方便用户手动排查
        let _ = file.set_len(0);
        let _ = writeln!(file, "pid={}", std::process::id());
        let _ = file.flush();

        Ok(Instance::Acquired(InstanceGuard { _file: file, path }))
    }
}

/// 运行中的实例把真实地址写下来，供第二个实例打开浏览器。
pub fn write_url(data_dir: &Path, url: &str) {
    let _ = std::fs::write(data_dir.join(URL_FILE), url);
}

pub fn read_url(data_dir: &Path) -> Option<String> {
    let path = data_dir.join(URL_FILE);
    let mut text = String::new();
    File::open(path).ok()?.read_to_string(&mut text).ok()?;
    let url = text.trim();
    if url.starts_with("http://") || url.starts_with("https://") {
        Some(url.to_string())
    } else {
        None
    }
}

#[cfg(unix)]
fn try_lock(file: &File) -> std::io::Result<bool> {
    use std::os::unix::io::AsRawFd;

    let rc = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
    if rc == 0 {
        return Ok(true);
    }
    let err = std::io::Error::last_os_error();
    if err.raw_os_error() == Some(libc::EWOULDBLOCK) {
        Ok(false)
    } else {
        Err(err)
    }
}

#[cfg(windows)]
fn try_lock(file: &File) -> std::io::Result<bool> {
    use std::os::windows::io::AsRawHandle;

    #[repr(C)]
    struct Overlapped {
        internal: usize,
        internal_high: usize,
        offset: u32,
        offset_high: u32,
        event: *mut std::ffi::c_void,
    }

    const LOCKFILE_FAIL_IMMEDIATELY: u32 = 0x0000_0001;
    const LOCKFILE_EXCLUSIVE_LOCK: u32 = 0x0000_0002;
    const ERROR_LOCK_VIOLATION: i32 = 33;

    // edition 2024 要求 extern 块本身标 unsafe
    unsafe extern "system" {
        fn LockFileEx(
            file: *mut std::ffi::c_void,
            flags: u32,
            reserved: u32,
            bytes_low: u32,
            bytes_high: u32,
            overlapped: *mut Overlapped,
        ) -> i32;
    }

    let mut overlapped = Overlapped {
        internal: 0,
        internal_high: 0,
        offset: 0,
        offset_high: 0,
        event: std::ptr::null_mut(),
    };
    let ok = unsafe {
        LockFileEx(
            file.as_raw_handle() as *mut std::ffi::c_void,
            LOCKFILE_EXCLUSIVE_LOCK | LOCKFILE_FAIL_IMMEDIATELY,
            0,
            1,
            0,
            &mut overlapped,
        )
    };
    if ok != 0 {
        return Ok(true);
    }
    let err = std::io::Error::last_os_error();
    if err.raw_os_error() == Some(ERROR_LOCK_VIOLATION) {
        Ok(false)
    } else {
        Err(err)
    }
}

#[cfg(not(any(unix, windows)))]
fn try_lock(_file: &File) -> std::io::Result<bool> {
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn second_acquire_is_rejected_and_url_roundtrips() {
        let dir = tempfile::tempdir().unwrap();
        let first = Instance::acquire(dir.path()).expect("first acquire");
        assert!(matches!(first, Instance::Acquired(_)));

        write_url(dir.path(), "http://127.0.0.1:18765");
        match Instance::acquire(dir.path()).expect("second acquire") {
            Instance::AlreadyRunning(url) => {
                assert_eq!(url.as_deref(), Some("http://127.0.0.1:18765"))
            }
            Instance::Acquired(_) => panic!("同一目录不应允许第二个实例"),
        }

        drop(first);
        // 释放后可以再次获取
        assert!(matches!(
            Instance::acquire(dir.path()).expect("reacquire"),
            Instance::Acquired(_)
        ));
    }

    #[test]
    fn read_url_ignores_garbage() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(URL_FILE), "not a url").unwrap();
        assert_eq!(read_url(dir.path()), None);
        assert_eq!(read_url(&dir.path().join("missing")), None);
    }
}
