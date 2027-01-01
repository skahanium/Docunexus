//! 项目级属性草稿与自动保存（S4.5 §3.3，编排层，不依赖 cpui）。
//!
//! 项目页“项目设置”对话框编辑 `project.toml` 的六个可留空字段：项目名称、说明、标签、
//! 默认标题、默认署名、默认成文日期（S5.4 §3.3）。输入框文本留在 [`ProjectAttrs`] 里
//! （持久 `String`，直接绑到 cpui `text_input`，不因每帧重建丢失光标与撤销历史）；留空
//! （纯空白）即该键不写；标签按半角 `,` / 全角 `，` 拆分后交给
//! `dnx_doc::normalize_project_tags` 规范化。改动经防抖（与正文、文档属性共用 400 ms）
//! 到点保存，写前留 `project.toml.bak`。

use std::path::{Path, PathBuf};
use std::time::Instant;

use dnx_doc::{BackupSummary, ProjectMeta, RestoreSummary, export_meta_backup, load_project_meta, restore_meta_backup};

use crate::autosave::{self, Debouncer, SaveError, SaveState};
use crate::draft::EditorSession;

/// 项目级属性草稿：项目根目录、六个输入框文本、当前草稿与自动保存防抖状态机。
#[derive(Debug)]
pub struct ProjectAttrs {
    /// 项目根目录（定位 `project.toml` 与刷新显示名）。
    pub root: PathBuf,
    /// 当前草稿（由六个输入框文本转换，留空即该键不写）。
    pub meta: ProjectMeta,
    /// 项目设置对话框输入框：项目名称。
    pub name: String,
    /// 项目设置对话框输入框：项目说明。
    pub description: String,
    /// 项目设置对话框输入框：标签（逗号分隔文本）。
    pub tags_text: String,
    /// 项目设置对话框输入框：默认标题。
    pub title: String,
    /// 项目设置对话框输入框：默认署名。
    pub signature: String,
    /// 项目设置对话框输入框：默认成文日期。
    pub date: String,
    /// 项目属性自动保存防抖状态机。
    pub autosave: Debouncer,
    /// 读取 `project.toml` 失败时的原因；非空时**禁止写盘**——不把默认值写进读不出的原文件。
    pub load_error: Option<String>,
}

impl ProjectAttrs {
    /// 用已读取的项目级属性和项目根目录构造草稿（说明与标签从已有 `ProjectMeta` 回填）。
    pub fn new(root: &Path, meta: ProjectMeta) -> Self {
        Self {
            root: root.to_path_buf(),
            name: meta.name.clone().unwrap_or_default(),
            description: meta.description.clone().unwrap_or_default(),
            tags_text: meta.tags.join(", "),
            title: meta.title.clone().unwrap_or_default(),
            signature: meta.signature.clone().unwrap_or_default(),
            date: meta.date.clone().unwrap_or_default(),
            meta,
            autosave: Debouncer::new(),
            load_error: None,
        }
    }

    /// `project.toml` 读不出时的草稿：输入框为空、**写盘被拒绝**（避免覆盖读不出的原文件）。
    pub fn unreadable(root: &Path, reason: impl Into<String>) -> Self {
        let mut attrs = Self::new(root, ProjectMeta::default());
        attrs.load_error = Some(reason.into());
        attrs
    }

    /// `project.toml` 路径。
    pub fn project_toml(&self) -> PathBuf {
        autosave::project_meta_path(&self.root)
    }

    /// 由六个输入框文本构造项目级属性：留空（纯空白）即该键不写；标签拆分并规范化。
    pub fn meta_from_inputs(&self) -> ProjectMeta {
        fn opt(text: &str) -> Option<String> {
            if text.trim().is_empty() {
                None
            } else {
                Some(text.to_owned())
            }
        }
        ProjectMeta {
            name: opt(&self.name),
            title: opt(&self.title),
            signature: opt(&self.signature),
            date: opt(&self.date),
            description: opt(&self.description),
            tags: parse_tags_text(&self.tags_text),
        }
    }

    /// 输入框内容变化后同步草稿；草稿确有变化时标脏（400 ms 防抖）并返回 `true`。
    pub fn sync_draft(&mut self, now: Instant) -> bool {
        let next = self.meta_from_inputs();
        if next == self.meta {
            return false;
        }
        self.meta = next;
        self.autosave.mark_dirty(now);
        true
    }

