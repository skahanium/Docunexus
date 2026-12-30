//! 编辑草稿：修订号与解析 / 校验 / 编号缓存（S4.3 §3.1，编排层，不依赖 cpui）。
//!
//! 重算顺序与 `dnx-cli` 的 `prepare`（核心管线 §4.1）一致：
//! `parse → validate →（无 error 才）number → 抽大纲`。
//! 解析、校验、编号只在缓冲区修订号变化后做一次，绝不每帧重算。
//!
//! 参数来源（S4.0 第 6 项）：`Spec` 与字体来自当前选中的模板；本步还没有模板选择，
//! 先固定用 `Spec::standard()` 与启动时加载的 `FontSet`（S4.7 / S4.8 接上模板后只替换
//! 这一个取值点并清零 `computed_revision` 强制重算一次，缓存逻辑不变）。

use std::ops::Range;
use std::path::{Path, PathBuf};
use std::time::Instant;

use dnx_core::{
    Block, Diagnostic, Document, HeadingLevel, Level, Meta, OutputCaps, Span, Spec,
};
use dnx_doc::{DocMeta, ProjectMeta, load_meta, load_project_meta, number, parse, validate};
use dnx_font::FontSet;

use crate::autosave::{self, Debouncer, SaveError, SaveState};
use crate::project::LoadedDocument;

/// 阶段 1 / 阶段 4 前的输出能力：表格与图片都还不支持，由校验期拦下（与 CLI 同一口径）。
const OUTPUT_CAPS: OutputCaps = OutputCaps {
    tables: false,
    images: false,
};

/// 大纲条目：节、层级、自动编号、标题文字、在 markdown 源文本里的字节跨度。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutlineItem {
    /// 所在节的下标（`Document.sections` 下标）。
    pub section: usize,
    /// 标题层级（H1 ~ H4）。
    pub level: HeadingLevel,
    /// 自动编号（无 error 时由 `dnx_doc::number` 写入；有 error 时为空串）。
    pub number: String,
    /// 标题文字（不含编号）。
    pub title: String,
    /// 在 markdown 源文本里的字节跨度。
    pub span: Span,
}

/// 标题层级序号：H1 → 1 … H4 → 4。
pub fn heading_depth(level: HeadingLevel) -> usize {
    match level {
        HeadingLevel::H1 => 1,
        HeadingLevel::H2 => 2,
        HeadingLevel::H3 => 3,
        HeadingLevel::H4 => 4,
    }
}

/// 当前光标所在的标题（返回大纲下标）：
/// 按光标的字节位置找“标题跨度起点不晚于光标”的最后一个标题；光标在第一个标题之前时返回 `None`。
pub fn current_outline_index(outline: &[OutlineItem], caret: usize) -> Option<usize> {
    outline.iter().rposition(|item| item.span.start <= caret)
}

/// 编辑草稿：缓冲区 + 修订号 + 解析 / 校验 / 编号缓存。
#[derive(Debug)]
pub struct DraftState {
    /// 正文缓冲区（编辑器直接读写）。
    pub buffer: String,
    /// 单调递增的修订号：缓冲区每次变化后由调用方 `touch()` 加一。
    pub revision: u64,
    /// 上次重算对应的修订号（`None` 表示尚未重算过）。
    computed_revision: Option<u64>,
    /// 最近一次解析成功得到的未编号文档。
    pub document: Option<Document>,
    /// 解析失败时的错误消息（成功时 `None`）。
    pub parse_error: Option<String>,
    /// 校验诊断；解析失败时只含那一条解析错误。
    pub diagnostics: Vec<Diagnostic>,
    /// 大纲（解析失败时为空）。
    pub outline: Vec<OutlineItem>,
    /// 真正执行过重算的次数（性能统计与测试用，不因未变化的重复调用增加）。
    pub compute_count: u64,
}

impl DraftState {
    /// 用初始正文构造草稿（尚未重算；首次调用 `recompute` 时计算）。
    pub fn new(buffer: String) -> Self {
        Self {
            buffer,
            revision: 1,
            computed_revision: None,
            document: None,
            parse_error: None,
            diagnostics: Vec::new(),
            outline: Vec::new(),
            compute_count: 0,
        }
    }

    /// 标记缓冲区已变化：修订号加一（下一帧 `recompute` 会重新计算）。
    pub fn touch(&mut self) {
        self.revision = self.revision.wrapping_add(1);
    }

    /// 整份替换缓冲区（打开公文 / 切换公文时使用，C-49 允许的两处整体替换之一）。
    pub fn replace_buffer(&mut self, body: String) {
        self.buffer = body;
        self.touch();
    }

