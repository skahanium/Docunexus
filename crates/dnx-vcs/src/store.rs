//! 对象库的磁盘布局、原子写与对象读写。
//!
//! 布局（[版本管理设计 §2.2]）：`.dnx/objects/{blob,commit}/<前 2 位>/<后 62 位>`，
//! `.dnx/tmp/` 是原子写的暂存区。路径拼接都在本模块里，对外只暴露操作。
//!
//! 两条底线：
//!
//! - **写入不留半截**：先写临时文件、`fsync`、再 `rename`。版本库内部的文件经 `.dnx/tmp/`
//!   中转；写回工作区的文件在目标文件的同目录中转（两个目录可能不在同一个卷上）。
//! - **读对象必重算 BLAKE3**：对不上就报 [`VcsError::CorruptObject`]，不静默接受、不自动修复。
//!
//! [版本管理设计 §2.2]: ../../docs/长期/版本管理设计.md

use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use crate::commit::Commit;
use crate::error::{ObjectKind, VcsError};
use crate::id::{ObjectId, validate_doc_id};

/// 版本库目录名。
const DNX_DIR: &str = ".dnx";

/// 临时文件名的序号：同一进程内保证 `<pid>-<seq>` 不重复。
static TEMP_SEQUENCE: AtomicU64 = AtomicU64::new(0);

/// 一个项目的版本库。
///
/// 用 [`Repository::init`] 建立或用 [`Repository::open`] 打开。磁盘布局是本 crate 的内部细节，
/// 调用方只通过操作方法读写，不自己拼 `.dnx/` 下的路径。
#[derive(Debug, Clone)]
pub struct Repository {
    project_root: PathBuf,
}

impl Repository {
    /// 在已有的项目目录里建立版本库。重复调用没有副作用：缺少的目录补上，已有的不动。
    ///
    /// 项目目录必须已经存在——`init` 只负责在它里面建 `.dnx/`，不替调用方建项目目录，
    /// 免得路径写错时悄悄建出一串目录。
    pub fn init(project_root: &Path) -> Result<Self, VcsError> {
        let meta = fs::metadata(project_root)
            .map_err(|err| VcsError::io(project_root, "检查项目目录", err))?;
        if !meta.is_dir() {
            return Err(VcsError::Io {
                path: project_root.to_path_buf(),
                action: "检查项目目录",
                reason: "不是目录".to_string(),
            });
        }

        let repository = Self {
            project_root: project_root.to_path_buf(),
        };
        let dnx = repository.dnx_dir();
        for dir in [
            repository.objects_dir(ObjectKind::Blob),
            repository.objects_dir(ObjectKind::Commit),
            dnx.join("refs").join("docs"),
            dnx.join("tags").join("docs"),
            repository.tmp_dir(),
        ] {
            fs::create_dir_all(&dir).map_err(|err| VcsError::io(&dir, "创建版本库目录", err))?;
        }
        Ok(repository)
    }

    /// 打开已经初始化的版本库。
    ///
    /// 只读：不写盘、不删锁、不清理 `tmp/`。没有初始化过的项目返回
    /// [`VcsError::NotInitialized`]。
    pub fn open(project_root: &Path) -> Result<Self, VcsError> {
        let dnx = project_root.join(DNX_DIR);
        match fs::metadata(&dnx) {
            Ok(meta) if meta.is_dir() => Ok(Self {
                project_root: project_root.to_path_buf(),
            }),
            Ok(_) => Err(VcsError::Io {
                path: dnx,
                action: "打开版本库",
                reason: "`.dnx` 存在，但不是目录".to_string(),
            }),
            Err(err) if err.kind() == io::ErrorKind::NotFound => Err(VcsError::NotInitialized {
                root: project_root.to_path_buf(),
            }),
            Err(err) => Err(VcsError::io(&dnx, "打开版本库", err)),
        }
    }

    /// 项目根目录。
    pub fn project_root(&self) -> &Path {
        &self.project_root
    }

