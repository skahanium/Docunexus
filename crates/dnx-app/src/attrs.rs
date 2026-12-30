//! 项目级属性草稿与自动保存（S4.5 §3.3，编排层，不依赖 cpui）。
//!
//! 设置抽屉的“项目”分区编辑 `project.toml` 的四个可留空字段：项目名称、默认标题、
//! 默认署名、默认成文日期。输入框文本留在 [`ProjectAttrs`] 里（持久 `String`，直接绑到
//! cpui `text_input`，不因每帧重建丢失光标与撤销历史）；留空（纯空白）即该键不写。
//! 改动经防抖（与正文、文档属性共用 400 ms）到点保存，写前留 `project.toml.bak`。

use std::path::{Path, PathBuf};
use std::time::Instant;

use dnx_doc::ProjectMeta;

use crate::autosave::{self, Debouncer, SaveError, SaveState};
use crate::draft::EditorSession;

/// 项目级属性草稿：项目根目录、四个输入框文本、当前草稿与自动保存防抖状态机。
#[derive(Debug)]
pub struct ProjectAttrs {
    /// 项目根目录（定位 `project.toml` 与刷新显示名）。
    pub root: PathBuf,
    /// 当前草稿（由四个输入框文本转换，留空即该键不写）。
    pub meta: ProjectMeta,
    /// 设置抽屉输入框：项目名称。
    pub name: String,
    /// 设置抽屉输入框：默认标题。
    pub title: String,
    /// 设置抽屉输入框：默认署名。
    pub signature: String,
    /// 设置抽屉输入框：默认成文日期。
    pub date: String,
    /// 项目属性自动保存防抖状态机。
    pub autosave: Debouncer,
}

impl ProjectAttrs {
    /// 用已读取的项目级属性和项目根目录构造草稿。
    pub fn new(root: &Path, meta: ProjectMeta) -> Self {
        Self {
            root: root.to_path_buf(),
            name: meta.name.clone().unwrap_or_default(),
            title: meta.title.clone().unwrap_or_default(),
            signature: meta.signature.clone().unwrap_or_default(),
            date: meta.date.clone().unwrap_or_default(),
            meta,
            autosave: Debouncer::new(),
        }
    }

    /// `project.toml` 路径。
    pub fn project_toml(&self) -> PathBuf {
        autosave::project_meta_path(&self.root)
    }

    /// 由四个输入框文本构造项目级属性：留空（纯空白）即该键不写。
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
    pub fn save_if_due(&mut self, now: Instant) -> Option<Result<(), SaveError>> {
        let path = self.project_toml();
        autosave::save_project_meta_if_due(&path, &self.meta, &mut self.autosave, now)
    }

    /// 立即同步落盘（`flush()`）：未到期的防抖也立即写；`Clean` 时不写。
    pub fn flush(&mut self) -> Result<bool, SaveError> {
        let path = self.project_toml();
        autosave::flush_project_meta(&path, &self.meta, &mut self.autosave)
    }

    /// 当前草稿对应的显示用项目名（`name` 空或纯空白时回落目录名）。
    pub fn display_name(&self) -> String {
        crate::project::display_name_for(&self.root, &self.meta)
    }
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
