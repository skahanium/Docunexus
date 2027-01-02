//! 历史编排（S4.6 §3.1，编排层，不依赖 cpui）。
//!
//! 对 `dnx_vcs::Repository` 的薄封装，集中处理三件界面层不该各自重做的事：
//!
//! - **动手之前先落盘**：提交、回滚之前先调 `flush`（由调用方给闭包，正文与两类属性一起落盘），
//!   失败即返回保存错误，操作不发生。
//! - **错误原样传递**：`VcsError` 的 `Display` 文本直接给作者看（它已经写明是哪个对象、哪个文件、
//!   下一步该做什么），不包装成别的说法；[`HistoryError`] 只在“落盘失败”与“版本库失败”之间分流。
//! - **刷新时机**：打开项目、切换公文、提交 / 打标签 / 删标签 / 回滚 / 清除历史之后重新读取
//!   [`snapshot`]；读操作不加锁，随时可以刷新。
//!
//! 界面层只经这里的函数调用 `dnx-vcs`，不直接读写 `.dnx/` 下的任何文件。

use std::fmt;
use std::path::Path;

use dnx_vcs::{
    AssetChange, CheckoutReport, CommitDiff, CommitRecord, LineChange, LockInfo, MetaField,
    MetaValue, ObjectId, PurgeOptions, PurgeReport, Repository, TagInfo, VcsError,
};

use crate::autosave::SaveError;
use crate::draft::EditorSession;
use crate::project::{self, ProjectError};

/// 历史操作失败：动手前的落盘失败，或版本库自身的错误。两者都原样显示给作者。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HistoryError {
    /// 动手之前落盘失败（正文 / 属性写盘失败），操作没有发生。
    Save(SaveError),
    /// 版本库操作失败（`VcsError` 的 `Display` 文本直接给作者看）。
    Vcs(VcsError),
}

impl fmt::Display for HistoryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Save(err) => write!(f, "{err}"),
            Self::Vcs(err) => write!(f, "{err}"),
        }
    }
}

impl std::error::Error for HistoryError {}

impl HistoryError {
    /// 是不是写锁被占用；是则带上锁文件里的进程号与起始时间（读不出时为 `None`）。
    pub fn locked(&self) -> Option<LockInfo> {
        match self {
            Self::Vcs(VcsError::Locked { pid, timestamp }) => Some(LockInfo {
                pid: *pid,
                timestamp: *timestamp,
            }),
            _ => None,
        }
    }

    /// 判定与落盘之间内容又变回了原样（提交按钮状态需要刷新）。
    pub fn is_nothing_to_commit(&self) -> bool {
        matches!(self, Self::Vcs(VcsError::NothingToCommit { .. }))
    }

    /// 版本库错误本身（写锁提示等需要按变体分支时用）。
    pub fn vcs(&self) -> Option<&VcsError> {
        match self {
            Self::Vcs(err) => Some(err),
            Self::Save(_) => None,
        }
    }
}

/// 被写锁打断、等待用户决定是否移除遗留的锁之后重做的操作（S4.6 §3.5）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PendingOp {
    /// 提交（说明原文）。
    Commit {
        /// 提交说明。
        message: String,
    },
    /// 给某个提交打标签。
    CreateTag {
        /// 标签名。
        name: String,
        /// 目标提交。
        commit: ObjectId,
    },
    /// 删除标签。
    DeleteTag {
        /// 标签名。
        name: String,
    },
    /// 回滚到某个提交。
    Rollback {
        /// 目标提交。
        commit: ObjectId,
        /// 工作区有未提交改动时是否已获确认强制回滚。
        force: bool,
    },
    /// 彻底清除历史。
    Purge {
        /// 是否同时删除工作区里的公文目录。
        delete_workspace: bool,
    },
}

