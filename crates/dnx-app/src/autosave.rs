//! 正文自动保存：防抖状态机与落盘（S4.4 §3.1，编排层，不依赖 cpui）。
//!
//! - 防抖时长 400 ms（界面规范 §5.1 建议 300~500 ms 取中）。
//! - 编排层只提供 `mark_dirty(now)` / `is_due(now)` / `finish_ok()` / `finish_failed(原因)`；
//!   不自己计时、不起线程（唤醒线程在 UI 层，持有 cpui 的 `Waker`）。
//! - 写盘只做一件事：把缓冲区当前内容用 `dnx_doc::write_atomically` 原子写到
//!   `docs/<doc-id>/正文.md`。**不给编辑器缓冲区赋值**（C-49）。
//! - `flush()` 取消未到期的防抖并立即同步落盘，是所有“写工作区之前”的统一入口
//!   （切换公文、提交、回滚、导出、关窗）。

use std::fmt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use dnx_doc::{DocMeta, ProjectMeta, write_atomically};

/// 防抖时长 400 ms。
pub const DEBOUNCE: Duration = Duration::from_millis(400);

/// 保存状态四种（界面规范 §5.1）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SaveState {
    /// 干净：磁盘与缓冲区一致。
    Clean,
    /// 待保存：防抖计时中，到 `due` 时刻落盘。
    Pending {
        /// 到点时刻。
        due: Instant,
    },
    /// 保存中（落盘进行中；当前同步写盘时只在调用栈内短暂存在）。
    Saving,
    /// 保存失败：保留原因，不自动重试；下一次改动或 `flush` 才重新尝试。
    Failed {
        /// 可读原因（含文件路径）。
        reason: String,
    },
}

impl SaveState {
    /// 是否处于待保存防抖计时中。
    pub fn is_pending(&self) -> bool {
        matches!(self, Self::Pending { .. })
    }

    /// 是否还有未落盘的改动（非 `Clean`）。
    pub fn is_dirty(&self) -> bool {
        !matches!(self, Self::Clean)
    }
}

/// 一个保存目标的防抖状态机（正文；S4.5 起属性与项目属性各一个）。
#[derive(Debug)]
pub struct Debouncer {
    state: SaveState,
    /// 成功落盘的次数（测试与状态核对用）。
    save_count: u64,
}

impl Default for Debouncer {
    fn default() -> Self {
        Self::new()
    }
}

impl Debouncer {
    /// 新建：干净、未保存过。
    pub fn new() -> Self {
        Self {
            state: SaveState::Clean,
            save_count: 0,
        }
    }

    /// 当前保存状态。
    pub fn state(&self) -> &SaveState {
        &self.state
    }

    /// 成功写盘次数。
    pub fn save_count(&self) -> u64 {
        self.save_count
    }

    /// 标记有改动：刷新到点时刻（从 `now` 起 400 ms）。失败后再次改动也重新进入 `Pending`。
    pub fn mark_dirty(&mut self, now: Instant) {
        self.state = SaveState::Pending {
            due: now + DEBOUNCE,
        };
    }

    /// `now` 时是否到达防抖到点时刻。
    pub fn is_due(&self, now: Instant) -> bool {
        matches!(self.state, SaveState::Pending { due } if now >= due)
    }

    /// 当前排定的到点时刻（仅 `Pending` 有）。
    pub fn due(&self) -> Option<Instant> {
        match self.state {
            SaveState::Pending { due } => Some(due),
            _ => None,
        }
    }

    /// 进入保存中（`Pending` 或 `Failed` 时；落盘前调用）。
    pub fn mark_saving(&mut self) {
        if matches!(
            self.state,
            SaveState::Pending { .. } | SaveState::Failed { .. }
        ) {
            self.state = SaveState::Saving;
        }
    }

    /// 落盘成功：回到 `Clean`。
    pub fn finish_ok(&mut self) {
        self.state = SaveState::Clean;
        self.save_count = self.save_count.wrapping_add(1);
    }

    /// 落盘失败：记下原因（不自动重试）。
    pub fn finish_failed(&mut self, reason: impl Into<String>) {
        self.state = SaveState::Failed {
            reason: reason.into(),
        };
    }

    /// 取消未到期的防抖并回到 `Clean`，**不写盘**。
    ///
    /// 磁盘内容已被别的操作改写时用（回滚、彻底清除历史）：迟到的保存会把旧缓冲区 / 旧草稿
    /// 写回去，覆盖那些操作的结果。
    pub fn cancel(&mut self) {
        self.state = SaveState::Clean;
    }
}

/// 落盘失败（`Display` 含文件路径与原因）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SaveError {
    /// 没能写出的文件路径。
    pub path: PathBuf,
    /// 底层 IO 错误消息。
    pub reason: String,
}