    /// 项目属性当前保存状态。
    pub fn save_state(&self) -> &SaveState {
        self.autosave.state()
    }

    /// 成功写盘次数。
    pub fn save_count(&self) -> u64 {
        self.autosave.save_count()
    }

    /// 防抖到点时刻（没有待保存时 `None`）。
    pub fn due(&self) -> Option<Instant> {
        self.autosave.due()
    }

    /// 到点则写 `project.toml`（写前留 `project.toml.bak`）。
    ///
    /// `project.toml` 读不出时（[`ProjectAttrs::unreadable`]）拒绝写盘并把原因记入失败状态，
    /// 不把默认值写进读不出的原文件。
    pub fn save_if_due(&mut self, now: Instant) -> Option<Result<(), SaveError>> {
        if !self.autosave.is_due(now) {
            return None;
        }
        if self.load_error.is_some() {
            return Some(Err(self.refuse_write()));
        }
        let path = self.project_toml();
        autosave::save_project_meta_if_due(&path, &self.meta, &mut self.autosave, now)
    }

    /// 立即同步落盘（`flush()`）：未到期的防抖也立即写；`Clean` 时不写。
    pub fn flush(&mut self) -> Result<bool, SaveError> {
        if matches!(self.autosave.state(), SaveState::Clean) {
            return Ok(false);
        }
        if self.load_error.is_some() {
            return Err(self.refuse_write());
        }
        let path = self.project_toml();
        autosave::flush_project_meta(&path, &self.meta, &mut self.autosave)
    }

    fn refuse_write(&mut self) -> SaveError {
        let reason = self.load_error.clone().unwrap_or_default();
        let err = SaveError {
            path: self.project_toml(),
            reason: format!("项目级属性读取失败，为避免覆盖原文件未写盘：{reason}"),
        };
        self.autosave.finish_failed(err.to_string());
        err
    }

    /// 当前草稿对应的显示用项目名（`name` 空或纯空白时回落目录名）。
    pub fn display_name(&self) -> String {
        crate::project::display_name_for(&self.root, &self.meta)
    }
}

/// 把标签输入框文本按半角 `,` 与全角 `，` 拆分，再经
/// `dnx_doc::normalize_project_tags` 做 trim、去空、忽略大小写去重并保留首次写法（S5.4 §3.3.2）。
pub fn parse_tags_text(text: &str) -> Vec<String> {
    let parts: Vec<String> = text
        .split([',', '，'])
        .map(|part| part.to_owned())
        .collect();
    dnx_doc::normalize_project_tags(&parts)
}

// ------------// ---------------------------------------------------------------------------
// 属性备份导出与恢复（S4.9 §3.2、C-65；编排层，不依赖 cpui）
// ---------------------------------------------------------------------------

/// 导出项目属性备份：经 `dnx_doc::export_meta_backup` 先整体校验再原子写目标文件。
/// 任一 `属性.toml` 不合法时库层不写目标，原样返回 `DocError`。
pub fn export_project_meta_backup(
    project_root: &Path,
    target: &Path,
) -> Result<BackupSummary, dnx_doc::DocError> {
    export_meta_backup(project_root, target)
}

/// 恢复属性备份后的内存刷新结果。
#[derive(Debug)]
pub struct RestoredAttrs {
    /// 备份恢复摘要（含恢复的公文数）。
    pub summary: RestoreSummary,
    /// 当前公文属性草稿是否已按新文件重读成功。
    pub doc_meta_reloaded: bool,
    /// 当前公文重读失败时的原因（恢复文件本身已落盘，不因此回滚文件）。
    pub doc_meta_error: Option<String>,
}