/// 历史栏 / 历史面板一帧收集到的操作请求：界面层只收集，顶层 `DnxApp` 在外壳渲染之后执行。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HistoryRequest {
    /// 选中一条提交（显示它的 diff 并打开历史悬浮面板）。
    Select(ObjectId),
    /// 按需读取当前选中提交的历史正文全文（S5.6 §3.1；已加载或已失败时复用缓存）。
    LoadFullText,
    /// 提交当前公文（说明可为空）。
    Commit {
        /// 提交说明。
        message: String,
    },
    /// 给当前选中的提交打标签。
    CreateTag {
        /// 标签名。
        name: String,
    },
    /// 删除标签（已确认）。
    DeleteTag {
        /// 标签名。
        name: String,
    },
    /// 回滚到某个提交（`force` 表示已确认覆盖未提交的改动）。
    Rollback {
        /// 目标提交。
        commit: ObjectId,
        /// 是否强制回滚。
        force: bool,
    },
    /// 彻底清除历史（两次确认都通过）。
    Purge {
        /// 是否同时删除工作区里的公文目录。
        delete_workspace: bool,
    },
    /// 把某个历史版本另存为 docx（S4.7 §3.4）：先弹保存路径对话框，再按**当前**的
    /// 项目属性、字体配置与选中的模板导出（C-74）。
    ExportVersion {
        /// 要另存的提交。
        commit: ObjectId,
    },
    /// 打开设置悬浮面板并定位到“字体”子页（S5.8 §3.4：历史面板“去配置字体”入口）。
    OpenFontSettings,
    /// 移除遗留的锁并重做刚才被锁打断的操作（已二次确认）。
    RemoveLockAndRetry,
    /// 重新读取历史列表。
    Refresh,
}

/// 历史栏 / 历史面板的只读数据：提交列表（新的在前）、标签与读取失败的原因。
#[derive(Debug, Default, Clone)]
pub struct HistorySnapshot {
    /// 提交列表，从新到旧。
    pub commits: Vec<CommitRecord>,
    /// 标签列表，按标签名升序。
    pub tags: Vec<TagInfo>,
    /// 读取失败时的原因（`VcsError` 原文）；成功时为 `None`。
    pub error: Option<String>,
}

impl HistorySnapshot {
    /// 指向某个提交的标签名（按标签名升序）。
    pub fn tags_of(&self, commit: ObjectId) -> Vec<&str> {
        self.tags
            .iter()
            .filter(|tag| tag.commit == commit)
            .map(|tag| tag.name.as_str())
            .collect()
    }
}

/// 读取历史列表与标签（只读，不加锁）。任一步失败都把原因原样带回来，不跳过、不猜。
pub fn snapshot(repo: &Repository, doc_id: &str) -> HistorySnapshot {
    let mut result = HistorySnapshot::default();
    match repo.log(doc_id) {
        Ok(commits) => result.commits = commits,
        Err(err) => {
            result.error = Some(err.to_string());
            return result;
        }
    }
    match repo.list_tags(doc_id) {
        Ok(tags) => result.tags = tags,
        Err(err) => result.error = Some(err.to_string()),
    }
    result
}

/// 某份公文的全部提交，从新到旧。
pub fn log(repo: &Repository, doc_id: &str) -> Result<Vec<CommitRecord>, VcsError> {
    repo.log(doc_id)
}

/// 一次提交带来的改动（与它的父提交比较；首个提交全部算新增）。
pub fn diff_commit(repo: &Repository, commit: ObjectId) -> Result<CommitDiff, VcsError> {
    repo.diff_commit(commit)
}

/// 只读读取某个提交的历史正文（S5.6 §3.1）：直接从对象库读该提交引用的正文对象并
/// 按 UTF-8 解码，不检出到临时目录、不写工作区、不调用 `checkout`，也不受当前工作区改动影响。
///
/// 正文对象不是合法 UTF-8 时返回 [`VcsError::NotUtf8`]（`what: "正文"`），不替换字符硬算。
pub fn commit_body(repo: &Repository, commit: ObjectId) -> Result<String, VcsError> {
    let record = repo.read_commit(commit)?;
    let bytes = repo.read_blob(record.blob)?;
    String::from_utf8(bytes).map_err(|_| VcsError::NotUtf8 {
        id: record.blob,
        what: "正文",
    })
}

/// 某份公文的全部标签。
pub fn list_tags(repo: &Repository, doc_id: &str) -> Result<Vec<TagInfo>, VcsError> {
    repo.list_tags(doc_id)
}

/// 工作区与最新提交不同时为真；还没有任何提交时恒为真。
pub fn has_changes(repo: &Repository, doc_id: &str, doc_dir: &Path) -> Result<bool, VcsError> {
    repo.has_changes(doc_id, doc_dir)
}

/// 只读地查看当前的写锁；没有锁时为 `None`。
pub fn inspect_lock(repo: &Repository) -> Result<Option<LockInfo>, VcsError> {
    repo.inspect_lock()
}

