//! 原子写：先写同目录的临时文件，`fsync` 落盘后再 `rename`（C-15 / C-58、[ADR-0003]）。
//!
//! 模板保存与 docx 导出共用这一份，不各写一遍。失败时清理临时文件，不留半截文件。
//!
//! [ADR-0003]: ../../docs/长期/ADR/0003-属性存TOML而非数据库.md

use std::fs::OpenOptions;
use std::io::Write;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

/// 临时文件名的序号：同一进程内保证 `<pid>-<seq>` 不重复。
static TEMP_SEQUENCE: AtomicU64 = AtomicU64::new(0);

/// 原子地把 `bytes` 写成 `path`。
///
/// 步骤：同目录临时文件 `.<文件名>.<pid>-<seq>.tmp` → `write_all` → `sync_all` → `rename`。
/// `rename` 在同一目录内是原子的，读者要么看到旧文件、要么看到完整的新文件；
/// 任一步失败都删除临时文件。
pub fn write_atomically(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let Some(name) = path.file_name() else {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "路径里没有文件名",
        ));
    };
    let mut temporary_name = std::ffi::OsString::from(".");
    temporary_name.push(name);
    temporary_name.push(format!(
        ".{}-{}.tmp",
        std::process::id(),
        TEMP_SEQUENCE.fetch_add(1, Ordering::Relaxed)
    ));
    let temporary = path.with_file_name(temporary_name);

    let write_result = (|| -> std::io::Result<()> {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        Ok(())
    })();
    if let Err(err) = write_result {
        let _ = std::fs::remove_file(&temporary);
        return Err(err);
    }
    if let Err(err) = std::fs::rename(&temporary, path) {
        let _ = std::fs::remove_file(&temporary);
        return Err(err);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU32, Ordering};

    /// 每个用例一个独立目录（进程号 + 递增序号），用完删掉。
    fn scratch(tag: &str) -> PathBuf {
        static COUNTER: AtomicU32 = AtomicU32::new(0);
        let dir = std::env::temp_dir().join(format!(
            "dnx-atomic-{}-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed),
            tag
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("临时目录应能建");
        dir
    }

    fn leftovers(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(dir)
            .expect("目录应可读")
            .filter_map(|entry| entry.ok())
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .filter(|name| name.ends_with(".tmp"))
            .collect();
        names.sort();
        names
    }

    #[test]
    fn writes_a_new_file_and_replaces_an_existing_one() {
        let dir = scratch("replace");
        let target = dir.join("out.docx");

        write_atomically(&target, "第一版".as_bytes()).expect("第一次写入应成功");
        assert_eq!(std::fs::read(&target).unwrap(), "第一版".as_bytes());

        write_atomically(&target, "第二版字节更长".as_bytes()).expect("覆盖写入应成功");
        assert_eq!(std::fs::read(&target).unwrap(), "第二版字节更长".as_bytes());
        assert!(leftovers(&dir).is_empty(), "不留临时文件");

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_missing_directory_is_an_error_and_leaves_nothing_behind() {
        let dir = scratch("missing");
        let target = dir.join("不存在的子目录").join("out.docx");

        let err = write_atomically(&target, b"x").expect_err("目录不存在应报错");
        assert_eq!(err.kind(), std::io::ErrorKind::NotFound);
        assert!(!target.exists());
        assert!(leftovers(&dir).is_empty());

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_path_without_a_file_name_is_rejected() {
        let err = write_atomically(Path::new(".."), b"x").expect_err("没有文件名应报错");
        assert_eq!(err.kind(), std::io::ErrorKind::InvalidInput);
    }

    #[test]
    fn binary_content_survives_untouched() {
        let dir = scratch("binary");
        let target = dir.join("out.docx");
        // docx 是 ZIP：前两个字节是 `PK`，中间有 0x00 与 0xFF
        let bytes: Vec<u8> = vec![b'P', b'K', 0x00, 0xFF, 0x0A, 0x0D, 0x1A];
        write_atomically(&target, &bytes).expect("写入应成功");
        assert_eq!(std::fs::read(&target).unwrap(), bytes);

        std::fs::remove_dir_all(&dir).ok();
    }
}
