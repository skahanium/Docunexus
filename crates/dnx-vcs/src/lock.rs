//! 单写者写锁：排他创建 `.dnx/lock`（[版本管理设计 §7]）。
//!
//! 写操作开始时取锁，结束时由 [`WriteLock`] 的 `Drop` 自动删除。发现锁已经存在时，库层只如实
//! 报告锁文件里的进程号与时间，**不自动判断持锁进程是否还活着，也不自动删锁**——进程号可能被
//! 复用，自动判断不可靠；静默删锁还可能抢掉正在工作的进程的锁。是否移除由调用方让用户确认
//! 之后显式调用 [`Repository::force_remove_lock`]。
//!
//! [版本管理设计 §7]: ../../docs/长期/版本管理设计.md

use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::error::VcsError;
use crate::store::Repository;

/// 锁文件里记录的信息，只用来说明是哪个进程、从何时起占着锁。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LockInfo {
    /// 持有锁的进程号；锁文件为空或损坏时为 `None`。
    pub pid: Option<u32>,
    /// 取得锁的时间（Unix 秒）；锁文件为空或损坏时为 `None`。
    pub timestamp: Option<u64>,
}

/// 持有期间写锁一直存在的凭证。离开作用域时删除 `.dnx/lock`。
#[derive(Debug)]
pub struct WriteLock {
    path: PathBuf,
}

impl WriteLock {
    /// 排他创建 `dnx_dir/lock` 并取得写锁。锁已被占用时返回 [`VcsError::Locked`]，
    /// 带上锁文件里记录的进程号与时间。
    pub fn acquire(dnx_dir: &Path) -> Result<Self, VcsError> {
        let path = dnx_dir.join("lock");
        let mut file = match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(file) => file,
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {
                let info = read_lock_info(&path);
                return Err(VcsError::Locked {
                    pid: info.pid,
                    timestamp: info.timestamp,
                });
            }
            Err(err) => return Err(VcsError::io(&path, "获取写锁", err)),
        };