    /// 写入一个 blob（原始字节，不压缩、不加密、不加头），返回它的对象 ID。
    pub fn write_blob(&self, bytes: &[u8]) -> Result<ObjectId, VcsError> {
        let id = ObjectId::hash(bytes);
        self.write_object(ObjectKind::Blob, id, bytes)?;
        Ok(id)
    }

    /// 读取 blob 的原始字节。读取时重算 BLAKE3，与对象 ID 不一致即报错。
    pub fn read_blob(&self, id: ObjectId) -> Result<Vec<u8>, VcsError> {
        self.read_object(ObjectKind::Blob, id)
    }

    /// 编码并写入一个提交对象，返回它的对象 ID。提交内容不合法时返回
    /// [`VcsError::InvalidCommit`]，不写任何文件。
    pub fn write_commit(&self, commit: &Commit) -> Result<ObjectId, VcsError> {
        let bytes = commit.encode()?;
        let id = ObjectId::hash(&bytes);
        self.write_object(ObjectKind::Commit, id, &bytes)?;
        Ok(id)
    }

    /// 读取并解析一个提交对象。读取时重算 BLAKE3；文本不合法返回
    /// [`VcsError::InvalidCommitFormat`]。
    pub fn read_commit(&self, id: ObjectId) -> Result<Commit, VcsError> {
        let bytes = self.read_object(ObjectKind::Commit, id)?;
        Commit::decode(id, &bytes)
    }

    /// 清理 `.dnx/tmp/` 里的全部残留（中断的原子写留下的临时文件），返回清理掉的条目数。
    ///
    /// 应在持有写锁时调用：那样不会有别的写操作正在这片暂存区里工作。
    pub fn clean_tmp(&self) -> Result<usize, VcsError> {
        let tmp = self.tmp_dir();
        let entries = match fs::read_dir(&tmp) {
            Ok(entries) => entries,
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(0),
            Err(err) => return Err(VcsError::io(&tmp, "读取暂存目录", err)),
        };

        let mut removed = 0;
        for entry in entries {
            let entry = entry.map_err(|err| VcsError::io(&tmp, "读取暂存目录", err))?;
            let path = entry.path();
            let is_dir = entry
                .file_type()
                .map_err(|err| VcsError::io(&path, "读取暂存目录", err))?
                .is_dir();
            let result = if is_dir {
                fs::remove_dir_all(&path)
            } else {
                fs::remove_file(&path)
            };
            result.map_err(|err| VcsError::io(&path, "清理暂存文件", err))?;
            removed += 1;
        }
        Ok(removed)
    }

    /// `.dnx/` 目录。
    pub(crate) fn dnx_dir(&self) -> PathBuf {
        self.project_root.join(DNX_DIR)
    }

    /// 锁文件 `.dnx/lock` 的路径。
    pub(crate) fn lock_path(&self) -> PathBuf {
        self.dnx_dir().join("lock")
    }

    /// 某份公文的 ref 文件路径：`.dnx/refs/docs/<doc-id>`。调用方负责先校验 `doc_id`。
    pub(crate) fn ref_path(&self, doc_id: &str) -> PathBuf {
        self.dnx_dir().join("refs").join("docs").join(doc_id)
    }

    /// 某份公文的标签目录：`.dnx/tags/docs/<doc-id>/`。调用方负责先校验 `doc_id`。
    pub(crate) fn tags_dir(&self, doc_id: &str) -> PathBuf {
        self.dnx_dir().join("tags").join("docs").join(doc_id)
    }

    /// 某个标签文件的路径。调用方负责先校验 `doc_id` 与 `name`。
    pub(crate) fn tag_path(&self, doc_id: &str, name: &str) -> PathBuf {
        self.tags_dir(doc_id).join(name)
    }