    /// 强制下一次 `recompute` 重算一次（属性变化后用；与修订号无关）。
    pub fn invalidate(&mut self) {
        self.computed_revision = None;
    }

    /// 修订号变化时重算一次并缓存；未变化时立即返回 `false`（不解析、不校验）。
    pub fn recompute(&mut self, meta: &Meta, fonts: &FontSet, doc_dir: &Path) -> bool {
        if self.computed_revision == Some(self.revision) {
            return false;
        }
        self.compute_count = self.compute_count.wrapping_add(1);
        self.recompute_now(meta, fonts, doc_dir);
        self.computed_revision = Some(self.revision);
        true
    }

    fn recompute_now(&mut self, meta: &Meta, fonts: &FontSet, doc_dir: &Path) {
        self.diagnostics.clear();
        self.document = None;
        self.parse_error = None;
        self.outline.clear();

        let document = match parse(&self.buffer) {
            Ok(document) => document,
            Err(err) => {
                let reason = err.to_string();
                self.parse_error = Some(reason.clone());
                self.diagnostics.push(Diagnostic {
                    level: Level::Error,
                    span: None,
                    message: format!("正文解析失败：{reason}"),
                });
                return;
            }
        };

        let spec = Spec::standard();
        let diagnostics = validate(&document, meta, &spec, Some(fonts), doc_dir, OUTPUT_CAPS);
        let has_error = diagnostics
            .iter()
            .any(|diagnostic| diagnostic.level == Level::Error);

        // 没有 error 才克隆一份跑自动编号，供大纲显示（与 CLI `prepare` 同一口径）；
        // 有 error 时大纲仍列出全部标题，只是不带自动编号。
        if has_error {
            self.outline = extract_outline(&document);
            self.document = Some(document);
        } else {
            let mut numbered = document.clone();
            number(&mut numbered);
            self.outline = extract_outline(&numbered);
            self.document = Some(document);
        }
        self.diagnostics = diagnostics;
    }

    /// error 级诊断条数。
    pub fn error_count(&self) -> usize {
        self.diagnostics
            .iter()
            .filter(|d| d.level == Level::Error)
            .count()
    }

    /// warning 级诊断条数。
    pub fn warning_count(&self) -> usize {
        self.diagnostics
            .iter()
            .filter(|d| d.level == Level::Warning)
            .count()
    }

    /// 底部状态栏文字：`错误 N · 警告 M`，后接第一条诊断的消息；没有诊断时显示“无校验问题”。
    pub fn status_text(&self) -> String {
        if self.diagnostics.is_empty() {
            return "无校验问题".to_owned();
        }
        let first = &self.diagnostics[0].message;
        format!(
            "错误 {} · 警告 {} · {first}",
            self.error_count(),
            self.warning_count()
        )
    }
}

/// 按 `load_meta` 的逐字段合并规则，从项目级默认与文档级草稿算出当前生效属性。
///
/// 与 `load_meta` 的唯一差别是有效标题缺失或为空串时不报错而得到空串：属性抽屉允许作者
/// 把标题留空继续编辑（界面显示错误态，导出时才拒绝），缓存仍需按当前草稿校验其他字段。
pub fn effective_meta(project: &ProjectMeta, doc: &DocMeta) -> Meta {
    let pick = |doc_value: &Option<String>, project_value: &Option<String>| match doc_value {
        Some(value) => Some(value.clone()),
        None => project_value.clone(),
    };
    let optional = |value: Option<String>| value.filter(|text| !text.is_empty());
    Meta {
        doc_id: doc.doc_id.clone(),
        title: pick(&doc.title, &project.title).unwrap_or_default(),
        signature: optional(pick(&doc.signature, &project.signature)),
        date: optional(pick(&doc.date, &project.date)),
    }
}

fn extract_outline(document: &Document) -> Vec<OutlineItem> {
    let mut items = Vec::new();
    for (section_index, section) in document.sections.iter().enumerate() {
        for block in &section.blocks {
            if let Block::Heading {
                level,
                number,
                text,
                span,
            } = block
            {
                items.push(OutlineItem {
                    section: section_index,
                    level: *level,
                    number: number.clone(),
                    title: text.clone(),
                    span: *span,
                });
            }
        }
    }
    items
}