        let content = format!(
            "pid={}\ntimestamp={}\n",
            std::process::id(),
            unix_seconds_now()
        );
        if let Err(err) = file
            .write_all(content.as_bytes())
            .and_then(|()| file.sync_all())
        {
            // 锁文件已经建出来却没写完整：撤掉它，别留下一把内容为空的锁。
            drop(file);
            let _ = fs::remove_file(&path);
            return Err(VcsError::io(&path, "写入锁文件", err));
        }
        Ok(Self { path })
    }

    /// 锁文件的路径。
    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for WriteLock {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

impl Repository {
    /// 取得这个版本库的写锁。持有期间其他写操作会被拒绝，直到返回的 [`WriteLock`] 被丢弃。
    pub fn acquire_lock(&self) -> Result<WriteLock, VcsError> {
        WriteLock::acquire(&self.dnx_dir())
    }

    /// 只读地查看当前的锁：没有锁返回 `None`。不删除任何东西。
    pub fn inspect_lock(&self) -> Result<Option<LockInfo>, VcsError> {
        let path = self.lock_path();
        match fs::metadata(&path) {
            Ok(_) => Ok(Some(read_lock_info(&path))),
            Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(err) => Err(VcsError::io(&path, "查看写锁", err)),
        }
    }

    /// 显式移除遗留的锁，返回是否真的删掉了文件。
    ///
    /// **调用方必须先让用户确认没有别的进程正在写**。这是唯一会删掉别人锁的入口；
    /// 库的其他地方从不自动删锁。
    pub fn force_remove_lock(&self) -> Result<bool, VcsError> {
        let path = self.lock_path();
        match fs::remove_file(&path) {
            Ok(()) => Ok(true),
            Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(err) => Err(VcsError::io(&path, "移除写锁", err)),
        }
    }
}

/// 读出锁文件里的进程号与时间。文件为空、不是 UTF-8或格式不对时，读不出的字段记为 `None`。
fn read_lock_info(path: &Path) -> LockInfo {
    let mut info = LockInfo {
        pid: None,
        timestamp: None,
    };
    let Ok(text) = fs::read_to_string(path) else {
        return info;
    };
    for line in text.lines() {
        if let Some(value) = line.strip_prefix("pid=") {
            info.pid = value.trim().parse().ok();
        } else if let Some(value) = line.strip_prefix("timestamp=") {
            info.timestamp = value.trim().parse().ok();
        }
    }
    info
}

/// 当前时间的 Unix 秒。系统时钟早于 1970 年时记为 0——这个数只用于给人看。
fn unix_seconds_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::Scratch;

    /// 在临时目录里建好版本库并返回。
    fn initialized(tag: &str) -> (Scratch, Repository) {
        let dir = Scratch::new(tag);
        let repository = Repository::init(&dir).expect("初始化应成功");
        (dir, repository)
    }

    #[test]
    fn acquiring_the_lock_writes_the_pid_and_the_time() {
        let (dir, repository) = initialized("lock-content");
        let before = unix_seconds_now();

        let lock = repository.acquire_lock().expect("首次取锁应成功");

        let after = unix_seconds_now();
        let text = fs::read_to_string(dir.join(".dnx/lock")).expect("锁文件应存在");
        let timestamp: u64 = text
            .lines()
            .find_map(|line| line.strip_prefix("timestamp="))
            .expect("锁文件应有 timestamp 行")
            .parse()
            .expect("timestamp 应是整数");
        assert_eq!(
            text,
            format!("pid={}\ntimestamp={timestamp}\n", std::process::id())
        );
        assert!(
            before <= timestamp && timestamp <= after,
            "时间戳应在取锁前后之间"
        );

        let info = repository.inspect_lock().expect("查看应成功");
        assert_eq!(
            info,
            Some(LockInfo {
                pid: Some(std::process::id()),
                timestamp: Some(timestamp),
            })
        );
        assert_eq!(lock.path(), dir.join(".dnx/lock"));
    }

    #[test]
    fn the_lock_is_exclusive_while_held() {
        let (_dir, repository) = initialized("lock-exclusive");
        let _held = repository.acquire_lock().expect("首次取锁应成功");

        let err = WriteLock::acquire(&_dir.join(".dnx")).expect_err("持有期间不能再取锁");
        assert!(
            matches!(err, VcsError::Locked { pid: Some(pid), timestamp: Some(_) } if pid == std::process::id()),
            "{err}"
        );

        // 另一个句柄指向同一个版本库，同样被拒绝。
        let other = Repository::open(&_dir).expect("应能打开");
        assert!(matches!(other.acquire_lock(), Err(VcsError::Locked { .. })));
    }

    #[test]
    fn dropping_the_lock_releases_it() {
        let (dir, repository) = initialized("lock-drop");
        let lock = repository.acquire_lock().expect("取锁应成功");
        assert!(dir.join(".dnx/lock").is_file());

        drop(lock);

        assert!(!dir.join(".dnx/lock").exists(), "离开作用域后锁应被删除");
        assert_eq!(repository.inspect_lock().expect("查看应成功"), None);
        repository.acquire_lock().expect("释放后应能再次取锁");
    }

    #[test]
    fn a_stale_lock_is_reported_and_removed_only_on_request() {
        let (dir, repository) = initialized("lock-stale");
        fs::write(dir.join(".dnx/lock"), "pid=4242\ntimestamp=1700000000\n").expect("应能写入");

        let err = repository.acquire_lock().expect_err("有遗留锁时不应取到锁");
        assert_eq!(
            err,
            VcsError::Locked {
                pid: Some(4242),
                timestamp: Some(1_700_000_000),
            }
        );
        // 取锁失败不会动那把锁。
        assert_eq!(
            repository.inspect_lock().expect("查看应成功"),
            Some(LockInfo {
                pid: Some(4242),
                timestamp: Some(1_700_000_000),
            })
        );

        assert!(repository.force_remove_lock().expect("移除应成功"));
        assert!(
            !repository.force_remove_lock().expect("再次移除不应报错"),
            "已经没有锁了"
        );
        repository.acquire_lock().expect("移除遗留锁后应能取锁");
    }

    #[test]
    fn an_empty_or_corrupt_lock_still_blocks_writing() {
        let (dir, repository) = initialized("lock-corrupt");
        let expected = VcsError::Locked {
            pid: None,
            timestamp: None,
        };

        fs::write(dir.join(".dnx/lock"), "").expect("应能写入");
        assert_eq!(
            repository.acquire_lock().expect_err("空锁文件也算被占用"),
            expected
        );
        assert_eq!(
            repository.inspect_lock().expect("查看应成功"),
            Some(LockInfo {
                pid: None,
                timestamp: None,
            })
        );

        fs::write(dir.join(".dnx/lock"), "随便写的").expect("应能写入");
        assert_eq!(
            repository.acquire_lock().expect_err("损坏的锁也算被占用"),
            expected
        );

        fs::write(dir.join(".dnx/lock"), "pid=abc\ntimestamp=12").expect("应能写入");
        assert_eq!(
            repository.inspect_lock().expect("查看应成功"),
            Some(LockInfo {
                pid: None,
                timestamp: Some(12),
            }),
            "读得出的字段照常报告，读不出的记为未知；行尾没有换行也能读"
        );
    }

    #[test]
    fn inspecting_an_unlocked_repository_reports_no_lock() {
        let (_dir, repository) = initialized("lock-none");
        assert_eq!(repository.inspect_lock().expect("查看应成功"), None);
        assert!(
            !repository
                .force_remove_lock()
                .expect("没有锁时移除不应报错")
        );
    }
}