/// 从 `backup` 恢复项目属性并刷新内存草稿（S4.9 §3.2）：
///
/// - 库层先整体校验再落盘；校验失败原样返回 `DocError`，内存草稿与文件都不动；
/// - 成功后：项目级草稿从磁盘重读（`ProjectAttrs::new` 自带干净防抖）；
///   当前公文立即 `meta_autosave.cancel()` 并经 `reload_meta_from_disk` 从磁盘重读
///   `doc_meta` 与合并后的 `meta`、作废草稿缓存强制重算（读盘失败也只取消防抖并标错，不写旧草稿）。
/// - 正文缓冲、`资源/` 与 `.dnx/` 不被触碰；备份里有而工作区没有的公文目录由库层建出。
pub fn restore_project_meta_and_reload(
    project_root: &Path,
    backup: &Path,
    project_attrs: &mut Option<ProjectAttrs>,
    session: Option<&mut EditorSession>,
) -> Result<RestoredAttrs, dnx_doc::DocError> {
    let summary = restore_meta_backup(project_root, backup)?;

    match load_project_meta(&project_root.join("project.toml")) {
        Ok(meta) => *project_attrs = Some(ProjectAttrs::new(project_root, meta)),
        Err(err) => *project_attrs = Some(ProjectAttrs::unreadable(project_root, err.to_string())),
    }

    let mut doc_meta_reloaded = false;
    let mut doc_meta_error = None;
    if let Some(session) = session {
        session.meta_autosave.cancel();
        match session.reload_meta_from_disk() {
            Ok(()) => doc_meta_reloaded = true,
            Err(err) => {
                session.reload_effective_meta();
                doc_meta_error = Some(err);
            }
        }
    }

    Ok(RestoredAttrs {
        summary,
        doc_meta_reloaded,
        doc_meta_error,
    })
}

/// 一次统一 `flush()` 的结果：哪些目标真正写了盘（`Clean` 的目标不写）。
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct FlushOutcome {
    /// 正文写了盘。
    pub body_saved: bool,
    /// 文档级属性写了盘。
    pub doc_meta_saved: bool,
    /// 项目级属性写了盘。
    pub project_meta_saved: bool,
}