/// 当前打开的公文编辑会话：加载出的正文、属性、目录与草稿缓存，加上界面层回写的光标状态。
#[derive(Debug)]
pub struct EditorSession {
    /// 公文 `doc-id`。
    pub doc_id: String,
    /// 公文目录（校验资源路径与后续保存正文用，界面层不自己拼）。
    pub doc_dir: PathBuf,
    /// 所属项目的 `project.toml` 路径（属性保存后重新合并生效属性用）。
    pub project_toml: PathBuf,
    /// 合并后的属性（S4.5 属性保存后重新读取并强制重算一次）。
    pub meta: Meta,
    /// 文档级属性草稿（`属性.toml` 的原始键；`None` 表示该键不写、回落项目级，
    /// `Some("")` 表示显式空串、不回落）。
    pub doc_meta: DocMeta,
    /// 草稿缓存（缓冲区、修订号、诊断、大纲）。
    pub draft: DraftState,
    /// 最近一帧编辑器拿到的光标字节位置（用于大纲高亮当前标题）。
    pub caret: Option<usize>,
    /// 最近一帧编辑器拿到的选区字节范围（测试与后续步骤用）。
    pub selection: Option<Range<usize>>,
    /// 待下一帧在 textarea 构建后调用 `ui.replace_text` 下发的编程式替换
    /// （S4.4 快捷键与查找替换也走这条通道）。
    pub pending_replace: Option<(Range<usize>, String)>,
    /// 待下一帧在 textarea 构建后调用 `ui.select_text` 下发的跳转（大纲点击设置）。
    pub pending_jump: Option<Span>,
    /// 正文自动保存的防抖状态机（S4.4）。
    pub autosave: Debouncer,
    /// 文档级属性自动保存的防抖状态机（S4.5）。
    pub meta_autosave: Debouncer,
}

impl EditorSession {
    /// 由 `project::load` 的结果构造；正文整体赋给缓冲区（S4.3 §3.2）。
    pub fn new(document: LoadedDocument) -> Self {
        let draft = DraftState::new(document.body);
        Self {
            doc_id: document.doc_id,
            doc_dir: document.doc_dir,
            project_toml: document.project_toml,
            meta: document.meta,
            doc_meta: document.doc_meta,
            draft,
            caret: None,
            selection: None,
            pending_replace: None,
            pending_jump: None,
            autosave: Debouncer::new(),
            meta_autosave: Debouncer::new(),
        }
    }

    /// 按修订号缓存重算（供 `ui/editor.rs` 每帧调用；修订号未变时 O(1) 返回）。
    pub fn recompute(&mut self, fonts: &FontSet) -> bool {
        self.draft
            .recompute(&self.meta, fonts, &self.doc_dir)
    }

    /// 当前正文保存状态。
    pub fn save_state(&self) -> &SaveState {
        self.autosave.state()
    }

    /// 标记正文有改动：刷新防抖到点时刻（S4.4 §3.1）。
    pub fn mark_dirty(&mut self, now: Instant) {
        self.autosave.mark_dirty(now);
    }

    /// 防抖到点时刻（没有待保存时 `None`）。
    pub fn due(&self) -> Option<Instant> {
        self.autosave.due()
    }

    /// 到点则落盘（只写磁盘，不改缓冲区，C-49）。
    pub fn save_if_due(&mut self, now: Instant) -> Option<Result<(), SaveError>> {
        autosave::save_if_due(&self.doc_dir, &self.draft.buffer, &mut self.autosave, now)
    }

    /// 立即同步落盘（`flush()`）：未到期的防抖也取消并写盘；`Clean` 时不写。
    pub fn flush_body(&mut self) -> Result<bool, SaveError> {
        autosave::flush_body(&self.doc_dir, &self.draft.buffer, &mut self.autosave)
    }

    /// 文档级属性文件路径 `docs/<doc-id>/属性.toml`。
    pub fn doc_meta_path(&self) -> PathBuf {
        autosave::doc_meta_path(&self.doc_dir)
    }

    /// 文档级属性保存状态。
    pub fn meta_save_state(&self) -> &SaveState {
        self.meta_autosave.state()
    }

    /// 标记文档级属性有改动：刷新防抖到点时刻（S4.5 §3.2）。
    pub fn mark_meta_dirty(&mut self, now: Instant) {
        self.meta_autosave.mark_dirty(now);
    }

    /// 文档级属性防抖到点时刻（没有待保存时 `None`）。
    pub fn meta_due(&self) -> Option<Instant> {
        self.meta_autosave.due()
    }

    /// 到点则写 `属性.toml`（写前留 `.bak`）；成功后重新合并生效属性并强制重算一次校验。
    pub fn save_meta_if_due(&mut self, now: Instant) -> Option<Result<(), SaveError>> {
        let path = self.doc_meta_path();
        let outcome =
            autosave::save_doc_meta_if_due(&path, &self.doc_meta, &mut self.meta_autosave, now);
        if matches!(outcome, Some(Ok(()))) {
            self.reload_effective_meta();
        }
        outcome
    }