/// 显式移除遗留的锁。**调用方必须先让用户确认没有别的进程正在写**（S4.6 §3.5）。
pub fn force_remove_lock(repo: &Repository) -> Result<bool, VcsError> {
    repo.force_remove_lock()
}

/// 给某个提交打标签（标签只属于这份公文；同名标签已存在时库层拒绝）。
pub fn create_tag(
    repo: &Repository,
    doc_id: &str,
    name: &str,
    commit: ObjectId,
) -> Result<(), VcsError> {
    repo.create_tag(doc_id, name, commit)
}

/// 删除标签。
pub fn delete_tag(repo: &Repository, doc_id: &str, name: &str) -> Result<(), VcsError> {
    repo.delete_tag(doc_id, name)
}

/// 提交当前公文目录的内容：先 `flush`（失败即返回保存错误，不提交），再提交。
pub fn commit(
    flush: &mut dyn FnMut() -> Result<(), SaveError>,
    repo: &Repository,
    doc_id: &str,
    doc_dir: &Path,
    message: &str,
) -> Result<CommitRecord, HistoryError> {
    flush().map_err(HistoryError::Save)?;
    repo.commit(doc_id, doc_dir, message)
        .map_err(HistoryError::Vcs)
}

/// 回滚到某个提交：先 `flush`（失败即返回保存错误，不回滚），再回滚。
///
/// `force_if_dirty` 为假且工作区有未提交改动时库层返回 `DirtyWorkspace`，工作区一个字节都不动。
pub fn checkout(
    flush: &mut dyn FnMut() -> Result<(), SaveError>,
    repo: &Repository,
    doc_id: &str,
    doc_dir: &Path,
    commit: ObjectId,
    force_if_dirty: bool,
) -> Result<CheckoutReport, HistoryError> {
    flush().map_err(HistoryError::Save)?;
    repo.checkout(doc_id, commit, doc_dir, force_if_dirty)
        .map_err(HistoryError::Vcs)
}

/// 彻底清除历史：删掉这份公文的 ref 与全部标签，并清理只有它在用的对象。
///
/// 不先 `flush`：清除历史不改工作区内容（勾选删除工作区时连目录一起删），未落盘的改动
/// 由调用方在删除工作区后丢弃会话一并作废。
pub fn purge(
    repo: &Repository,
    doc_id: &str,
    delete_workspace: bool,
) -> Result<PurgeReport, VcsError> {
    repo.purge(
        doc_id,
        PurgeOptions {
            delete_workspace,
        },
    )
}

/// 回滚之后按磁盘重新载入编辑会话（S4.6 §3.3 第 3 步）。
///
/// 正文整体替换为回滚后的文件内容（C-49 允许的两处整体替换之一，撤销历史随之重置），
/// 属性草稿按新文件重新读取，修订号从头开始且尚未重算（下一帧强制重算一次），
/// 新会话没有任何待保存的防抖——迟到的保存不会把回滚前的缓冲区写回去。
pub fn reload_session(root: &Path, doc_id: &str) -> Result<EditorSession, ProjectError> {
    Ok(EditorSession::new(project::load(root, doc_id)?))
}

/// 属性字段的中文名（与命令行同一口径）。
pub fn field_name(field: MetaField) -> &'static str {
    match field {
        MetaField::Title => "标题",
        MetaField::Signature => "署名",
        MetaField::Date => "成文日期",
    }
}

/// 属性字段状态的可读文字：缺键、显式空串、有值（带引号）——三者必须分得开（C-16）。
pub fn value_text(value: &MetaValue) -> String {
    match value {
        MetaValue::Absent => "缺键".to_owned(),
        MetaValue::Blank => "显式空串".to_owned(),
        MetaValue::Present(text) => format!("“{text}”"),
    }
}

/// 一行正文在 diff 视图里的显示文本与行尾说明。
///
/// 行尾换行符不是 `LF` 时给出说明（`CRLF` / 无行尾换行），这样“只改了换行符”的两行在界面上
/// 也看得出差别；普通 `LF` 行不给说明，避免噪声。
pub fn line_display(text: &str) -> (String, Option<&'static str>) {
    let without_lf = text.strip_suffix('\n').unwrap_or(text);
    match without_lf.strip_suffix('\r') {
        Some(rest) => (rest.to_owned(), Some("行尾 CRLF")),
        None if text.ends_with('\n') => (without_lf.to_owned(), None),
        None => (without_lf.to_owned(), Some("无行尾换行")),
    }
}