    /// 这份公文默认的工作区目录：`<项目根>/docs/<doc-id>/`。公文目录被移动或改名时，
    /// 调用方应改为自己传入实际目录。
    pub fn doc_dir(&self, doc_id: &str) -> Result<PathBuf, VcsError> {
        validate_doc_id(doc_id)?;
        Ok(self.project_root.join("docs").join(doc_id))
    }

    /// 当前时间的 Unix 秒；系统时钟早于 1970-01-01 时为 `None`。
    pub(crate) fn unix_seconds_now() -> Option<u64> {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .ok()
            .map(|elapsed| elapsed.as_secs())
    }

    /// 某一种对象的根目录：`.dnx/objects/<kind>/`。
    pub(crate) fn objects_dir(&self, kind: ObjectKind) -> PathBuf {
        self.dnx_dir().join("objects").join(kind.as_str())
    }

    /// 暂存目录 `.dnx/tmp/`。
    fn tmp_dir(&self) -> PathBuf {
        self.dnx_dir().join("tmp")
    }

    /// 一个对象的文件路径：`objects/<kind>/<前 2 位>/<后 62 位>`。
    fn object_path(&self, kind: ObjectKind, id: ObjectId) -> PathBuf {
        self.objects_dir(kind).join(id.prefix()).join(id.rest())
    }

    /// 写入对象文件。内容寻址：同一个 ID 就是同一份内容，文件已存在时不再覆盖写。
    pub(crate) fn write_blob_with_id(&self, id: ObjectId, bytes: &[u8]) -> Result<(), VcsError> {
        self.write_object(ObjectKind::Blob, id, bytes)
    }

    /// 写入对象文件。内容寻址：同一个 ID 就是同一份内容，文件已存在时不再覆盖写。
    fn write_object(&self, kind: ObjectKind, id: ObjectId, bytes: &[u8]) -> Result<(), VcsError> {
        let path = self.object_path(kind, id);
        let dir = path
            .parent()
            .expect("对象路径一定在 .dnx/objects/ 之下，有父目录");
        fs::create_dir_all(dir).map_err(|err| VcsError::io(dir, "创建对象目录", err))?;
        if path.is_file() {
            return Ok(());
        }
        self.write_via_tmp(&path, bytes)
    }

    /// 读取对象文件，并核对内容算出的哈希与对象 ID 一致。
    fn read_object(&self, kind: ObjectKind, id: ObjectId) -> Result<Vec<u8>, VcsError> {
        let path = self.object_path(kind, id);
        let bytes = match fs::read(&path) {
            Ok(bytes) => bytes,
            Err(err) if err.kind() == io::ErrorKind::NotFound => {
                return Err(VcsError::ObjectNotFound { kind, id });
            }
            Err(err) => return Err(VcsError::io(&path, "读取对象", err)),
        };
        let actual = ObjectId::hash(&bytes);
        if actual != id {
            return Err(VcsError::CorruptObject { kind, id, actual });
        }
        Ok(bytes)
    }

    /// 版本库内部文件（对象、ref、tag）的原子写：`.dnx/tmp/<pid>-<seq>.tmp` → 写入 → fsync →
    /// rename 到目标。目标目录不存在时先建好。失败时删除临时文件。
    pub(crate) fn write_via_tmp(&self, target: &Path, bytes: &[u8]) -> Result<(), VcsError> {
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent).map_err(|err| VcsError::io(parent, "写入文件", err))?;
        }
        let temporary = self.tmp_dir().join(format!(
            "{}-{}.tmp",
            std::process::id(),
            TEMP_SEQUENCE.fetch_add(1, Ordering::Relaxed),
        ));
        let result = write_then_rename(&temporary, target, bytes);
        if let Err(err) = result {
            let _ = fs::remove_file(&temporary);
            return Err(VcsError::io(target, "写入文件", err));
        }
        Ok(())
    }
}

/// 写临时文件、落盘，再改名成目标文件。调用方负责在失败时清理临时文件。
fn write_then_rename(temporary: &Path, target: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(temporary)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    drop(file);
    fs::rename(temporary, target)
}