    /// 立即同步落盘文档级属性（`flush()`）：未到期的防抖也取消并写盘；`Clean` 时不写。
    /// 成功后重新合并生效属性并强制重算一次校验。
    pub fn flush_meta(&mut self) -> Result<bool, SaveError> {
        let path = self.doc_meta_path();
        let wrote = autosave::flush_doc_meta(&path, &self.doc_meta, &mut self.meta_autosave)?;
        if wrote {
            self.reload_effective_meta();
        }
        Ok(wrote)
    }

    /// 从磁盘重新读取项目级与文档级属性并合并成生效属性，同时清掉缓存标记强制重算一次。
    ///
    /// 正常路径走 `load_meta`（与加载公文同一口径）；作者把有效标题留空时 `load_meta`
    /// 会按核心管线报错，此时按同一逐字段合并规则，从磁盘项目级属性与当前文档级草稿
    /// 构造生效属性，使其他字段（如日期缺字）仍能照常校验（标题为空由属性页显示错误态，
    /// 导出时拒绝）。项目级默认保存后也调用本方法刷新当前公文的生效属性。
    pub fn reload_effective_meta(&mut self) {
        let attr_path = self.doc_meta_path();
        let meta = match load_meta(&self.project_toml, &attr_path) {
            Ok(meta) => meta,
            Err(_) => {
                let project = load_project_meta(&self.project_toml).unwrap_or_default();
                effective_meta(&project, &self.doc_meta)
            }
        };
        self.meta = meta;
        self.draft.invalidate();
    }

    /// 当前光标所在标题的大纲下标。
    pub fn current_heading_index(&self) -> Option<usize> {
        self.caret
            .and_then(|caret| current_outline_index(&self.draft.outline, caret))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::sync::OnceLock;
    use std::time::Instant;

    use dnx_doc::{
        DocMeta, ProjectMeta, load_doc_meta, load_meta, save_doc_meta, save_project_meta,
    };
    use dnx_font::{FontConfig, FontFaceIndices, LoadedFont, registered_names};

    use crate::attrs::{self, ProjectAttrs};
    use crate::autosave::{DEBOUNCE, SaveState};
    use crate::project::LoadedDocument;

    /// 按《测试与验收策略》§4 的字体测试环境契约动态挑系统 CJK 字体（不硬编码文件名），
    /// 并加载成 `FontSet`。找不到时明确 panic。
    fn test_fonts() -> &'static FontSet {
        static FONTS: OnceLock<FontSet> = OnceLock::new();
        FONTS.get_or_init(|| {
            let windir = std::env::var("WINDIR").unwrap_or_else(|_| r"C:\Windows".to_string());
            let dir = Path::new(&windir).join("Fonts");
            let registered = registered_names().expect("GDI 字体枚举应可用");
            let mut files: Vec<PathBuf> = std::fs::read_dir(&dir)
                .unwrap_or_else(|e| panic!("读不到系统字体目录 {}：{e}", dir.display()))
                .filter_map(|e| e.ok().map(|e| e.path()))
                .filter(|p| {
                    matches!(
                        p.extension()
                            .and_then(|s| s.to_str())
                            .map(str::to_ascii_lowercase)
                            .as_deref(),
                        Some("ttf" | "ttc" | "otf")
                    )
                })
                .collect();
            files.sort();
            for path in files {
                let Ok(font) = LoadedFont::open(&path) else {
                    continue;
                };
                if !"公文标题正文".chars().all(|c| font.covers(c)) {
                    continue;
                }
                let has_registered = font.family_names().iter().any(|candidate| {
                    registered
                        .iter()
                        .any(|name| name.eq_ignore_ascii_case(candidate))
                });
                if !has_registered {
                    continue;
                }
                let config = FontConfig {
                    xiao_biao_song: path.clone(),
                    fang_song: path.clone(),
                    hei_ti: path.clone(),
                    kai_ti: path.clone(),
                    song_ti: path.clone(),
                    ext_b: None,
                    face_indices: FontFaceIndices::default(),
                };
                if let Ok(set) = dnx_doc::load_fonts(&config) {
                    return set;
                }
            }
            panic!("系统字体目录中找不到覆盖中文且注册名匹配的字体（字体测试环境契约要求明确失败）");
        })
    }

    fn meta(title: &str) -> Meta {
        Meta {
            doc_id: "doc-test".to_owned(),
            title: title.to_owned(),
            signature: Some("某某市人民政府办公室".to_owned()),
            date: Some("2026年12月30日".to_owned()),
        }
    }

    fn doc_dir() -> PathBuf {
        std::env::temp_dir()
    }