impl fmt::Display for SaveError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "保存失败（{}）：{}", self.path.display(), self.reason)
    }
}

impl std::error::Error for SaveError {}

/// 正文文件路径：`docs/<doc-id>/正文.md`。
pub fn body_path(doc_dir: &Path) -> PathBuf {
    doc_dir.join("正文.md")
}

/// 把正文当前内容原子写盘；**只写文件，不触碰缓冲区**（C-49）。
pub fn write_body(doc_dir: &Path, buffer: &str) -> Result<(), SaveError> {
    let path = body_path(doc_dir);
    write_atomically(&path, buffer.as_bytes()).map_err(|err| SaveError {
        path,
        reason: err.to_string(),
    })
}

/// 立即落盘：按 `write_body` 写当前缓冲区内容，并驱动状态 `Pending/Saving → Clean` 或
/// `Failed`。成功不改缓冲区（C-49）。返回的错误同时已写入失败状态。
pub fn save_now(doc_dir: &Path, buffer: &str, debouncer: &mut Debouncer) -> Result<(), SaveError> {
    debouncer.mark_saving();
    match write_body(doc_dir, buffer) {
        Ok(()) => {
            debouncer.finish_ok();
            Ok(())
        }
        Err(err) => {
            debouncer.finish_failed(err.to_string());
            Err(err)
        }
    }
}

/// 到点才落盘：`is_due(now)` 为真时执行 `save_now`，否则返回 `None`。
pub fn save_if_due(
    doc_dir: &Path,
    buffer: &str,
    debouncer: &mut Debouncer,
    now: Instant,
) -> Option<Result<(), SaveError>> {
    if !debouncer.is_due(now) {
        return None;
    }
    Some(save_now(doc_dir, buffer, debouncer))
}

/// `flush()`：未到期的防抖也立即同步落盘；`Clean` 时不写盘（返回 `Ok(false)`）。
///
/// 成功会清掉到点时刻（状态回 `Clean`）；失败把原因记入 `Failed` 并返回错误。
pub fn flush_body(
    doc_dir: &Path,
    buffer: &str,
    debouncer: &mut Debouncer,
) -> Result<bool, SaveError> {
    if matches!(debouncer.state(), SaveState::Clean) {
        return Ok(false);
    }
    save_now(doc_dir, buffer, debouncer)?;
    Ok(true)
}

/// 文档级属性文件路径：`docs/<doc-id>/属性.toml`。
pub fn doc_meta_path(doc_dir: &Path) -> PathBuf {
    doc_dir.join("属性.toml")
}

/// 项目级属性文件路径：`<项目根>/project.toml`。
pub fn project_meta_path(project_root: &Path) -> PathBuf {
    project_root.join("project.toml")
}

fn save_meta_via(
    path: &Path,
    debouncer: &mut Debouncer,
    write: impl FnOnce() -> Result<(), dnx_doc::DocError>,
) -> Result<(), SaveError> {
    debouncer.mark_saving();
    match write() {
        Ok(()) => {
            debouncer.finish_ok();
            Ok(())
        }
        Err(err) => {
            let err = SaveError {
                path: path.to_path_buf(),
                reason: err.to_string(),
            };
            debouncer.finish_failed(err.to_string());
            Err(err)
        }
    }
}

/// 立即保存文档级 `属性.toml`（写前留 `.bak`，原子替换），驱动防抖状态。
pub fn save_doc_meta_now(
    path: &Path,
    meta: &DocMeta,
    debouncer: &mut Debouncer,
) -> Result<(), SaveError> {
    save_meta_via(path, debouncer, || dnx_doc::save_doc_meta(path, meta))
}

/// 到点才保存文档级属性：`is_due(now)` 为真时执行 [`save_doc_meta_now`]，否则返回 `None`。
pub fn save_doc_meta_if_due(
    path: &Path,
    meta: &DocMeta,
    debouncer: &mut Debouncer,
    now: Instant,
) -> Option<Result<(), SaveError>> {
    if !debouncer.is_due(now) {
        return None;
    }
    Some(save_doc_meta_now(path, meta, debouncer))
}

/// 文档级属性的 `flush()`：未到期的防抖也立即同步落盘；`Clean` 时不写盘（返回 `Ok(false)`）。
pub fn flush_doc_meta(
    path: &Path,
    meta: &DocMeta,
    debouncer: &mut Debouncer,
) -> Result<bool, SaveError> {
    if matches!(debouncer.state(), SaveState::Clean) {
        return Ok(false);
    }
    save_doc_meta_now(path, meta, debouncer)?;
    Ok(true)
}