/// 统一 `flush()`（S4.4 §3.1、S4.5 §3.4）：取消未到期的防抖，把正文、文档级属性、
/// 项目级属性全部同步落盘；任一失败即整体失败并立即返回错误（失败目标已进入 `Failed`，
/// 后续目标不再写）。
///
/// 项目级属性落盘成功后，当前公文的生效属性可能变化：立即重新 `load_meta` 并强制重算
/// 一次校验。文档级属性落盘后的重新合并由 [`EditorSession::flush_meta`] 自己完成。
pub fn flush_all(
    editor: &mut Option<EditorSession>,
    project_attrs: &mut Option<ProjectAttrs>,
) -> Result<FlushOutcome, SaveError> {
    let body_saved = match editor.as_mut() {
        Some(session) => session.flush_body()?,
        None => false,
    };
    let doc_meta_saved = match editor.as_mut() {
        Some(session) => session.flush_meta()?,
        None => false,
    };
    let project_meta_saved = match project_attrs.as_mut() {
        Some(attrs) => attrs.flush()?,
        None => false,
    };
    if project_meta_saved {
        if let Some(session) = editor.as_mut() {
            session.reload_effective_meta();
        }
    }
    Ok(FlushOutcome {
        body_saved,
        doc_meta_saved,
        project_meta_saved,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::sync::atomic::{AtomicU64, Ordering};

    fn scratch(tag: &str) -> PathBuf {
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let seq = SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "dnx-attrs-test-{}-{seq}-{tag}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn meta_from_inputs_round_trips_all_fields_and_normalizes_tags() {
        let meta = ProjectMeta {
            name: Some("项目名".to_owned()),
            title: Some("默认标题".to_owned()),
            signature: Some("默认署名".to_owned()),
            date: Some("2026年12月31日".to_owned()),
            description: Some("项目说明".to_owned()),
            tags: vec!["工作".to_owned(), "年度".to_owned()],
        };
        let mut attrs = ProjectAttrs::new(Path::new("项目"), meta.clone());
        assert_eq!(
            attrs.meta_from_inputs(),
            meta,
            "ProjectAttrs::new 回填说明与标签后，原样往返六个字段"
        );

        attrs.name = "新名".to_owned();
        attrs.description = "新的项目说明".to_owned();
        attrs.tags_text = " 工作 ，, 年度，工作，Work，work，  ， ".to_owned();
        let next = attrs.meta_from_inputs();
        assert_eq!(next.name.as_deref(), Some("新名"));
        assert_eq!(next.title.as_deref(), Some("默认标题"));
        assert_eq!(next.signature.as_deref(), Some("默认署名"));
        assert_eq!(next.date.as_deref(), Some("2026年12月31日"));
        assert_eq!(next.description.as_deref(), Some("新的项目说明"));
        assert_eq!(
            next.tags,
            vec!["工作".to_owned(), "年度".to_owned(), "Work".to_owned()],
            "半角/全角逗号拆分、trim、去空、忽略大小写去重并保留首次写法"
        );
        assert_eq!(parse_tags_text("  "), Vec::<String>::new());
        assert_eq!(parse_tags_text(""), Vec::<String>::new());
    }

    #[test]
    fn blank_description_and_tags_do_not_write_keys_and_read_semantics_kept() {
        let root = scratch("blank-desc-tags");
        let project_toml = root.join("project.toml");
        let mut attrs = ProjectAttrs::new(&root, ProjectMeta::default());
        attrs.name = "项目".to_owned();
        attrs.description = "   ".to_owned();
        attrs.tags_text = " , ， ".to_owned();
        let meta = attrs.meta_from_inputs();
        assert_eq!(meta.description, None, "界面留空不写 description 键");
        assert!(meta.tags.is_empty(), "空标签不写 tags 键");
        dnx_doc::save_project_meta(&project_toml, &meta).unwrap();
        let text = fs::read_to_string(&project_toml).unwrap();
        assert!(!text.contains("description"), "{text}");
        assert!(!text.contains("tags"), "{text}");

        // 已有文件中显式空串保持 Some("")，缺键保持 None。
        fs::write(&project_toml, "name = \"项目\"\ndescription = \"\"\n").unwrap();
        let loaded = load_project_meta(&project_toml).unwrap();
        assert_eq!(loaded.description.as_deref(), Some(""));
        assert!(loaded.tags.is_empty());
        let from_blank = ProjectAttrs::new(&root, loaded);
        assert_eq!(from_blank.description, "", "显式空串读入表单仍为空输入");
        assert!(from_blank.meta.description.as_deref() == Some(""), "构造保留读回语义");
        fs::write(&project_toml, "name = \"老项目\"\n").unwrap();
        let legacy = load_project_meta(&project_toml).unwrap();
        assert_eq!(legacy.description, None);
        assert!(legacy.tags.is_empty());
        fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn save_keeps_bak_of_previous_content_and_failure_keeps_draft_and_file() {
        let root = scratch("bak-atomic");
        let project_toml = root.join("project.toml");
        fs::write(&project_toml, "name = \"初始项目\"\n").unwrap();
        let before = fs::read(&project_toml).unwrap();

        let meta = load_project_meta(&project_toml).unwrap();
        let mut attrs = ProjectAttrs::new(&root, meta);
        let now = Instant::now();
        attrs.name = "第一次改名".to_owned();
        assert!(attrs.sync_draft(now));
        let first = attrs.save_if_due(now + crate::autosave::DEBOUNCE);
        assert!(matches!(first, Some(Ok(()))), "第一次保存应成功: {first:?}");
        assert_eq!(
            fs::read(project_toml.with_extension("toml.bak")).unwrap(),
            before,
            "第一次保存的 .bak 是保存前内容"
        );
        let first_text = fs::read_to_string(&project_toml).unwrap();
        assert!(first_text.contains("第一次改名"), "{first_text}");

        attrs.name = "第二次改名".to_owned();
        let later = now + crate::autosave::DEBOUNCE * 2;
        assert!(attrs.sync_draft(later));
        let second = attrs.save_if_due(later + crate::autosave::DEBOUNCE);
        assert!(matches!(second, Some(Ok(()))), "第二次保存应成功: {second:?}");
        assert_eq!(
            fs::read_to_string(project_toml.with_extension("toml.bak")).unwrap(),
            first_text,
            "第二次保存的 .bak 是第一次内容"
        );

        // 写盘失败：草稿保留、磁盘不变、状态为失败。
        let count_before = attrs.save_count();
        let disk_before = fs::read(&project_toml).unwrap();
        let mut perms = fs::metadata(&project_toml).unwrap().permissions();
        perms.set_readonly(true);
        fs::set_permissions(&project_toml, perms).unwrap();
        attrs.name = "失败草稿".to_owned();
        let failed_now = later + crate::autosave::DEBOUNCE * 2;
        assert!(attrs.sync_draft(failed_now));
        let failed = attrs.save_if_due(failed_now + crate::autosave::DEBOUNCE);
        let mut perms = fs::metadata(&project_toml).unwrap().permissions();
        #[allow(clippy::permissions_set_readonly_false)]
        perms.set_readonly(false);
        fs::set_permissions(&project_toml, perms).unwrap();
        let err = match failed {
            Some(Err(err)) => err,
            other => panic!("只读 project.toml 保存应失败: {other:?}"),
        };
        assert!(
            err.to_string().contains(&project_toml.to_string_lossy().to_string()),
            "失败原因应带路径：{err}"
        );
        assert_eq!(attrs.name, "失败草稿", "草稿不得丢失");
        assert_eq!(attrs.meta.name.as_deref(), Some("失败草稿"));
        assert!(matches!(attrs.save_state(), SaveState::Failed { .. }));
        assert_eq!(attrs.save_count(), count_before, "失败不计成功保存");
        assert_eq!(
            fs::read(&project_toml).unwrap(),
            disk_before,
            "保存失败时原文件不得被改写"
        );
        fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn blank_inputs_do_not_write_keys_and_non_blank_keeps_verbatim() {
        let mut attrs = ProjectAttrs::new(Path::new("项目"), ProjectMeta::default());
        attrs.name = "  ".to_owned();
        attrs.title = "默认标题".to_owned();
        attrs.signature = String::new();
        attrs.date = " 2026年12月30日 ".to_owned();
        let meta = attrs.meta_from_inputs();
        assert_eq!(meta.name, None, "纯空白即该键不写");
        assert_eq!(meta.title.as_deref(), Some("默认标题"));
        assert_eq!(meta.signature, None);
        assert_eq!(
            meta.date.as_deref(),
            Some(" 2026年12月30日 "),
            "非空白值原样保留，不擅自裁剪"
        );
    }

    #[test]
    fn unreadable_project_meta_refuses_to_write_and_keeps_file_untouched() {
        let root = scratch("unreadable");
        let project_toml = root.join("project.toml");
        fs::write(&project_toml, "这不是合法的 TOML = \n").unwrap();
        let before = fs::read(&project_toml).unwrap();

        let mut attrs = ProjectAttrs::unreadable(&root, "不是合法的 TOML");
        attrs.name = "新名字".to_owned();
        assert!(attrs.sync_draft(Instant::now()), "输入框改动仍同步草稿");

        let outcome = attrs.save_if_due(Instant::now() + crate::autosave::DEBOUNCE);
        let err = match outcome {
            Some(Err(err)) => err,
            other => panic!("读不出的项目级属性应拒绝写盘: {other:?}"),
        };
        assert!(err.to_string().contains("未写盘"), "{err}");
        assert!(matches!(attrs.save_state(), SaveState::Failed { .. }));
        assert_eq!(fs::read(&project_toml).unwrap(), before, "原文件不得被改写");
        assert_eq!(attrs.save_count(), 0);

        // flush 同样拒绝。
        attrs.autosave.mark_dirty(Instant::now());
        assert!(attrs.flush().is_err());
        assert_eq!(fs::read(&project_toml).unwrap(), before);

        fs::remove_dir_all(&root).ok();
    }

    fn backup_scratch(tag: &str) -> PathBuf {
        static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "dnx-backup-test-{}-{}-{tag}",
            std::process::id(),
            COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn make_backup_project(root: &Path) {
        std::fs::create_dir_all(root.join("docs/doc-one")).unwrap();
        std::fs::create_dir_all(root.join("docs/doc-two")).unwrap();
        dnx_doc::save_project_meta(
            &root.join("project.toml"),
            &ProjectMeta {
                name: Some("备份项目".to_owned()),
                title: None, // 显式缺键
                signature: Some(String::new()), // 显式空串（不回落）
                date: Some("2026年12月31日".to_owned()),
                description: Some("备份里的说明".to_owned()),
                tags: vec!["工作".to_owned(), "年度".to_owned()],
            },
        )
        .unwrap();
        dnx_doc::save_doc_meta(
            &root.join("docs/doc-one/属性.toml"),
            &dnx_doc::DocMeta {
                doc_id: "doc-one".to_owned(),
                title: Some(String::new()), // 显式空串
                signature: None, // 缺键回落项目默认
                date: None,
            },
        )
        .unwrap();
        dnx_doc::save_doc_meta(
            &root.join("docs/doc-two/属性.toml"),
            &dnx_doc::DocMeta {
                doc_id: "doc-two".to_owned(),
                title: Some("第二份标题".to_owned()),
                signature: Some("第二署名".to_owned()),
                date: Some("2026年12月1日".to_owned()),
            },
        )
        .unwrap();
        std::fs::write(root.join("docs/doc-one/正文.md"), "一".repeat(20)).unwrap();
        std::fs::write(root.join("docs/doc-two/正文.md"), "二、正文保持不动".repeat(5)).unwrap();
    }

    #[test]
    fn export_then_restore_to_empty_dir_matches_files_byte_for_byte_and_keeps_none_vs_empty() {
        let dir = backup_scratch("roundtrip");
        let src = dir.join("src");
        make_backup_project(&src);
        let backup = dir.join("backup.toml");
        let summary = export_project_meta_backup(&src, &backup).expect("导出成功");
        assert_eq!(summary.documents, 2);

        // 恢复到空目录（目录尚无 project.toml / docs）。
        let dst = dir.join("dst-empty");
        std::fs::create_dir_all(&dst).unwrap();
        let restored = restore_meta_backup(&dst, &backup).expect("恢复到空目录成功");
        assert_eq!(restored.restored_documents, 2);

        assert_eq!(
            std::fs::read(dst.join("project.toml")).unwrap(),
            std::fs::read(src.join("project.toml")).unwrap(),
            "project.toml 逐字节一致"
        );
        for doc in ["doc-one", "doc-two"] {
            assert_eq!(
                std::fs::read(dst.join(format!("docs/{doc}/属性.toml"))).unwrap(),
                std::fs::read(src.join(format!("docs/{doc}/属性.toml"))).unwrap(),
                "{doc} 属性.toml 逐字节一致"
            );
        }
        let pm = load_project_meta(&dst.join("project.toml")).unwrap();
        assert_eq!(pm.title, None, "缺键保持 None");
        assert_eq!(pm.signature.as_deref(), Some(""), "显式空串保持 Some(\"\")");
        let d1 = dnx_doc::load_doc_meta(&dst.join("docs/doc-one/属性.toml")).unwrap();
        assert_eq!(d1.title.as_deref(), Some(""));
        assert_eq!(d1.signature, None);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn export_with_invalid_doc_meta_fails_and_leaves_no_target_file() {
        let dir = backup_scratch("export-bad");
        let src = dir.join("src");
        make_backup_project(&src);
        std::fs::write(
            src.join("docs/doc-two/属性.toml"),
            "doc-id = 'doc-other'\ntitle = '不一致'\n",
        )
        .unwrap();
        let target = dir.join("out/backup-should-not-exist.toml");
        std::fs::create_dir_all(target.parent().unwrap()).unwrap();
        let err = export_project_meta_backup(&src, &target).expect_err("doc-id 不一致应导出失败");
        assert!(err.to_string().contains("doc"), "{err}");
        assert!(!target.exists(), "导出失败时目标文件必须不存在");

        std::fs::write(src.join("docs/doc-two/属性.toml"), "title = [broken").unwrap();
        let err2 = export_project_meta_backup(&src, &target).expect_err("坏 TOML 也应失败");
        assert!(!err2.to_string().is_empty());
        assert!(!target.exists(), "第二次导出失败也不生成目标文件");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn restore_bad_backup_version_or_doc_id_mismatch_leaves_workspace_bytes_untouched() {
        let dir = backup_scratch("restore-bad");
        let root = dir.join("ws");
        make_backup_project(&root);
        let snapshot = |root: &Path| -> Vec<(String, Vec<u8>)> {
            let mut out = Vec::new();
            let mut stack = vec![root.to_path_buf()];
            while let Some(d) = stack.pop() {
                for e in std::fs::read_dir(&d).unwrap().flatten() {
                    let p = e.path();
                    if p.is_dir() {
                        stack.push(p);
                    } else {
                        out.push((
                            p.strip_prefix(root)
                                .unwrap()
                                .to_string_lossy()
                                .into_owned(),
                            std::fs::read(&p).unwrap(),
                        ));
                    }
                }
            }
            out.sort();
            out
        };
        let before = snapshot(&root);

        let bad_version = dir.join("bad-version.toml");
        std::fs::write(
            &bad_version,
            "format_version = 99\n[project]\nname = '坏版本'\n[docs]\n",
        )
        .unwrap();
        let mut project_attrs = Some(ProjectAttrs::new(
            &root,
            load_project_meta(&root.join("project.toml")).unwrap(),
        ));
        assert!(
            restore_project_meta_and_reload(&root, &bad_version, &mut project_attrs, None).is_err()
        );
        assert_eq!(snapshot(&root), before, "格式版本不对时工作区文件逐字节不变");

        let bad_doc_id = dir.join("bad-docid.toml");
        std::fs::write(
            &bad_doc_id,
            "format_version = 1\n[project]\nname = '名字'\n[docs.doc-one]\ndoc-id = 'doc-two'\ntitle = '错配'\n",
        )
        .unwrap();
        assert!(
            restore_project_meta_and_reload(&root, &bad_doc_id, &mut project_attrs, None).is_err()
        );
        assert_eq!(snapshot(&root), before, "doc-id 与表名不一致时工作区文件逐字节不变");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn restore_reloads_doc_and_project_drafts_and_cancels_pending_attribute_autosave() {
        use crate::project;
        use std::time::{Duration, Instant};

        let dir = backup_scratch("restore-draft");
        let root = dir.join("ws");
        make_backup_project(&root);
        let backup_dir = dir.join("src-good");
        make_backup_project(&backup_dir);
        dnx_doc::save_project_meta(
            &backup_dir.join("project.toml"),
            &ProjectMeta {
                name: Some("备份里的新项目名".to_owned()),
                title: Some("备份里的默认标题".to_owned()),
                signature: Some("备份署名".to_owned()),
                date: None,
                description: None,
                tags: Vec::new(),
            },
        )
        .unwrap();
        dnx_doc::save_doc_meta(
            &backup_dir.join("docs/doc-one/属性.toml"),
            &dnx_doc::DocMeta {
                doc_id: "doc-one".to_owned(),
                title: Some("备份恢复后的标题".to_owned()),
                signature: Some(String::new()),
                date: Some("2026年11月11日".to_owned()),
            },
        )
        .unwrap();
        let backup = dir.join("good-backup.toml");
        export_project_meta_backup(&backup_dir, &backup).unwrap();

        let doc_loaded = project::load(&root, "doc-one").unwrap();
        let mut session = EditorSession::new(doc_loaded);
        let mut project_attrs = Some(ProjectAttrs::new(
            &root,
            load_project_meta(&root.join("project.toml")).unwrap(),
        ));
        let now = Instant::now();
        {
            let pa = project_attrs.as_mut().unwrap();
            pa.name = "尚未保存的项目草稿".to_owned();
            assert!(pa.sync_draft(now));
            assert!(pa.due().is_some());
            session.doc_meta.title = Some("尚未保存的文档草稿".to_owned());
            session.mark_meta_dirty(now);
            assert!(session.meta_due().is_some());
        }

        let restored =
            restore_project_meta_and_reload(&root, &backup, &mut project_attrs, Some(&mut session))
                .expect("合法备份恢复成功");
        assert_eq!(restored.summary.restored_documents, 2);
        assert!(restored.doc_meta_reloaded);

        assert_eq!(session.doc_meta.title.as_deref(), Some("备份恢复后的标题"));
        assert_eq!(session.doc_meta.signature.as_deref(), Some(""));
        assert_eq!(session.meta.title, "备份恢复后的标题", "生效 meta 同步刷新");
        assert!(session.meta_due().is_none(), "文档属性未到期防抖已取消");
        assert!(matches!(session.meta_save_state(), SaveState::Clean));

        let pa = project_attrs.as_mut().unwrap();
        assert_eq!(pa.name, "备份里的新项目名", "项目草稿已从恢复后的文件重读");
        assert_eq!(pa.title, "备份里的默认标题");
        assert!(pa.due().is_none(), "项目属性不再有未到期防抖");
        assert!(matches!(pa.save_state(), SaveState::Clean));

        // 快进 10 秒：旧防抖不到点写盘，恢复出来的内容保持原样。
        let later = now + Duration::from_secs(10);
        assert!(pa.save_if_due(later).is_none());
        assert!(session.save_meta_if_due(later).is_none());
        let d1 = dnx_doc::load_doc_meta(&root.join("docs/doc-one/属性.toml")).unwrap();
        assert_eq!(d1.title.as_deref(), Some("备份恢复后的标题"));
        assert_eq!(
            std::fs::read_to_string(root.join("docs/doc-one/正文.md")).unwrap(),
            "一".repeat(20),
            "正文不受恢复影响"
        );
        std::fs::remove_dir_all(&dir).ok();
    }
}