    fn recompute_once(buffer: &str, meta: &Meta) -> DraftState {
        let mut draft = DraftState::new(buffer.to_owned());
        draft.recompute(meta, test_fonts(), &doc_dir());
        draft
    }

    #[test]
    fn recompute_skips_when_revision_unchanged_and_recomputes_after_touch() {
        let mut draft = DraftState::new("# 标题\n\n正文内容。\n".to_owned());
        let m = meta("测试标题");
        let fonts = test_fonts();
        let dir = doc_dir();

        assert!(draft.recompute(&m, fonts, &dir), "首次应重算");
        assert_eq!(draft.compute_count, 1);
        for _ in 0..99 {
            assert!(!draft.recompute(&m, fonts, &dir), "修订号未变不应重算");
        }
        assert_eq!(draft.compute_count, 1, "连续 100 次调用只应真正计算 1 次");

        draft.buffer.push_str("\n新增段落。\n");
        draft.touch();
        assert!(draft.recompute(&m, fonts, &dir), "修订号变化后应重算");
        assert_eq!(draft.compute_count, 2);
        assert_eq!(draft.outline.len(), 1);
    }

    #[test]
    fn heading_level_jump_reports_error_span_and_outline_still_lists_all_headings() {
        let markdown = "# 总体要求\n\n### 跳级标题\n\n正文段落。\n";
        let draft = recompute_once(markdown, &meta("测试标题"));

        let jump = draft
            .diagnostics
            .iter()
            .find(|d| d.level == Level::Error && d.message.contains("直接跳到"))
            .unwrap_or_else(|| panic!("应有跳级 error: {:?}", draft.diagnostics));
        let span = jump.span.expect("跳级诊断应带正文跨度");
        let text = &markdown[span.start..span.end];
        assert!(text.contains("跳级标题"), "跨度应落在跳级标题上: {text:?}");

        let titles: Vec<&str> = draft.outline.iter().map(|i| i.title.as_str()).collect();
        assert_eq!(titles, vec!["总体要求", "跳级标题"], "有 error 时大纲仍列出全部标题");
        assert!(draft.outline.iter().all(|i| i.number.is_empty()), "有 error 时不做自动编号");
    }

    #[test]
    fn handwritten_heading_number_reports_double_numbering_error() {
        let draft = recompute_once("# 一、手写编号\n\n正文。\n", &meta("测试标题"));
        let handwritten = draft
            .diagnostics
            .iter()
            .find(|d| d.message.contains("双重编号"))
            .unwrap_or_else(|| panic!("应报手写编号 error: {:?}", draft.diagnostics));
        assert_eq!(handwritten.level, Level::Error);
        assert!(handwritten.span.is_some());
    }

    #[test]
    fn parse_error_is_cached_outline_empty_and_recovers_after_fix() {
        // 五级标题是解析期不支持的构造
        let bad = "##### 五级标题\n\n正文。\n";
        let mut draft = DraftState::new(bad.to_owned());
        let m = meta("测试标题");
        let fonts = test_fonts();
        let dir = doc_dir();
        draft.recompute(&m, fonts, &dir);

        assert!(draft.parse_error.is_some(), "应缓存解析错误");
        assert!(draft.outline.is_empty(), "解析失败时大纲为空");
        assert_eq!(draft.diagnostics.len(), 1, "诊断区应只有这一条解析错误");
        assert_eq!(draft.diagnostics[0].level, Level::Error);
        assert!(draft.diagnostics[0].message.contains("正文解析失败"), "{:?}", draft.diagnostics[0]);
        assert!(draft.document.is_none());

        // 改掉五级标题后重算恢复正常
        draft.replace_buffer("# 一级标题\n\n正文。\n".to_owned());
        assert!(draft.recompute(&m, fonts, &dir));
        assert!(draft.parse_error.is_none());
        assert!(draft.document.is_some());
        assert_eq!(draft.outline.len(), 1);
        assert_eq!(draft.outline[0].title, "一级标题");
        assert!(!draft.outline[0].number.is_empty(), "恢复正常后应有自动编号");
    }