/// 立即保存项目级 `project.toml`（写前留 `.bak`，原子替换），驱动防抖状态。
pub fn save_project_meta_now(
    path: &Path,
    meta: &ProjectMeta,
    debouncer: &mut Debouncer,
) -> Result<(), SaveError> {
    save_meta_via(path, debouncer, || dnx_doc::save_project_meta(path, meta))
}

/// 到点才保存项目级属性：`is_due(now)` 为真时执行 [`save_project_meta_now`]，否则返回 `None`。
pub fn save_project_meta_if_due(
    path: &Path,
    meta: &ProjectMeta,
    debouncer: &mut Debouncer,
    now: Instant,
) -> Option<Result<(), SaveError>> {
    if !debouncer.is_due(now) {
        return None;
    }
    Some(save_project_meta_now(path, meta, debouncer))
}

/// 项目级属性的 `flush()`：未到期的防抖也立即同步落盘；`Clean` 时不写盘（返回 `Ok(false)`）。
pub fn flush_project_meta(
    path: &Path,
    meta: &ProjectMeta,
    debouncer: &mut Debouncer,
) -> Result<bool, SaveError> {
    if matches!(debouncer.state(), SaveState::Clean) {
        return Ok(false);
    }
    save_project_meta_now(path, meta, debouncer)?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::sync::atomic::{AtomicU64, Ordering};

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(tag: &str) -> Self {
            static SEQ: AtomicU64 = AtomicU64::new(0);
            let seq = SEQ.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!(
                "dnx-autosave-test-{}-{seq}-{tag}",
                std::process::id()
            ));
            fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }

        fn doc_dir(&self) -> PathBuf {
            let dir = self.0.join("docs").join("doc-test");
            fs::create_dir_all(&dir).unwrap();
            dir
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.0).ok();
        }
    }

    #[test]
    fn mark_dirty_is_due_at_400ms_and_extends_on_re_edit() {
        let t0 = Instant::now();
        let mut d = Debouncer::new();
        assert!(!d.is_due(t0), "初始 Clean 不到点");

        d.mark_dirty(t0);
        assert_eq!(d.due(), Some(t0 + Duration::from_millis(400)));
        assert!(!d.is_due(t0 + Duration::from_millis(399)));
        assert!(d.is_due(t0 + Duration::from_millis(400)));

        // t0 + 300ms 再次改动：到点推迟到 t0 + 700ms
        d.mark_dirty(t0 + Duration::from_millis(300));
        assert_eq!(d.due(), Some(t0 + Duration::from_millis(700)));
        assert!(!d.is_due(t0 + Duration::from_millis(699)));
        assert!(d.is_due(t0 + Duration::from_millis(700)));
    }

    #[test]
    fn save_writes_buffer_byte_for_byte_and_returns_clean() {
        let tmp = TempDir::new("save");
        let doc_dir = tmp.doc_dir();
        let buffer = "# 标题\n\n正文段落，含中文与 English。\n";
        let mut d = Debouncer::new();
        let t0 = Instant::now();
        d.mark_dirty(t0);

        let outcome = save_if_due(&doc_dir, buffer, &mut d, t0 + Duration::from_millis(400));
        assert!(matches!(outcome, Some(Ok(()))));
        assert_eq!(d.state(), &SaveState::Clean);
        assert_eq!(d.save_count(), 1);
        let on_disk = fs::read(body_path(&doc_dir)).expect("正文.md 应已写出");
        assert_eq!(on_disk, buffer.as_bytes(), "落盘内容应与缓冲区逐字节一致");
        assert_eq!(d.due(), None, "落盘后到点时刻应清掉");
    }

    #[test]
    fn deleted_target_dir_fails_with_path_and_recovers_after_restore() {
        let tmp = TempDir::new("fail-recover");
        let doc_dir = tmp.doc_dir();
        fs::remove_dir_all(&doc_dir).unwrap();

        let mut d = Debouncer::new();
        let t0 = Instant::now();
        d.mark_dirty(t0);
        let outcome = save_if_due(&doc_dir, "第一版", &mut d, t0 + Duration::from_millis(400));
        let err = match outcome {
            Some(Err(err)) => err,
            other => panic!("目录被删后应落盘失败: {other:?}"),
        };
        assert!(err.to_string().contains("正文.md"), "错误应带文件路径: {err}");
        match d.state() {
            SaveState::Failed { reason } => {
                assert!(
                    reason.contains("正文.md") && reason.contains(&doc_dir.display().to_string()),
                    "失败原因应带路径: {reason}"
                );
            }
            other => panic!("状态应为 Failed，实际 {other:?}"),
        }
        // 失败后不自动重试：不到 due 也不算到点
        assert!(!d.is_due(t0 + Duration::from_secs(10)));

        // 恢复目录后再次 mark_dirty 能成功
        fs::create_dir_all(&doc_dir).unwrap();
        let t1 = Instant::now();
        d.mark_dirty(t1);
        let outcome = save_if_due(&doc_dir, "恢复后的内容", &mut d, t1 + Duration::from_millis(400));
        assert!(matches!(outcome, Some(Ok(()))));
        assert_eq!(d.state(), &SaveState::Clean);
        assert_eq!(
            fs::read_to_string(body_path(&doc_dir)).unwrap(),
            "恢复后的内容"
        );
    }

    #[test]
    fn flush_writes_immediately_when_pending_and_does_not_write_when_clean() {
        let tmp = TempDir::new("flush");
        let doc_dir = tmp.doc_dir();
        let mut d = Debouncer::new();

        // Pending：立即写盘并清掉到点时刻
        d.mark_dirty(Instant::now());
        assert!(d.state().is_pending());
        let wrote = flush_body(&doc_dir, "待保存内容", &mut d).expect("flush 应成功");
        assert!(wrote, "Pending 时 flush 应写盘");
        assert_eq!(d.state(), &SaveState::Clean);
        assert_eq!(d.due(), None, "flush 应清掉到点时刻");
        assert!(!d.is_due(Instant::now() + Duration::from_secs(1)));
        assert_eq!(fs::read_to_string(body_path(&doc_dir)).unwrap(), "待保存内容");
        let saves_after_pending = d.save_count();

        // Clean：不写盘——把磁盘改成哨兵内容，flush 后仍是哨兵（证明没写）
        fs::write(body_path(&doc_dir), "哨兵内容").unwrap();
        let wrote = flush_body(&doc_dir, "缓冲区另一份内容", &mut d).expect("Clean flush 应成功");
        assert!(!wrote, "Clean 时 flush 不应写盘");
        assert_eq!(d.save_count(), saves_after_pending, "Clean flush 不应增加写盘次数");
        assert_eq!(
            fs::read_to_string(body_path(&doc_dir)).unwrap(),
            "哨兵内容",
            "Clean flush 后磁盘内容不应被改写"
        );
    }

    #[test]
    fn meta_debouncers_save_on_due_and_flush_with_bak_on_second_save() {
        let tmp = TempDir::new("meta");
        let doc_dir = tmp.doc_dir();
        let doc_path = doc_meta_path(&doc_dir);
        let project_path = project_meta_path(&tmp.0);

        let mut doc_meta = DocMeta {
            doc_id: "doc-test".to_owned(),
            title: Some("第一版标题".to_owned()),
            signature: None,
            date: None,
        };
        let mut d = Debouncer::new();
        let t0 = Instant::now();
        d.mark_dirty(t0);
        let outcome = save_doc_meta_if_due(&doc_path, &doc_meta, &mut d, t0 + DEBOUNCE);
        assert!(matches!(outcome, Some(Ok(()))));
        assert_eq!(d.state(), &SaveState::Clean);
        let first = fs::read_to_string(&doc_path).unwrap();
        assert!(first.contains("title = \"第一版标题\""), "{first}");
        assert!(!doc_meta_path(&doc_dir).with_extension("toml.bak").exists());

        // 第二次保存：留底 .bak 是第一次内容，flush 在 Clean 时不写盘。
        doc_meta.title = Some("第二版标题".to_owned());
        d.mark_dirty(Instant::now());
        assert!(flush_doc_meta(&doc_path, &doc_meta, &mut d).unwrap());
        assert_eq!(
            fs::read_to_string(doc_meta_path(&doc_dir).with_extension("toml.bak")).unwrap(),
            first
        );
        assert!(
            fs::read_to_string(&doc_path)
                .unwrap()
                .contains("title = \"第二版标题\"")
        );
        assert!(!flush_doc_meta(&doc_path, &doc_meta, &mut d).unwrap());

        // 项目级属性同样支持到点与 flush。
        let mut project = ProjectMeta {
            name: Some("项目".to_owned()),
            ..ProjectMeta::default()
        };
        let mut p = Debouncer::new();
        p.mark_dirty(Instant::now());
        assert!(matches!(
            save_project_meta_if_due(&project_path, &project, &mut p, Instant::now() + DEBOUNCE),
            Some(Ok(()))
        ));
        project.signature = Some("新署名".to_owned());
        p.mark_dirty(Instant::now());
        assert!(flush_project_meta(&project_path, &project, &mut p).unwrap());
        assert!(
            fs::read_to_string(&project_path)
                .unwrap()
                .contains("signature = \"新署名\"")
        );
    }
}