/// 资源清单变化的显示文字（新增 / 删除 / 修改 + 相对路径）。
pub fn asset_change_text(change: &AssetChange) -> String {
    match change {
        AssetChange::Added { path, .. } => format!("新增 {path}"),
        AssetChange::Removed { path, .. } => format!("删除 {path}"),
        AssetChange::Modified { path, .. } => format!("修改 {path}"),
    }
}

/// 正文差异行的显示前缀与文本；未变的行返回 `None`（不显示）。
pub fn body_line_display(line: &LineChange) -> Option<(&'static str, String, Option<&'static str>)> {
    match line {
        LineChange::Equal(_) => None,
        LineChange::Insert(text) => {
            let (shown, note) = line_display(text);
            Some(("+ ", shown, note))
        }
        LineChange::Delete(text) => {
            let (shown, note) = line_display(text);
            Some(("- ", shown, note))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{Instant, SystemTime};

    use crate::autosave::DEBOUNCE;

    /// 带版本库的临时项目：一份公文 `doc-test`。
    struct Workspace {
        dir: PathBuf,
        root: PathBuf,
        doc_id: String,
        doc_dir: PathBuf,
        repo: Repository,
    }

    impl Workspace {
        fn new(tag: &str) -> Self {
            static SEQ: AtomicU64 = AtomicU64::new(0);
            let seq = SEQ.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!(
                "dnx-history-test-{}-{seq}-{tag}",
                std::process::id()
            ));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            let root = dir.join("项目");
            let settings = dir.join("ui.toml");
            project::create_project(&root, "历史项目", &settings).unwrap();
            let doc_id = project::create_document(&root, "初始标题", SystemTime::now()).unwrap();
            let doc_dir = root.join("docs").join(&doc_id);
            fs::write(doc_dir.join("正文.md"), "第一版正文\n").unwrap();
            let repo = Repository::open(&root).unwrap();
            Self {
                dir,
                root,
                doc_id,
                doc_dir,
                repo,
            }
        }

        fn body_path(&self) -> PathBuf {
            self.doc_dir.join("正文.md")
        }

        fn attr_path(&self) -> PathBuf {
            self.doc_dir.join("属性.toml")
        }

        fn session(&self) -> EditorSession {
            EditorSession::new(project::load(&self.root, &self.doc_id).unwrap())
        }

        /// 提交一次（先落盘再提交），返回提交记录。
        fn commit_with(
            &self,
            session: &mut EditorSession,
            message: &str,
        ) -> Result<CommitRecord, HistoryError> {
            let repo = &self.repo;
            let doc_id = &self.doc_id;
            let doc_dir = &self.doc_dir;
            commit(
                &mut || {
                    session.flush_body().map(|_| ())?;
                    session.flush_meta().map(|_| ())
                },
                repo,
                doc_id,
                doc_dir,
                message,
            )
        }
    }

    impl Drop for Workspace {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.dir);
        }
    }

    #[test]
    fn commit_captures_the_flushed_on_disk_body_not_the_stale_buffer() {
        let ws = Workspace::new("commit-flushed");
        let mut session = ws.session();
        // 缓冲区有未落盘的改动：提交必须先落盘，提交对象里是磁盘上的当前内容。
        session.draft.buffer.push_str("未落盘的改动\n");
        session.mark_dirty(Instant::now());

        let record = ws.commit_with(&mut session, "带未落盘改动的提交").unwrap();
        let on_disk = fs::read(ws.body_path()).unwrap();
        assert_eq!(
            record.commit.blob,
            ObjectId::hash(&on_disk),
            "提交对象的正文 blob 应等于落盘后文件内容的哈希"
        );
        assert_eq!(
            ws.repo.read_blob(record.commit.blob).unwrap(),
            on_disk,
            "版本库里的正文与磁盘逐字节一致"
        );
        assert_eq!(session.save_state(), &crate::autosave::SaveState::Clean);
        assert_eq!(record.commit.message, "带未落盘改动的提交");
    }

    #[test]
    fn commit_does_not_happen_when_the_flush_fails() {
        let ws = Workspace::new("commit-flush-fails");
        let mut session = ws.session();
        session.draft.buffer.push_str("改动\n");
        session.mark_dirty(Instant::now());
        // 公文目录被删：落盘失败，提交不得发生。
        fs::remove_dir_all(&ws.doc_dir).unwrap();

        let err = ws
            .commit_with(&mut session, "不该发生的提交")
            .expect_err("落盘失败时不应提交");
        assert!(matches!(err, HistoryError::Save(_)), "{err}");
        assert!(
            ws.repo.log(&ws.doc_id).unwrap().is_empty(),
            "提交数不变：仍是零个提交"
        );
        assert!(err.to_string().contains("正文.md"), "{err}");
    }

    #[test]
    fn has_changes_is_true_without_commits_false_after_commit_and_true_after_editing() {
        let ws = Workspace::new("has-changes");
        let mut session = ws.session();
        assert!(
            has_changes(&ws.repo, &ws.doc_id, &ws.doc_dir).unwrap(),
            "没有任何提交时恒为真"
        );

        ws.commit_with(&mut session, "首次提交").unwrap();
        assert!(
            !has_changes(&ws.repo, &ws.doc_id, &ws.doc_dir).unwrap(),
            "提交后工作区与最新提交相同"
        );

        // 改动磁盘上的正文（等价于编辑器落盘之后）：按钮重新可用。
        fs::write(ws.body_path(), "第一版正文\n新增一行\n").unwrap();
        assert!(has_changes(&ws.repo, &ws.doc_id, &ws.doc_dir).unwrap());
    }

    #[test]
    fn rollback_restores_files_and_buffer_and_leaves_no_pending_debounce() {
        let ws = Workspace::new("rollback");
        let mut session = ws.session();
        let first = ws.commit_with(&mut session, "第一版").unwrap();
        let body_v1 = fs::read(ws.body_path()).unwrap();
        let attr_v1 = fs::read(ws.attr_path()).unwrap();

        // 第二版：正文与属性都改。
        session.draft.buffer = "第二版正文\n".to_owned();
        session.doc_meta.signature = Some("第二版署名".to_owned());
        session.mark_dirty(Instant::now());
        session.mark_meta_dirty(Instant::now());
        let second = ws.commit_with(&mut session, "第二版").unwrap();
        assert_ne!(first.id, second.id);

        // 再在缓冲区里留一段未落盘的改动，然后回滚到第一版（工作区脏 → 强制）。
        session.draft.buffer.push_str("回滚前未落盘的改动\n");
        session.mark_dirty(Instant::now());
        let report = checkout(
            &mut || {
                session.flush_body().map(|_| ())?;
                session.flush_meta().map(|_| ())
            },
            &ws.repo,
            &ws.doc_id,
            &ws.doc_dir,
            first.id,
            true,
        )
        .unwrap();
        assert_eq!(report.removed_assets, 0);

        assert_eq!(fs::read(ws.body_path()).unwrap(), body_v1, "正文与目标版本逐字节一致");
        assert_eq!(fs::read(ws.attr_path()).unwrap(), attr_v1, "属性与目标版本逐字节一致");

        // 回滚后按磁盘重载会话：缓冲区等于新文件内容，没有未到期的防抖。
        session.cancel_pending_saves();
        let mut reloaded = reload_session(&ws.root, &ws.doc_id).unwrap();
        assert_eq!(reloaded.draft.buffer.as_bytes(), body_v1.as_slice());
        assert_eq!(reloaded.doc_meta.signature, None, "属性草稿按新文件重新读取");
        assert!(reloaded.due().is_none() && reloaded.meta_due().is_none());
        assert!(reloaded.save_if_due(Instant::now() + DEBOUNCE * 10).is_none());
        assert!(
            reloaded
                .save_meta_if_due(Instant::now() + DEBOUNCE * 10)
                .is_none(),
            "到点后不会再写盘"
        );
        assert_eq!(fs::read(ws.body_path()).unwrap(), body_v1);
        assert_eq!(fs::read(ws.attr_path()).unwrap(), attr_v1);

        // 列表不变：ref 仍指向第二版。
        let log = ws.repo.log(&ws.doc_id).unwrap();
        assert_eq!(log.len(), 2, "回滚不改 ref");
        assert_eq!(log[0].id, second.id);
    }

    #[test]
    fn purge_without_deleting_workspace_clears_history_and_keeps_shared_objects() {
        let ws = Workspace::new("purge-keep");
        // 第二份公文与第一份共用同一份正文：它的正文 blob 会被保留。
        let other_id = project::create_document(&ws.root, "另一份", SystemTime::now()).unwrap();
        let other_dir = ws.root.join("docs").join(&other_id);
        fs::write(other_dir.join("正文.md"), "第一版正文\n").unwrap();
        let mut session = ws.session();
        ws.commit_with(&mut session, "第一份的首个提交").unwrap();
        ws.repo
            .commit(&other_id, &other_dir, "另一份的首个提交")
            .unwrap();
        ws.repo
            .create_tag(&ws.doc_id, "v1", ws.repo.log(&ws.doc_id).unwrap()[0].id)
            .unwrap();
        let shared_body = b"\xe7\xac\xac\xe4\xb8\x80\xe7\x89\x88\xe6\xad\xa3\xe6\x96\x87\n";
        let _ = shared_body;

        let report = purge(&ws.repo, &ws.doc_id, false).unwrap();
        assert!(report.removed_ref);
        assert_eq!(report.removed_tags, 1);
        assert!(!report.deleted_workspace);
        assert!(ws.doc_dir.join("正文.md").is_file(), "工作区文件仍在");
        assert!(ws.doc_dir.join("属性.toml").is_file());
        assert!(ws.repo.log(&ws.doc_id).unwrap().is_empty(), "提交数归零");
        assert!(ws.repo.list_tags(&ws.doc_id).unwrap().is_empty(), "标签为空");

        // 保留的共享对象：另一份公文还在用的正文 blob，逐个可读。
        let other_head = ws.repo.log(&other_id).unwrap();
        assert_eq!(other_head.len(), 1, "别的公文历史不受影响");
        let other_body = ws.repo.read_blob(other_head[0].commit.blob).unwrap();
        assert_eq!(other_body, b"\xe7\xac\xac\xe4\xb8\x80\xe7\x89\x88\xe6\xad\xa3\xe6\x96\x87\n");
        let retained = &report.retained_shared_blobs;
        assert!(
            retained.contains(&other_head[0].commit.blob),
            "保留列表应含别的公文还在用的对象：{retained:?}"
        );
        for id in retained {
            assert!(ws.repo.read_blob(*id).is_ok(), "保留的对象必须仍可读：{id}");
        }
        assert!(ws.repo.fsck().unwrap().is_clean(), "清除后版本库无损坏");
    }

    #[test]
    fn purge_with_deleting_workspace_removes_the_document_directory() {
        let ws = Workspace::new("purge-delete");
        let mut session = ws.session();
        ws.commit_with(&mut session, "首个提交").unwrap();

        let report = purge(&ws.repo, &ws.doc_id, true).unwrap();
        assert!(report.deleted_workspace);
        assert!(!ws.doc_dir.exists(), "公文目录应已删除");
        assert!(ws.repo.log(&ws.doc_id).unwrap().is_empty());
    }

    /// 对象库全部文件（相对路径 + 字节）快照：用于断言只读操作不改写对象库。
    fn object_snapshot(root: &Path) -> Vec<(PathBuf, Vec<u8>)> {
        fn walk(dir: &Path, root: &Path, out: &mut Vec<(PathBuf, Vec<u8>)>) {
            let Ok(entries) = fs::read_dir(dir) else {
                return;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_dir() {
                    walk(&path, root, out);
                } else if let Ok(bytes) = fs::read(&path) {
                    out.push((path.strip_prefix(root).unwrap().to_path_buf(), bytes));
                }
            }
        }
        let mut out = Vec::new();
        walk(&root.join(".dnx").join("objects"), root, &mut out);
        out.sort_by(|a, b| a.0.cmp(&b.0));
        out
    }

    /// 对象文件路径：`.dnx/objects/{blob,commit}/<前 2 位>/<后 62 位>`。
    fn object_path(root: &Path, kind: &str, id: ObjectId) -> PathBuf {
        let hex = id.to_hex();
        root.join(".dnx")
            .join("objects")
            .join(kind)
            .join(&hex[..2])
            .join(&hex[2..])
    }

    #[test]
    fn commit_body_reads_the_committed_bytes_consistently_and_ignores_workspace_changes() {
        let ws = Workspace::new("commit-body-read");
        // 非 LF 行尾且末行无换行：按提交时落盘的原始字节读取，不做换行归一化。
        let original: &[u8] = b"line1\r\nline2\r\nlast-line";
        fs::write(ws.body_path(), original).unwrap();
        let record = ws
            .repo
            .commit(&ws.doc_id, &ws.doc_dir, "原样字节")
            .unwrap();
        assert_eq!(
            commit_body(&ws.repo, record.id).unwrap().as_bytes(),
            original,
            "读取结果应与提交时落盘的正文逐字节一致"
        );
        assert_eq!(
            commit_body(&ws.repo, record.id).unwrap(),
            commit_body(&ws.repo, record.id).unwrap(),
            "同一提交多次读取应返回同一正文"
        );

        // 工作区正文被改写后：旧提交仍返回旧正文，且读取前后工作区与对象库都不变。
        let modified = b"workspace changed\n".to_vec();
        fs::write(ws.body_path(), &modified).unwrap();
        let before_ws = fs::read(ws.body_path()).unwrap();
        let before_objects = object_snapshot(&ws.root);
        let body = commit_body(&ws.repo, record.id).unwrap();
        assert_eq!(body.as_bytes(), original, "旧提交应返回旧正文");
        assert_eq!(fs::read(ws.body_path()).unwrap(), before_ws, "读取不写工作区");
        assert_eq!(
            object_snapshot(&ws.root),
            before_objects,
            "读取不写对象库"
        );
    }

    #[test]
    fn commit_body_reports_missing_corrupt_and_non_utf8_objects() {
        let ws = Workspace::new("commit-body-errors");
        // 不存在的提交。
        let missing = ObjectId::hash(b"never-committed");
        let err = commit_body(&ws.repo, missing).expect_err("不存在的提交应报错");
        assert!(
            matches!(err, VcsError::ObjectNotFound { .. }),
            "应是对象不存在：{err}"
        );
        assert!(!err.to_string().is_empty());

        // 正文对象被篡改（对象文件字节与 ID 不符）：返回可显示错误，不 panic。
        let record = ws
            .repo
            .commit(&ws.doc_id, &ws.doc_dir, "正常提交")
            .unwrap();
        let blob_file = object_path(&ws.root, "blob", record.commit.blob);
        fs::write(&blob_file, b"tampered bytes").unwrap();
        let err = commit_body(&ws.repo, record.id).expect_err("损坏对象应报错");
        assert!(
            matches!(err, VcsError::CorruptObject { .. }),
            "应是对象损坏：{err}"
        );
        assert!(!err.to_string().is_empty());

        // 非 UTF-8 正文对象：NotUtf8 { what: "正文" }。
        fs::write(&blob_file, b"normal body\n").unwrap();
        fs::write(ws.body_path(), b"\xff\xfe invalid utf8\n").unwrap();
        let bad = ws
            .repo
            .commit(&ws.doc_id, &ws.doc_dir, "非 UTF-8 正文")
            .unwrap();
        let err = commit_body(&ws.repo, bad.id).expect_err("非 UTF-8 正文应报错");
        assert!(
            matches!(err, VcsError::NotUtf8 { what: "正文", .. }),
            "应返回 NotUtf8 正文：{err}"
        );
        assert!(err.to_string().contains("不是合法的 UTF-8"), "{err}");
    }

    #[test]
    fn meta_value_text_keeps_absent_blank_and_present_apart() {
        assert_eq!(value_text(&MetaValue::Absent), "缺键");
        assert_eq!(value_text(&MetaValue::Blank), "显式空串");
        assert_eq!(value_text(&MetaValue::Present("某单位".to_owned())), "“某单位”");
        assert_eq!(field_name(MetaField::Signature), "署名");
    }

    #[test]
    fn line_display_notes_unusual_line_endings_and_body_lines_skip_equal() {
        assert_eq!(line_display("普通行\n"), ("普通行".to_owned(), None));
        assert_eq!(
            line_display("CRLF 行\r\n"),
            ("CRLF 行".to_owned(), Some("行尾 CRLF"))
        );
        assert_eq!(line_display("末行"), ("末行".to_owned(), Some("无行尾换行")));

        assert!(body_line_display(&LineChange::Equal("未变\n".to_owned())).is_none());
        let inserted = body_line_display(&LineChange::Insert("新增\n".to_owned())).unwrap();
        assert_eq!(inserted.0, "+ ");
        assert_eq!(inserted.1, "新增");
        let deleted = body_line_display(&LineChange::Delete("删除\r\n".to_owned())).unwrap();
        assert_eq!(deleted.0, "- ");
        assert_eq!(deleted.2, Some("行尾 CRLF"));
    }
}