    #[test]
    fn meta_diagnostic_has_no_span_counts_in_status_but_does_not_produce_band() {
        let fonts = test_fonts();
        // 找一个测试字体不覆盖的字符（扩展 B 区常见；逐码点找保证不依赖具体字体）
        let missing = (0x20000u32..=0x2A6DFu32)
            .filter_map(char::from_u32)
            .find(|ch| !fonts.font(dnx_core::FontRole::XiaoBiaoSong).covers(*ch))
            .expect("测试字体应存在未覆盖的扩展 B 字符");
        let title = format!("测试缺字{missing}标题");
        let draft = recompute_once("# 一级标题\n\n正文。\n", &meta(&title));

        let meta_diag = draft
            .diagnostics
            .iter()
            .find(|d| d.message.starts_with("标题：") && d.message.contains("缺字"))
            .unwrap_or_else(|| panic!("应有标题缺字诊断: {:?}", draft.diagnostics));
        assert!(meta_diag.span.is_none(), "属性类诊断没有跨度: {meta_diag:?}");
        assert!(draft.error_count() >= 1);
        assert!(draft.status_text().starts_with(&format!("错误 {} · 警告 {}", draft.error_count(), draft.warning_count())));
        assert!(draft.status_text().contains("标题："), "状态栏后接第一条诊断消息: {}", draft.status_text());
    }

    #[test]
    fn outline_numbers_match_dnx_doc_number_and_restart_per_section() {
        let markdown = "# 总体要求\n\n## 工作目标\n\n### 具体任务\n\n正文。\n\n---\n\n# 附件\n\n## 附件内小节\n\n附件正文。\n";
        let draft = recompute_once(markdown, &meta("测试标题"));
        assert!(draft.error_count() == 0, "样本应无 error: {:?}", draft.diagnostics);

        // 用同一份 markdown 直接跑 parse + number 对照编号逐字一致
        let mut reference = parse(markdown).expect("样本应可解析");
        number(&mut reference);
        let expected: Vec<(String, String, Span)> = reference
            .sections
            .iter()
            .flat_map(|s| s.blocks.iter())
            .filter_map(|b| match b {
                Block::Heading {
                    number,
                    text,
                    span,
                    ..
                } => Some((number.clone(), text.clone(), *span)),
                _ => None,
            })
            .collect();

        let actual: Vec<(String, String, Span)> = draft
            .outline
            .iter()
            .map(|i| (i.number.clone(), i.title.clone(), i.span))
            .collect();
        assert_eq!(actual, expected, "大纲编号与 dnx_doc::number 结果逐字一致");

        // 分节后重新起算：附件节内 ## 应是 "（一）" 而不是继续正文节的 "（二）"
        let attachment_section = draft
            .outline
            .iter()
            .find(|i| i.title == "附件内小节")
            .unwrap();
        assert_eq!(attachment_section.number, expected[4].0);
        assert!(attachment_section.section == 1, "附件节小节序号应为 1");
        // 正文节第二节标题 "（一）工作目标"；附件节节标题 "附件1"
        assert!(expected.iter().any(|(n, t, _)| n == "附件1" && t == "附件"));
    }

    /// 属性自动保存测试用临时项目：`project.toml` 带项目默认标题与署名，
    /// 公文 `doc-test` 的 `属性.toml` 初始只有 `doc-id`（三项都缺键、全部回落项目级）。
    struct AttrWorkspace {
        dir: PathBuf,
        root: PathBuf,
        doc_dir: PathBuf,
        doc_id: String,
    }

    impl AttrWorkspace {
        fn new(tag: &str) -> Self {
            static SEQ: std::sync::atomic::AtomicU64 =
                std::sync::atomic::AtomicU64::new(0);
            let seq = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!(
                "dnx-attr-test-{}-{seq}-{tag}",
                std::process::id()
            ));
            let _ = std::fs::remove_dir_all(&dir);
            let root = dir.join("项目");
            let doc_id = "doc-test".to_owned();
            let doc_dir = root.join("docs").join(&doc_id);
            std::fs::create_dir_all(doc_dir.join("资源")).unwrap();
            save_project_meta(
                &root.join("project.toml"),
                &ProjectMeta {
                    name: Some("测试项目".to_owned()),
                    title: Some("项目默认标题".to_owned()),
                    signature: Some("默认署名".to_owned()),
                    date: None,
                },
            )
            .unwrap();
            std::fs::write(doc_dir.join("正文.md"), "初始正文").unwrap();
            save_doc_meta(
                &doc_dir.join("属性.toml"),
                &DocMeta {
                    doc_id: doc_id.clone(),
                    title: None,
                    signature: None,
                    date: None,
                },
            )
            .unwrap();
            Self {
                dir,
                root,
                doc_dir,
                doc_id,
            }
        }

        fn project_toml(&self) -> PathBuf {
            self.root.join("project.toml")
        }

        fn attr_path(&self) -> PathBuf {
            self.doc_dir.join("属性.toml")
        }

        fn attr_bak(&self) -> PathBuf {
            self.doc_dir.join("属性.toml.bak")
        }