/// 为 `path` 生成同目录的原子写临时路径 `.<文件名>.<pid>-<seq>.tmp`。
pub(crate) fn atomic_temp_path(path: &Path) -> io::Result<PathBuf> {
    let Some(name) = path.file_name() else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "路径里没有文件名",
        ));
    };
    let mut temporary_name = std::ffi::OsString::from(".");
    temporary_name.push(name);
    temporary_name.push(format!(
        ".{}-{}.tmp",
        std::process::id(),
        TEMP_SEQUENCE.fetch_add(1, Ordering::Relaxed),
    ));
    Ok(path.with_file_name(temporary_name))
}

/// 原子地把 `bytes` 写成工作区里的 `path`（回滚、检出历史版本时写回公文目录用）。
///
/// 做法与 `dnx-doc::atomic::write_atomically` 相同：在**目标文件的同目录**写临时文件
/// `.<文件名>.<pid>-<seq>.tmp` → 写入 → `fsync` → `rename`，任一步失败都删除临时文件。
/// 临时文件不放在 `.dnx/tmp/`：公文目录与 `.dnx/` 可能不在同一个卷上，跨卷改名不是原子的。
///
/// 目标目录必须已经存在——这里不替调用方建目录，免得路径写错时悄悄建出一串目录。
///
/// `dnx-vcs` 不依赖任何内部 crate，所以这份实现与 `dnx-doc` 的那份各自独立
/// （见 `docs/长期/总架构.md` §2）。
pub fn write_file_atomically(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let temporary = atomic_temp_path(path)?;

    let result = write_then_rename(&temporary, path, bytes);
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commit::{AssetEntry, Commit};
    use crate::test_support::Scratch;

    /// 列出目录里所有以 `.tmp` 结尾的条目（原子写失败时留下的临时文件）。
    fn temp_leftovers(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(dir)
            .expect("目录应可读")
            .filter_map(|entry| entry.ok())
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .filter(|name| name.ends_with(".tmp"))
            .collect();
        names.sort();
        names
    }

    fn initialized(tag: &str) -> (Scratch, Repository) {
        let dir = Scratch::new(tag);
        let repository = Repository::init(&dir).expect("初始化应成功");
        (dir, repository)
    }

    #[test]
    fn init_creates_the_layout_and_is_idempotent() {
        let dir = Scratch::new("init");
        let repository = Repository::init(&dir).expect("初始化应成功");

        for relative in [
            ".dnx/objects/blob",
            ".dnx/objects/commit",
            ".dnx/refs/docs",
            ".dnx/tags/docs",
            ".dnx/tmp",
        ] {
            assert!(dir.join(relative).is_dir(), "缺少目录 {relative}");
        }
        assert_eq!(repository.project_root(), dir.path());

        // 再初始化一次：不报错，也不动已有的内容。
        fs::write(dir.join(".dnx/tmp/残留.tmp"), b"x").expect("应能写入");
        Repository::init(&dir).expect("重复初始化应成功");
        assert!(dir.join(".dnx/tmp/残留.tmp").is_file());
    }

    #[test]
    fn init_refuses_a_missing_or_unusable_project_root() {
        let dir = Scratch::new("init-bad-root");

        let missing = dir.join("不存在的项目");
        let err = Repository::init(&missing).expect_err("项目目录不存在应报错");
        assert!(matches!(err, VcsError::Io { action, .. } if action == "检查项目目录"));
        assert!(!missing.exists(), "不应替调用方建项目目录");

        let file = dir.join("是个文件");
        fs::write(&file, b"").expect("应能写入");
        let err = Repository::init(&file).expect_err("项目目录是文件应报错");
        assert!(err.to_string().contains("不是目录"), "{err}");
    }

    #[test]
    fn open_requires_an_initialized_repository() {
        let dir = Scratch::new("open");

        let err = Repository::open(&dir).expect_err("未初始化应报错");
        assert!(
            matches!(&err, VcsError::NotInitialized { root } if root == dir.path()),
            "{err}"
        );

        Repository::init(&dir).expect("初始化应成功");
        let repository = Repository::open(&dir).expect("初始化之后应能打开");
        assert_eq!(repository.project_root(), dir.path());
    }

    #[test]
    fn open_rejects_a_dnx_that_is_not_a_directory() {
        let dir = Scratch::new("open-not-dir");
        fs::write(dir.join(".dnx"), b"").expect("应能写入");

        let err = Repository::open(&dir).expect_err(".dnx 是文件应报错");
        assert!(err.to_string().contains("不是目录"), "{err}");
    }

    #[test]
    fn opening_and_reading_never_write_to_disk() {
        let dir = Scratch::new("read-only");
        Repository::init(&dir).expect("初始化应成功");
        fs::write(dir.join(".dnx/tmp/中断留下的.tmp"), b"x").expect("应能写入");
        fs::write(dir.join(".dnx/lock"), b"pid=1\ntimestamp=1\n").expect("应能写入");

        let repository = Repository::open(&dir).expect("应能打开");
        let missing = ObjectId::hash("不存在的内容".as_bytes());
        let err = repository.read_blob(missing).expect_err("对象不存在应报错");
        assert!(
            matches!(err, VcsError::ObjectNotFound { kind: ObjectKind::Blob, id } if id == missing),
            "{err}"
        );
        let err = repository
            .read_commit(missing)
            .expect_err("对象不存在应报错");
        assert!(
            matches!(err, VcsError::ObjectNotFound { kind: ObjectKind::Commit, id } if id == missing),
            "{err}"
        );

        // 只读操作之后，暂存区的残留与锁文件都原样保留。
        assert!(dir.join(".dnx/tmp/中断留下的.tmp").is_file());
        assert!(dir.join(".dnx/lock").is_file());

        // 显式清理只动暂存区，不动锁。
        assert_eq!(repository.clean_tmp().expect("清理应成功"), 1);
        assert!(!dir.join(".dnx/tmp/中断留下的.tmp").exists());
        assert!(dir.join(".dnx/lock").is_file());
    }

    #[test]
    fn blobs_round_trip_byte_for_byte() {
        let (_dir, repository) = initialized("blob");

        let binary: Vec<u8> = (0..=255u8).chain([0x00, 0xFF, 0x0A, 0x0D]).collect();
        for (name, bytes) in [
            ("文本", "关于开展年度检查的通知\n".as_bytes().to_vec()),
            ("二进制", binary),
            ("空", Vec::new()),
        ] {
            let id = repository.write_blob(&bytes).expect("写入应成功");
            assert_eq!(id, ObjectId::hash(&bytes), "{name}");

            let path = dir_join_blob(&_dir, id);
            assert_eq!(
                fs::read(&path).expect("对象文件应存在"),
                bytes,
                "{name}：原始字节原样落盘"
            );

            let read_back = repository.read_blob(id).expect("读回应成功");
            assert_eq!(read_back, bytes, "{name}");
        }
    }

    fn dir_join_blob(dir: &Scratch, id: ObjectId) -> PathBuf {
        dir.join(".dnx/objects/blob")
            .join(id.prefix())
            .join(id.rest())
    }

    #[test]
    fn writing_the_same_blob_twice_stores_it_once() {
        let (dir, repository) = initialized("blob-idempotent");

        let first = repository
            .write_blob("相同的内容".as_bytes())
            .expect("写入应成功");
        let second = repository
            .write_blob("相同的内容".as_bytes())
            .expect("写入应成功");
        assert_eq!(first, second);

        let object_dir = dir.join(".dnx/objects/blob").join(first.prefix());
        let stored: Vec<_> = fs::read_dir(&object_dir)
            .expect("目录应可读")
            .map(|entry| entry.expect("条目应可读").file_name())
            .collect();
        assert_eq!(stored, [std::ffi::OsString::from(first.rest())]);
        assert!(
            temp_leftovers(&dir.join(".dnx/tmp")).is_empty(),
            "暂存区不留文件"
        );
    }

    #[test]
    fn a_tampered_blob_is_reported_not_accepted() {
        let (dir, repository) = initialized("blob-tampered");
        let id = repository
            .write_blob("原始内容".as_bytes())
            .expect("写入应成功");

        let path = dir_join_blob(&dir, id);
        let mut bytes = fs::read(&path).expect("对象文件应存在");
        bytes[0] ^= 0x01;
        fs::write(&path, &bytes).expect("篡改应能写入");

        let err = repository
            .read_blob(id)
            .expect_err("被篡改的对象不应被接受");
        assert_eq!(
            err,
            VcsError::CorruptObject {
                kind: ObjectKind::Blob,
                id,
                actual: ObjectId::hash(&bytes),
            }
        );

        // 再写一次同样的内容也不会把它"修好"：对象文件已存在就不再覆盖（C-60，不自动修复）。
        repository
            .write_blob("原始内容".as_bytes())
            .expect("写入本身不报错");
        assert_eq!(
            fs::read(&path).expect("对象文件应存在"),
            bytes,
            "被篡改的字节原样保留，由 fsck 报告、由调用方决定怎么处理"
        );
        assert!(repository.read_blob(id).is_err());
    }

    #[test]
    fn atomic_write_replaces_an_existing_file_and_leaves_no_temp_file() {
        let (dir, repository) = initialized("atomic-replace");
        let target = dir.join(".dnx/refs/docs/notice-001");

        repository
            .write_via_tmp(&target, "第一次".as_bytes())
            .expect("首次写入应成功");
        repository
            .write_via_tmp(&target, "第二次，内容更长".as_bytes())
            .expect("覆盖已存在的目标应成功");

        // Windows 上 rename 同样会替换已存在的目标文件。
        assert_eq!(
            fs::read(&target).expect("目标文件应存在"),
            "第二次，内容更长".as_bytes()
        );
        assert!(
            temp_leftovers(&dir.join(".dnx/tmp")).is_empty(),
            "暂存区不留文件"
        );
        let entries = fs::read_dir(dir.join(".dnx/tmp"))
            .expect("暂存区应可读")
            .count();
        assert_eq!(entries, 0, "暂存区应完全为空");
    }

    #[test]
    fn a_failed_atomic_write_leaves_no_temp_file() {
        let (dir, repository) = initialized("atomic-fail");
        // 让目标路径的父目录其实是一个文件：改名一定失败。
        fs::write(dir.join("挡路的文件"), b"").expect("应能写入");
        let target = dir.join("挡路的文件/子目录/目标");

        let err = repository
            .write_via_tmp(&target, b"x")
            .expect_err("无法到达的目标应报错");
        assert!(
            matches!(err, VcsError::Io { action, .. } if action == "写入文件"),
            "{err}"
        );
        assert!(!target.exists());
        assert!(
            temp_leftovers(&dir.join(".dnx/tmp")).is_empty(),
            "失败后暂存区应清空"
        );
    }

    #[test]
    fn workspace_write_replaces_an_existing_file_and_leaves_no_temp_file() {
        let dir = Scratch::new("workspace-write");
        let target = dir.join("正文.md");
        fs::write(&target, "第一版".as_bytes()).expect("应能写入");

        write_file_atomically(&target, "第二版".as_bytes()).expect("覆盖写入应成功");

        assert_eq!(fs::read(&target).expect("文件应存在"), "第二版".as_bytes());
        assert!(temp_leftovers(&dir).is_empty(), "目标目录里不留临时文件");
    }

    #[test]
    fn workspace_write_needs_an_existing_directory_and_a_file_name() {
        let dir = Scratch::new("workspace-write-bad");

        let err = write_file_atomically(&dir.join("不存在的目录/正文.md"), b"x")
            .expect_err("目录不存在应报错");
        assert_eq!(err.kind(), io::ErrorKind::NotFound);
        assert!(!dir.join("不存在的目录").exists(), "不应替调用方建目录");

        let err = write_file_atomically(Path::new(".."), b"x").expect_err("没有文件名应报错");
        assert_eq!(err.kind(), io::ErrorKind::InvalidInput);
    }

    #[test]
    fn clean_tmp_removes_files_and_directories() {
        let (_dir, repository) = initialized("clean-tmp");
        assert_eq!(repository.clean_tmp().expect("空的暂存区"), 0);

        let tmp = repository.tmp_dir();
        fs::write(tmp.join("a.tmp"), b"x").expect("应能写入");
        fs::write(tmp.join("b.tmp"), b"x").expect("应能写入");
        fs::create_dir(tmp.join("子目录")).expect("应能建目录");

        assert_eq!(repository.clean_tmp().expect("清理应成功"), 3);
        assert_eq!(fs::read_dir(&tmp).expect("暂存区应可读").count(), 0);

        // 暂存目录整个不存在时也按"没有残留"处理。
        fs::remove_dir(&tmp).expect("应能删除");
        assert_eq!(repository.clean_tmp().expect("目录不存在"), 0);
    }

    #[test]
    fn commits_round_trip_through_the_object_store() {
        let (dir, repository) = initialized("commit-store");
        let blob = repository
            .write_blob("正文".as_bytes())
            .expect("写入应成功");
        let meta = repository
            .write_blob("doc-id = \"notice-001\"\n".as_bytes())
            .expect("写入应成功");
        let asset = repository
            .write_blob(&[0x89, 0x50, 0x4E, 0x47])
            .expect("写入应成功");
        let commit = Commit {
            version: 1,
            blob,
            meta,
            assets: vec![AssetEntry {
                path: "资源/图 1.png".to_string(),
                blob: asset,
            }],
            parent: None,
            timestamp: 1_700_000_000,
            message: "首次提交".to_string(),
        };

        let id = repository.write_commit(&commit).expect("写入应成功");
        assert_eq!(id, ObjectId::hash(&commit.encode().expect("应能编码")));
        let path = dir
            .join(".dnx/objects/commit")
            .join(id.prefix())
            .join(id.rest());
        assert!(path.is_file(), "提交对象应落在 objects/commit 之下");
        assert_eq!(repository.read_commit(id).expect("读回应成功"), commit);

        // 篡改提交对象：读出时报损坏，而不是解析出一份被改过的提交。
        let mut bytes = fs::read(&path).expect("对象文件应存在");
        let last = bytes.len() - 1;
        bytes[last] ^= 0x01;
        fs::write(&path, &bytes).expect("篡改应能写入");
        let err = repository
            .read_commit(id)
            .expect_err("被篡改的提交不应被接受");
        assert_eq!(
            err,
            VcsError::CorruptObject {
                kind: ObjectKind::Commit,
                id,
                actual: ObjectId::hash(&bytes),
            }
        );
    }

    #[test]
    fn an_invalid_commit_is_not_written() {
        let (_dir, repository) = initialized("commit-invalid");
        let blob = repository
            .write_blob("正文".as_bytes())
            .expect("写入应成功");
        let commit = Commit {
            version: 2,
            blob,
            meta: blob,
            assets: Vec::new(),
            parent: None,
            timestamp: 0,
            message: String::new(),
        };

        let err = repository
            .write_commit(&commit)
            .expect_err("不合法的提交不应被写入");
        assert!(matches!(err, VcsError::InvalidCommit { .. }), "{err}");
        assert_eq!(
            fs::read_dir(_dir.join(".dnx/objects/commit"))
                .expect("目录应可读")
                .count(),
            0
        );
    }
}