        fn session(&self) -> EditorSession {
            let document = crate::project::load(&self.root, &self.doc_id).unwrap();
            EditorSession::new(document)
        }
    }

    impl Drop for AttrWorkspace {
        fn drop(&mut self) {
            std::fs::remove_dir_all(&self.dir).ok();
        }
    }

    #[test]
    fn attr_draft_writes_only_specified_keys_and_round_trips() {
        let ws = AttrWorkspace::new("keys");
        let mut session = ws.session();
        // 只勾选标题并填值；署名不勾选（缺键）。
        session.doc_meta.title = Some("文档标题".to_owned());
        session.mark_meta_dirty(Instant::now());
        assert!(matches!(
            session.save_meta_if_due(Instant::now() + DEBOUNCE),
            Some(Ok(()))
        ));

        let text = std::fs::read_to_string(ws.attr_path()).unwrap();
        assert!(text.contains("title = \"文档标题\""), "{text}");
        assert!(!text.contains("signature"), "未勾选的署名不应写出: {text}");
        assert!(!text.contains("date"), "{text}");
        assert_eq!(
            load_doc_meta(&ws.attr_path()).unwrap(),
            session.doc_meta,
            "读回的 DocMeta 与草稿一致"
        );
        assert_eq!(session.meta_save_state(), &SaveState::Clean);
        assert_eq!(session.meta.title, "文档标题");
        assert_eq!(
            session.meta.signature.as_deref(),
            Some("默认署名"),
            "未勾选署名仍回落项目级"
        );
    }

    #[test]
    fn attr_checked_but_empty_signature_writes_empty_and_does_not_fall_back() {
        let ws = AttrWorkspace::new("empty-signature");
        let mut session = ws.session();
        session.doc_meta.signature = Some(String::new());
        session.mark_meta_dirty(Instant::now());
        assert!(matches!(
            session.save_meta_if_due(Instant::now() + DEBOUNCE),
            Some(Ok(()))
        ));

        let text = std::fs::read_to_string(ws.attr_path()).unwrap();
        assert!(text.contains("signature = \"\""), "{text}");
        assert_eq!(
            load_doc_meta(&ws.attr_path()).unwrap().signature,
            Some(String::new()),
            "文件里是显式空串"
        );
        let merged = load_meta(&ws.project_toml(), &ws.attr_path()).unwrap();
        assert_eq!(merged.signature, None, "显式空串读回是未填，不回落项目级");
        assert_eq!(session.meta.signature, None, "保存后生效属性已重新合并");
    }

    #[test]
    fn attr_first_save_leaves_no_bak_and_second_keeps_first_as_bak() {
        let ws = AttrWorkspace::new("bak");
        // 模拟一个尚不存在属性文件的新公文目录：第一次保存直接创建文件，无 .bak 可留。
        std::fs::remove_file(ws.attr_path()).unwrap();
        let document = LoadedDocument {
            doc_id: ws.doc_id.clone(),
            doc_dir: ws.doc_dir.clone(),
            project_toml: ws.project_toml(),
            body: "初始正交".to_owned(),
            meta: Meta {
                doc_id: ws.doc_id.clone(),
                title: "初始标题".to_owned(),
                signature: Some("默认署名".to_owned()),
                date: None,
            },
            doc_meta: DocMeta {
                doc_id: ws.doc_id.clone(),
                title: Some("初始标题".to_owned()),
                signature: None,
                date: None,
            },
        };
        let mut session = EditorSession::new(document);
        session.doc_meta.title = Some("第一次保存".to_owned());
        session.mark_meta_dirty(Instant::now());
        assert!(matches!(
            session.save_meta_if_due(Instant::now() + DEBOUNCE),
            Some(Ok(()))
        ));
        assert!(!ws.attr_bak().exists(), "第一次保存不留 .bak");
        let first = std::fs::read_to_string(ws.attr_path()).unwrap();
        assert!(first.contains("title = \"第一次保存\""), "{first}");

        session.doc_meta.title = Some("第二次保存".to_owned());
        session.mark_meta_dirty(Instant::now());
        assert!(session.flush_meta().unwrap());
        assert_eq!(
            std::fs::read_to_string(ws.attr_bak()).unwrap(),
            first,
            "第二次保存后 .bak 是第一次的内容"
        );
        assert!(
            std::fs::read_to_string(ws.attr_path())
                .unwrap()
                .contains("第二次保存")
        );
    }

    #[test]
    fn project_default_save_updates_unchecked_doc_inheritance() {
        let ws = AttrWorkspace::new("project-default");
        let session = ws.session();
        assert_eq!(session.meta.signature.as_deref(), Some("默认署名"));

        let mut attrs =
            ProjectAttrs::new(&ws.root, load_project_meta(&ws.project_toml()).unwrap());
        attrs.signature = "新默认署名".to_owned();
        assert!(attrs.sync_draft(Instant::now()));
        assert!(matches!(
            attrs.save_if_due(Instant::now() + DEBOUNCE),
            Some(Ok(()))
        ));
        assert!(
            std::fs::read_to_string(ws.project_toml())
                .unwrap()
                .contains("signature = \"新默认署名\"")
        );
        let merged = load_meta(&ws.project_toml(), &ws.attr_path()).unwrap();
        assert_eq!(
            merged.signature.as_deref(),
            Some("新默认署名"),
            "未勾选署名的公文读到新的项目默认"
        );

        // 统一 flush 路径下当前会话的生效属性也随即更新，并强制下一次重算。
        let mut editor = Some(session);
        let mut project = Some(attrs);
        project.as_mut().unwrap().signature = "再改署名".to_owned();
        project
            .as_mut()
            .unwrap()
            .sync_draft(Instant::now());
        let outcome = attrs::flush_all(&mut editor, &mut project).unwrap();
        assert!(outcome.project_meta_saved);
        let mut session = editor.unwrap();
        assert_eq!(session.meta.signature.as_deref(), Some("再改署名"));
        assert!(session.recompute(test_fonts()), "属性保存后缓存应强制重算一次");
    }

    #[test]
    fn attr_save_failure_keeps_draft_and_records_failed_reason() {
        let ws = AttrWorkspace::new("failure");
        let mut session = ws.session();
        session.doc_meta.title = Some("保留的标题".to_owned());
        session.mark_meta_dirty(Instant::now());
        std::fs::remove_dir_all(&ws.doc_dir).unwrap();

        let err = match session.save_meta_if_due(Instant::now() + DEBOUNCE) {
            Some(Err(err)) => err,
            other => panic!("目录被删后属性保存应失败: {other:?}"),
        };
        assert!(err.to_string().contains("属性.toml"), "{err}");
        match session.meta_save_state() {
            SaveState::Failed { reason } => {
                assert!(reason.contains("属性.toml"), "{reason}");
                assert!(
                    reason.contains(&ws.doc_dir.display().to_string()),
                    "失败原因带路径: {reason}"
                );
            }
            other => panic!("状态应为 Failed，实际 {other:?}"),
        }
        assert_eq!(
            session.doc_meta.title.as_deref(),
            Some("保留的标题"),
            "保存失败后草稿不丢失"
        );
        assert_eq!(session.meta_autosave.save_count(), 0);
    }

    #[test]
    fn eight_page_sample_recompute_duration_is_recorded_against_50ms_budget() {
        // 约 5000 字、无表格无图片的正文（8 页 @ 22 行 × 约 28 字）
        let mut markdown = String::from("# 关于开展年度工作的通知\n\n");
        let paragraph = "各地区、各部门要认真贯彻执行本通知要求，结合本单位工作实际抓好贯彻落实，确保各项任务按期高质量完成。";
        let mut section = 1;
        while markdown.chars().count() < 5000 {
            markdown.push_str(&format!("## 第{section}部分工作要求\n\n"));
            for _ in 0..3 {
                markdown.push_str(paragraph);
                markdown.push('\n');
                markdown.push('\n');
            }
            section += 1;
        }
        let char_count = markdown.chars().count();
        assert!((5000..7000).contains(&char_count), "样本字数应约 5000：{char_count}");

        let m = meta("关于开展年度工作的通知");
        let fonts = test_fonts();
        let dir = doc_dir();

        // 预热一次（字体度量缓存等）
        let mut warm = DraftState::new(markdown.clone());
        warm.recompute(&m, fonts, &dir);

        let mut samples = Vec::new();
        for _ in 0..7 {
            let mut draft = DraftState::new(markdown.clone());
            let started = Instant::now();
            draft.recompute(&m, fonts, &dir);
            samples.push(started.elapsed().as_secs_f64() * 1000.0);
            assert!(draft.error_count() == 0, "样本不应有 error: {:?}", draft.diagnostics);
        }
        samples.sort_by(|a, b| a.partial_cmp(b).unwrap());
        let median_ms = samples[samples.len() / 2];
        println!(
            "8 页样本（{char_count} 字符）单次 recompute 中位耗时 {median_ms:.2} ms（样本 {:?} ms），预算 50 ms",
            samples.iter().map(|v| format!("{v:.2}")).collect::<Vec<_>>()
        );
        // 性能策略 §2：超标不自行优化，先记录、分析再决定；这里只在明显失控（> 预算 4 倍）时报警。
        assert!(
            median_ms < 200.0,
            "单次重算中位耗时 {median_ms:.2} ms 远超 50 ms 预算，需要记录并分析"
        );
    }
}
