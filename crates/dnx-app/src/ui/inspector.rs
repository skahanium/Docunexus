//! 右侧抽屉的属性页、历史页与设置页（S4.5 §3.2 §3.3、S4.6 §3.2 §3.3 §3.5；
//! 《界面与交互规范》§5.2 §6.1 §6.2 §6.3）。
//!
//! - 属性页只编辑文档级三项：标题、署名、成文日期。每项一个“在本文档中指定”复选框 +
//!   文本输入框；不勾选时不写文档级键并显示继承自项目默认的值（或“未设置”），勾选时
//!   预填当前生效值。`doc-id` 只读显示在底部。
//! - 字段不完整不阻止保存：有效标题为空时输入框进入错误态（cpui `Field::error` 的
//!   danger 边框）并在下方显示“标题为空，导出时会被拒绝”，草稿照常防抖写盘。
//! - 设置页含外观主题与“项目”分区（项目名称、默认标题、默认署名、默认成文日期四个
//!   可留空输入框，留空即该键不写）。
//! - 历史页只做显示与收集操作请求：提交列表、选中提交的 diff、标签、回滚、彻底清除历史。
//!   读盘与写操作都由顶层 `DnxApp` 经 [`crate::history`] 执行；本页不碰 `.dnx/`。

use std::time::Instant;

use cpui::{Style, Ui};
use dnx_doc::{DocMeta, ProjectMeta, format_utc_timestamp};
use dnx_vcs::{CommitDiff, CommitRecord, ObjectId};

use crate::attrs::ProjectAttrs;
use crate::autosave::SaveState;
use crate::draft::EditorSession;
use crate::history::{
    HistoryRequest, HistorySnapshot, PendingOp, asset_change_text, body_line_display, field_name,
    value_text,
};
use crate::settings::ThemePreference;

use super::theme::{
    CONTROL_HEIGHT, RADIUS_SM, ROW_HEIGHT, SPACE_1, SPACE_2, SPACE_3, TEXT_BODY, TEXT_CAPTION,
    TEXT_META, TEXT_SECTION, Tokens,
};

/// 文档级三个可编辑属性字段。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Field {
    /// 标题。
    Title,
    /// 署名。
    Signature,
    /// 成文日期。
    Date,
}

impl Field {
    fn label(self) -> &'static str {
        match self {
            Self::Title => "标题",
            Self::Signature => "署名",
            Self::Date => "成文日期",
        }
    }

    fn project_value(self, project: &ProjectMeta) -> Option<&str> {
        match self {
            Self::Title => project.title.as_deref(),
            Self::Signature => project.signature.as_deref(),
            Self::Date => project.date.as_deref(),
        }
    }

    fn doc_slot(self, doc: &mut DocMeta) -> &mut Option<String> {
        match self {
            Self::Title => &mut doc.title,
            Self::Signature => &mut doc.signature,
            Self::Date => &mut doc.date,
        }
    }
}

/// 当前生效的标题：文档级有该键就用文档级的值（含显式空串），否则回落项目级默认。
pub fn effective_title(doc: &DocMeta, project: &ProjectMeta) -> String {
    match &doc.title {
        Some(value) => value.clone(),
        None => project.title.clone().unwrap_or_default(),
    }
}

/// 有效标题是否为空（**空串**）。
///
/// 口径与管线层 `dnx_doc::load_meta` 一致：它只拒绝空串标题，纯空白标题照常放行，
/// 所以界面也不对纯空白标题谎报“导出时会被拒绝”。
pub fn title_is_empty(doc: &DocMeta, project: &ProjectMeta) -> bool {
    effective_title(doc, project).is_empty()
}

/// 不勾选“在本文档中指定”时的说明文字：继承自项目默认的值，项目级也没有时为“未设置”。
fn inherited_caption(value: Option<&str>) -> String {
    match value.filter(|text| !text.is_empty()) {
        Some(value) => format!("继承自项目默认：{value}"),
        None => "未设置".to_owned(),
    }
}

/// 渲染一个属性字段行；返回本帧该字段草稿是否变化。
fn field_row(
    ui: &mut Ui<'_>,
    session: &mut EditorSession,
    field: Field,
    project: &ProjectMeta,
    tokens: &Tokens,
) -> bool {
    let inherited = field.project_value(project).unwrap_or_default().to_owned();
    let error = (field == Field::Title && title_is_empty(&session.doc_meta, project))
        .then_some("标题为空，导出时会被拒绝");
    let mut changed = false;

    ui.field(field.label())
        .when_some(error, |label, text| label.error(text))
        .children(|ui| {
            let slot = field.doc_slot(&mut session.doc_meta);
            let mut specified = slot.is_some();
            if ui.checkbox(&mut specified, "在本文档中指定").changed() {
                if specified {
                    // 从不勾选变为勾选：预填当前生效的值，避免作者一勾选就变成空串。
                    *slot = Some(inherited.clone());
                } else {
                    *slot = None;
                }
                changed = true;
            }
            if let Some(text) = slot.as_mut() {
                if ui
                    .text_input(text)
                    .aria_label(format!("{}（文档级）", field.label()))
                    .w_fill()
                    .h(CONTROL_HEIGHT)
                    .changed()
                {
                    changed = true;
                }
            } else {
                // 不勾选：输入框禁用且不显示文档级值；继承值在下方说明文字里。
                let mut shown = String::new();
                ui.text_input(&mut shown)
                    .aria_label(format!("{}（文档级）", field.label()))
                    .w_fill()
                    .h(CONTROL_HEIGHT)
                    .disabled(true);
            }
            if slot.is_none() {
                ui.text(inherited_caption(field.project_value(project)))
                    .text_size(TEXT_CAPTION)
                    .text_color(tokens.text_muted);
            }
        });
    changed
}

/// 渲染属性页（抽屉“属性”标签）。
pub fn show_meta_page(
    ui: &mut Ui<'_>,
    session: &mut EditorSession,
    project_meta: Option<&ProjectMeta>,
    tokens: &Tokens,
) {
    let project = project_meta.cloned().unwrap_or_default();
    ui.column()
        .w_fill()
        .gap(SPACE_3)
        .children(|ui| {
            if let SaveState::Failed { reason } = session.meta_save_state() {
                ui.text(format!("保存失败：{reason}"))
                    .text_size(TEXT_CAPTION)
                    .text_color(tokens.error);
            }
            let now = Instant::now();
            let mut changed = false;
            changed |= field_row(ui, session, Field::Title, &project, tokens);
            changed |= field_row(ui, session, Field::Signature, &project, tokens);
            changed |= field_row(ui, session, Field::Date, &project, tokens);
            if changed {
                session.mark_meta_dirty(now);
            }
            ui.text(format!("doc-id：{}", session.doc_meta.doc_id))
                .text_size(TEXT_CAPTION)
                .text_color(tokens.text_muted);
        });
}

/// 备份恢复确认对话框的 key（S4.9 §3.2）。
pub const BACKUP_RESTORE_CONFIRM_KEY: &str = "settings-backup-restore-confirm";
/// 导出属性备份保存文件对话框 key。
pub const BACKUP_EXPORT_SAVE_KEY: &str = "settings-backup-export-save";
/// 选择备份文件对话框 key。
pub const BACKUP_OPEN_FILE_KEY: &str = "settings-backup-open-file";

/// 设置页一帧的交互结果。
#[derive(Debug, Default)]
pub struct SettingsOutcome {
    /// 切换主题请求。
    pub theme_changed: Option<ThemePreference>,
    /// 字体表单保存并写盘成功（顶层需重新加载字体集并强制编辑器重算）。
    pub font_saved: bool,
    /// 点“重新检查”当前 `fonts.toml` 与字体文件状态。
    pub recheck_fonts_requested: bool,
    /// 点“导出备份”。
    pub export_backup_clicked: bool,
    /// 点“从备份恢复”。
    pub restore_backup_clicked: bool,
    /// 点模板分区的“管理模板库…”（切换到专门模板库子页）。
    pub open_templates_subpage_clicked: bool,
}

/// 设置页渲染参数（字体表单由顶层传入同一个 `FontSetupForm` 实例复用）。
pub struct SettingsPageArgs<'a> {
    /// 当前主题偏好。
    pub theme_pref: ThemePreference,
    /// 项目级默认四项草稿。
    pub project_attrs: Option<&'a mut ProjectAttrs>,
    /// 共享的 S4.1 字体配置表单。
    pub font_form: &'a mut super::font_gate::FontSetupForm,
    /// `fonts.toml` 路径。
    pub fonts_toml: &'a std::path::Path,
    /// 设置页顶部显示的字体当前验证状态文字。
    pub font_status: &'a str,
    /// 该验证状态是否通过。
    pub font_status_ok: bool,
    /// 主题写 `ui.toml` 失败时的提示（“主题选择未能保存…”）。
    pub theme_save_warning: Option<&'a str>,
    /// 最近一次备份导出 / 恢复成功提示。
    pub backup_message: Option<&'a str>,
    /// 最近一次备份导出 / 恢复失败原因。
    pub backup_error: Option<&'a str>,
    /// 是否已打开项目（属性备份操作可用前提）。
    pub has_project: bool,
    /// 当前自定义模板数量（模板分区摘要）。
    pub custom_template_count: usize,
}

/// 渲染设置抽屉常规子页：主题、项目、备份、模板、字体五个分区（S4.5 §3.3、S4.8 §6.3.1、S4.9 §3）。
///
/// 顺序保证既有 S4.1 / S4.5 测试在首屏可见且可点：顶部是字体当前验证状态（S4.9 §3.1），
/// 紧接“主题（外观主题）”与“项目”，再依次是“备份”“模板”“字体”。
pub fn show_settings_page(
    ui: &mut Ui<'_>,
    mut args: SettingsPageArgs<'_>,
    tokens: &Tokens,
) -> SettingsOutcome {
    let mut outcome = SettingsOutcome::default();
    ui.column()
        .w_fill()
        .gap(SPACE_3)
        .children(|ui| {
            // 顶部当前字体验证状态（字体文件运行期被删或替换后，重新检查会用 load_fonts 报出来）。
            ui.text(format!("字体验证状态：{}", args.font_status))
                .text_size(TEXT_CAPTION)
                .text_color(if args.font_status_ok {
                    tokens.text_muted
                } else {
                    tokens.error
                });
            if ui.button("重新检查字体").clicked()
            {
                outcome.recheck_fonts_requested = true;
            }

            // 1. 主题（S4.1 的“外观主题”下拉保留，兼容既有交互与测试）。
            ui.text("主题")
                .text_size(TEXT_SECTION)
                .text_color(tokens.text);
            let mut current = args.theme_pref;
            ui.field("外观主题").children(|ui| {
                if ui
                    .select(
                        &mut current,
                        &[
                            (ThemePreference::Light, "浅色"),
                            (ThemePreference::Dark, "深色"),
                        ],
                    )
                    .aria_label("外观主题")
                    .changed()
                {
                    outcome.theme_changed = Some(current);
                }
            });
            if let Some(warning) = args.theme_save_warning {
                ui.text(warning)
                    .text_size(TEXT_CAPTION)
                    .text_color(tokens.error);
            }

            // 2. 项目（S4.5 原有分区）。
            ui.text("项目")
                .text_size(TEXT_SECTION)
                .text_color(tokens.text);
            match args.project_attrs.as_deref_mut() {
                None => {
                    ui.text("尚未打开项目")
                        .text_size(TEXT_CAPTION)
                        .text_color(tokens.text_muted);
                }
                Some(attrs) => {
                    if let Some(reason) = &attrs.load_error {
                        ui.text(format!(
                            "项目级属性读取失败，为避免覆盖原文件未写盘：{reason}"
                        ))
                        .text_size(TEXT_CAPTION)
                        .text_color(tokens.error);
                    }
                    if let SaveState::Failed { reason } = attrs.save_state() {
                        ui.text(format!("保存失败：{reason}"))
                            .text_size(TEXT_CAPTION)
                            .text_color(tokens.error);
                    }
                    let now = Instant::now();
                    let mut changed = false;
                    let fields: [(&str, &mut String); 4] = [
                        ("项目名称", &mut attrs.name),
                        ("默认标题", &mut attrs.title),
                        ("默认署名", &mut attrs.signature),
                        ("默认成文日期", &mut attrs.date),
                    ];
                    for (label, value) in fields {
                        ui.field(label).children(|ui| {
                            if ui
                                .text_input(value)
                                .aria_label(label)
                                .w_fill()
                                .h(CONTROL_HEIGHT)
                                .changed()
                            {
                                changed = true;
                            }
                        });
                    }
                    if changed {
                        attrs.sync_draft(now);
                    }
                }
            }

            // 3. 备份（C-65 属性备份导出与恢复）。
            ui.text("备份")
                .text_size(TEXT_SECTION)
                .text_color(tokens.text);
            ui.text("导出与恢复项目属性及各公文属性，正文与历史不受影响（C-65）。")
                .text_size(TEXT_CAPTION)
                .text_color(tokens.text_muted);
            ui.row().w_fill().gap(SPACE_2).children(|ui| {
                if ui
                    .button("导出备份")
                    .disabled(!args.has_project)
                    .clicked()
                {
                    outcome.export_backup_clicked = true;
                }
                if ui
                    .button("从备份恢复")
                    .disabled(!args.has_project)
                    .clicked()
                {
                    outcome.restore_backup_clicked = true;
                }
            });
            if let Some(err) = args.backup_error {
                ui.text(err)
                    .text_size(TEXT_CAPTION)
                    .text_color(tokens.error);
            } else if let Some(msg) = args.backup_message {
                ui.text(msg)
                    .text_size(TEXT_CAPTION)
                    .text_color(tokens.success);
            }

            // 4. 模板（S4.8 的专门子页入口）。
            ui.text("模板")
                .text_size(TEXT_SECTION)
                .text_color(tokens.text);
            ui.text(format!(
                "全局导出模板库（当前 {} 个自定义模板）；模板库在专门子页中管理。",
                args.custom_template_count
            ))
            .text_size(TEXT_CAPTION)
            .text_color(tokens.text_muted);
            if ui.button("管理模板库…").clicked() {
                outcome.open_templates_subpage_clicked = true;
            }

            // 5. 字体（原样复用 S4.1 表单实例，按钮文字“保存”）。
            ui.text("字体")
                .text_size(TEXT_SECTION)
                .text_color(tokens.text);
            ui.text("与首次启动共用同一验证流程：全部通过才写 fonts.toml（C-62 / C-64）。")
                .text_size(TEXT_CAPTION)
                .text_color(tokens.text_muted);
            let mut font_saved = false;
            args.font_form.show_compact_form(
                ui,
                args.fonts_toml,
                tokens,
                "settings-font",
                "保存",
                &mut font_saved,
            );
            outcome.font_saved = font_saved;
        });
    outcome
}

// ---------------------------------------------------------------------------
// 历史页（S4.6 §3.2 §3.3 §3.5）
// ---------------------------------------------------------------------------

/// 提交说明对话框的 key。
pub const COMMIT_DIALOG_KEY: &str = "history-commit-dialog";
/// 回滚前的“工作区有未提交的改动”确认框 key。
pub const ROLLBACK_CONFIRM_KEY: &str = "history-rollback-confirm";
/// 删除标签确认框 key。
pub const DELETE_TAG_CONFIRM_KEY: &str = "history-delete-tag-confirm";
/// 彻底清除历史第一次确认框 key。
pub const PURGE_CONFIRM_KEY: &str = "history-purge-confirm";
/// 彻底清除历史第二次确认对话框 key（带“同时删除工作区”复选框）。
pub const PURGE_FINAL_KEY: &str = "history-purge-final";
/// 写锁被占用提示对话框 key。
pub const LOCK_DIALOG_KEY: &str = "history-lock-dialog";
/// “移除遗留的锁并重试”二次确认框 key。
pub const LOCK_REMOVE_CONFIRM_KEY: &str = "history-lock-remove-confirm";

/// 写锁提示：锁文件里的进程号与起始时间（读不出为 `None`）与被锁打断、待重做的操作。
#[derive(Debug, Clone)]
pub struct LockPrompt {
    /// 持有锁的进程号。
    pub pid: Option<u32>,
    /// 取得锁的起始时间（Unix 秒）。
    pub timestamp: Option<u64>,
    /// 移除锁之后要重做的操作。
    pub retry: PendingOp,
}

/// 历史抽屉的界面状态（纯界面状态；读盘与写操作都在顶层 `DnxApp`）。
#[derive(Debug, Default)]
pub struct HistoryUi {
    /// 提交说明（提交对话框里的多行输入框）。
    pub commit_message: String,
    /// 提交失败的原因（提交对话框内联显示，原样）。
    pub commit_error: Option<String>,
    /// 提交成功后请求关闭提交对话框（由顶层在下一帧 `close_dialog`）。
    pub commit_close: bool,
    /// 提交失败后请求重新打开提交对话框（由顶层在下一帧 `open_dialog`）。
    pub commit_reopen: bool,
    /// 当前选中的提交。
    pub selected: Option<ObjectId>,
    /// 选中提交的 diff（读取失败时为 `None`）。
    pub diff: Option<CommitDiff>,
    /// 读取 diff 失败的原因（原样）。
    pub diff_error: Option<String>,
    /// 标签名输入。
    pub tag_input: String,
    /// 最近一次历史操作的结果或错误（原样显示在历史页顶部）。
    pub message: Option<String>,
    /// 待确认回滚的目标提交。
    pub pending_rollback: Option<ObjectId>,
    /// 待确认删除的标签名。
    pub pending_delete_tag: Option<String>,
    /// 彻底清除历史第二次确认里的“同时删除工作区”复选框（每次询问、默认不勾选，C-61）。
    pub purge_delete_workspace: bool,
    /// 写锁被占用时的提示；`None` 表示没有。
    pub lock: Option<LockPrompt>,
    /// 本帧收集到的操作请求（由顶层在外壳渲染之后执行）。
    pub requests: Vec<HistoryRequest>,
}

/// 历史页一帧的渲染参数。
pub struct HistoryPageArgs<'a> {
    /// 历史页界面状态。
    pub state: &'a mut HistoryUi,
    /// 历史列表快照（提交与标签）。
    pub snapshot: &'a HistorySnapshot,
    /// 当前公文的 `doc-id`（未选中公文时为 `None`）。
    pub doc_id: Option<&'a str>,
    /// 工作区与最新提交不同（有未提交改动）：回滚前需要确认。
    pub workspace_dirty: bool,
    /// 提交按钮是否可用。
    pub commit_enabled: bool,
    /// 提交按钮不可用的原因（版本库读不出 / 损坏）。
    pub commit_blocked_reason: Option<&'a str>,
}

fn short_id(id: ObjectId) -> String {
    id.to_hex()[..8].to_owned()
}

/// 一条提交行：时间、说明（空说明显示“未填写说明”）、行尾的标签名与“回滚到此版本”。
fn commit_row(
    ui: &mut Ui<'_>,
    state: &mut HistoryUi,
    snapshot: &HistorySnapshot,
    record: &CommitRecord,
    workspace_dirty: bool,
    tokens: &Tokens,
) {
    let selected = state.selected == Some(record.id);
    let bg = if selected {
        tokens.selected_bg
    } else {
        tokens.surface_alt
    };
    let first_line = record.commit.message.lines().next().unwrap_or("").trim();
    let message = if first_line.is_empty() {
        "未填写说明"
    } else {
        first_line
    };
    let time = format_utc_timestamp(record.commit.timestamp);
    let tags: Vec<String> = snapshot
        .tags_of(record.id)
        .into_iter()
        .map(str::to_owned)
        .collect();
    let style = Style::row()
        .w_fill()
        .h(ROW_HEIGHT)
        .px(SPACE_2)
        .gap(SPACE_2)
        .rounded(RADIUS_SM)
        .bg(bg);
    let (_, response) = ui.container(style).items_center().children_with_response(|ui| {
        ui.text(time)
            .text_size(TEXT_CAPTION)
            .text_color(tokens.text_muted);
        ui.text(message)
            .text_size(TEXT_CAPTION)
            .text_color(tokens.text)
            .truncate();
        for tag in &tags {
            ui.text(tag.as_str())
                .text_size(TEXT_CAPTION)
                .text_color(tokens.text_muted);
        }
        ui.spacer();
        if ui.button("另存为 docx").small().clicked() {
            state.requests.push(HistoryRequest::ExportVersion {
                commit: record.id,
            });
        }
        if ui.button("回滚到此版本").small().clicked() {
            if workspace_dirty {
                state.pending_rollback = Some(record.id);
                ui.open_dialog(ROLLBACK_CONFIRM_KEY);
            } else {
                state
                    .requests
                    .push(HistoryRequest::Rollback {
                        commit: record.id,
                        force: false,
                    });
            }
        }
    });
    if response.clicked() {
        state.requests.push(HistoryRequest::Select(record.id));
    }
}

/// 选中提交的 diff 视图：正文按行（`+ ` / `- ` 前缀与底色）、属性逐字段、资源逐路径。
fn show_diff(ui: &mut Ui<'_>, state: &HistoryUi, tokens: &Tokens) {
    let Some(commit) = state.selected else {
        return;
    };
    ui.text(format!("选中提交：{}", short_id(commit)))
        .text_size(TEXT_META)
        .text_color(tokens.text);
    if let Some(err) = &state.diff_error {
        ui.text(err.as_str())
            .text_size(TEXT_CAPTION)
            .text_color(tokens.error);
        return;
    }
    let Some(diff) = &state.diff else {
        return;
    };

    let mut body_shown = false;
    for line in &diff.body {
        let Some((prefix, text, note)) = body_line_display(line) else {
            continue;
        };
        if !body_shown {
            ui.text("正文")
                .text_size(TEXT_META)
                .text_color(tokens.text_muted);
            body_shown = true;
        }
        let bg = if prefix.starts_with('+') {
            tokens.success_bg
        } else {
            tokens.error_bg
        };
        ui.row()
            .w_fill()
            .px(SPACE_2)
            .py(SPACE_1)
            .gap(SPACE_2)
            .bg(bg)
            .children(|ui| {
                ui.text(format!("{prefix}{text}"))
                    .text_size(TEXT_CAPTION)
                    .text_color(tokens.text);
                if let Some(note) = note {
                    ui.text(format!("（{note}）"))
                        .text_size(TEXT_CAPTION)
                        .text_color(tokens.text_muted);
                }
            });
    }

    if !diff.meta.is_empty() {
        ui.text("属性")
            .text_size(TEXT_META)
            .text_color(tokens.text_muted);
        for change in &diff.meta {
            ui.text(format!(
                "{}：{} → {}",
                field_name(change.field),
                value_text(&change.before),
                value_text(&change.after)
            ))
            .text_size(TEXT_CAPTION)
            .text_color(tokens.text);
        }
    }

    if !diff.assets.is_empty() {
        ui.text("资源")
            .text_size(TEXT_META)
            .text_color(tokens.text_muted);
        for change in &diff.assets {
            ui.text(asset_change_text(change))
                .text_size(TEXT_CAPTION)
                .text_color(tokens.text);
        }
    }

    if !body_shown && diff.meta.is_empty() && diff.assets.is_empty() {
        ui.text("没有变化")
            .text_size(TEXT_CAPTION)
            .text_color(tokens.text_muted);
    }
}

/// 标签区：输入框 + “打标签”（打在当前选中的提交上），以及每个标签旁的“删除”。
fn show_tag_section(
    ui: &mut Ui<'_>,
    state: &mut HistoryUi,
    snapshot: &HistorySnapshot,
    tokens: &Tokens,
) {
    ui.text("标签")
        .text_size(TEXT_META)
        .text_color(tokens.text);
    ui.row()
        .w_fill()
        .gap(SPACE_2)
        .items_center()
        .children(|ui| {
            ui.text_input(&mut state.tag_input)
                .aria_label("标签名")
                .w_fill()
                .h(CONTROL_HEIGHT);
            if ui.button("打标签").clicked() {
                if state.selected.is_none() {
                    state.message = Some("先在列表里选中一条提交，再打标签".to_owned());
                } else {
                    let name = state.tag_input.trim().to_owned();
                    state.requests.push(HistoryRequest::CreateTag { name });
                }
            }
        });
    for tag in &snapshot.tags {
        ui.row()
            .w_fill()
            .h(ROW_HEIGHT)
            .gap(SPACE_2)
            .items_center()
            .children(|ui| {
                ui.text(tag.name.as_str())
                    .text_size(TEXT_CAPTION)
                    .text_color(tokens.text);
                ui.text(format!("→ {}", short_id(tag.commit)))
                    .text_size(TEXT_CAPTION)
                    .text_color(tokens.text_muted);
                ui.spacer();
                if ui.button("删除").small().clicked() {
                    state.pending_delete_tag = Some(tag.name.clone());
                    ui.open_dialog(DELETE_TAG_CONFIRM_KEY);
                }
            });
    }
}

/// 渲染历史页（抽屉“历史”标签）。只读显示 + 收集操作请求。
pub fn show_history_page(ui: &mut Ui<'_>, args: HistoryPageArgs<'_>, tokens: &Tokens) {
    let HistoryPageArgs {
        state,
        snapshot,
        doc_id,
        workspace_dirty,
        commit_enabled,
        commit_blocked_reason,
    } = args;
    let Some(doc_id) = doc_id else {
        ui.text("尚未选中公文")
            .text_size(TEXT_META)
            .text_color(tokens.text_muted);
        return;
    };

    ui.column()
        .w_fill()
        .h_fill()
        .gap(SPACE_2)
        .children(|ui| {
            ui.text(format!("doc-id：{doc_id}"))
                .text_size(TEXT_CAPTION)
                .text_color(tokens.text_muted);
            ui.text(format!("提交总数：{}", snapshot.commits.len()))
                .text_size(TEXT_CAPTION)
                .text_color(tokens.text_muted);
            if let Some(reason) = commit_blocked_reason {
                ui.text(format!("提交不可用：{reason}"))
                    .text_size(TEXT_CAPTION)
                    .text_color(tokens.error);
            } else if commit_enabled {
                ui.text("有未提交的改动，可以用顶栏的“提交”保存一个版本。")
                    .text_size(TEXT_CAPTION)
                    .text_color(tokens.text_muted);
            }
            if let Some(err) = &snapshot.error {
                ui.text(format!("读取历史失败：{err}"))
                    .text_size(TEXT_CAPTION)
                    .text_color(tokens.error);
            }
            if let Some(message) = &state.message {
                ui.text(message.as_str())
                    .text_size(TEXT_CAPTION)
                    .text_color(tokens.text_muted);
            }

            ui.scroll().w_fill().h_fill().children(|ui| {
                ui.column()
                    .w_fill()
                    .gap(SPACE_2)
                    .children(|ui| {
                        if snapshot.commits.is_empty() {
                            ui.text("还没有提交过")
                                .text_size(TEXT_CAPTION)
                                .text_color(tokens.text_muted);
                        } else {
                            ui.text("提交时间按 UTC 显示")
                                .text_size(TEXT_CAPTION)
                                .text_color(tokens.text_muted);
                            for record in &snapshot.commits {
                                commit_row(ui, state, snapshot, record, workspace_dirty, tokens);
                            }
                        }
                        show_diff(ui, state, tokens);
                        show_tag_section(ui, state, snapshot, tokens);
                        if ui.button("彻底清除历史").danger().w_fill().clicked() {
                            // 第二次确认里的复选框每次询问、默认不勾选（C-61）。
                            state.purge_delete_workspace = false;
                            ui.open_dialog(PURGE_CONFIRM_KEY);
                        }
                    });
            });
        });
}

/// 历史相关对话框：提交说明、回滚确认、删除标签确认、彻底清除历史两次确认、写锁提示。
pub fn show_history_dialogs(ui: &mut Ui<'_>, state: &mut HistoryUi, tokens: &Tokens) {
    // 提交说明对话框（S4.6 §3.2）：说明可留空，“提交”是主按钮、“取消”是次按钮。
    ui.dialog(COMMIT_DIALOG_KEY).title("提交").children(|ui| {
        ui.text("提交说明（可留空）")
            .text_size(TEXT_BODY)
            .text_color(tokens.text);
        ui.textarea(&mut state.commit_message).w_fill().autofocus();
        if let Some(err) = &state.commit_error {
            ui.text(err.as_str())
                .text_size(TEXT_CAPTION)
                .text_color(tokens.error);
        }
        ui.row()
            .w_fill()
            .pt(SPACE_2)
            .gap(SPACE_2)
            .justify_end()
            .children(|ui| {
                if ui.button("取消").clicked() {
                    state.commit_error = None;
                    ui.close_dialog(COMMIT_DIALOG_KEY);
                }
                if ui.button("提交").primary().aria_label("确认提交").clicked() {
                    state.requests.push(HistoryRequest::Commit {
                        message: state.commit_message.clone(),
                    });
                }
            });
    });

    // 回滚确认：只有工作区有未提交改动时才出现（S4.6 §3.3）。
    if let Some(commit) = state.pending_rollback
        && ui.is_dialog_open(ROLLBACK_CONFIRM_KEY)
    {
        let confirmed = ui
            .alert_dialog(ROLLBACK_CONFIRM_KEY, "工作区有未提交的改动")
            .description("回滚会覆盖这些内容，且无法撤销。确认继续？")
            .confirm("回滚并覆盖")
            .cancel("取消")
            .danger()
            .confirmed();
        if confirmed {
            state.requests.push(HistoryRequest::Rollback {
                commit,
                force: true,
            });
        }
        if !ui.is_dialog_open(ROLLBACK_CONFIRM_KEY) {
            state.pending_rollback = None;
        }
    } else if state.pending_rollback.is_some() {
        state.pending_rollback = None;
    }

    // 删除标签确认：说明删标签后只有它引用的历史会在下一次清除历史或 GC 时被清掉。
    if let Some(name) = state.pending_delete_tag.clone()
        && ui.is_dialog_open(DELETE_TAG_CONFIRM_KEY)
    {
        let confirmed = ui
            .alert_dialog(DELETE_TAG_CONFIRM_KEY, format!("删除标签「{name}」？"))
            .description("删掉标签后，只有它引用的历史会在下一次清除历史或 GC 时被清掉。")
            .confirm("删除标签")
            .cancel("取消")
            .danger()
            .confirmed();
        if confirmed {
            state
                .requests
                .push(HistoryRequest::DeleteTag { name: name.clone() });
        }
        if !ui.is_dialog_open(DELETE_TAG_CONFIRM_KEY) {
            state.pending_delete_tag = None;
        }
    } else if state.pending_delete_tag.is_some() {
        state.pending_delete_tag = None;
    }

    // 彻底清除历史：第一次确认（说明不可恢复），第二次确认带“同时删除工作区”复选框。
    if ui.is_dialog_open(PURGE_CONFIRM_KEY) {
        let confirmed = ui
            .alert_dialog(PURGE_CONFIRM_KEY, "彻底清除这份公文的全部历史？")
            .description("将删除这份公文的全部历史版本与标签，不可恢复。")
            .confirm("继续")
            .cancel("取消")
            .danger()
            .confirmed();
        if confirmed {
            state.purge_delete_workspace = false;
            ui.open_dialog(PURGE_FINAL_KEY);
        }
    }
    ui.dialog(PURGE_FINAL_KEY)
        .title("再次确认清除历史")
        .children(|ui| {
            ui.text("这一步无法撤销：这份公文的历史版本与标签都会被删除。")
                .text_size(TEXT_BODY)
                .text_color(tokens.text);
            ui.checkbox(
                &mut state.purge_delete_workspace,
                "同时删除工作区里的当前公文目录（含正文、属性与资源）",
            );
            ui.row()
                .w_fill()
                .pt(SPACE_2)
                .gap(SPACE_2)
                .justify_end()
                .children(|ui| {
                    if ui.button("取消").clicked() {
                        ui.close_dialog(PURGE_FINAL_KEY);
                    }
                    if ui.button("确认清除").danger().clicked() {
                        state.requests.push(HistoryRequest::Purge {
                            delete_workspace: state.purge_delete_workspace,
                        });
                        ui.close_dialog(PURGE_FINAL_KEY);
                    }
                });
        });

    // 写锁提示（S4.6 §3.5）：原样显示进程号与起始时间；移除锁要再确认一次。
    if let Some(prompt) = state.lock.clone() {
        if !ui.is_dialog_open(LOCK_DIALOG_KEY) {
            ui.open_dialog(LOCK_DIALOG_KEY);
        }
        let pid = prompt
            .pid
            .map_or_else(|| "未知".to_owned(), |value| value.to_string());
        let timestamp = prompt
            .timestamp
            .map_or_else(|| "未知".to_owned(), |value| value.to_string());
        ui.dialog(LOCK_DIALOG_KEY)
            .title("版本库正被另一个写操作占用")
            .children(|ui| {
                ui.text(format!("锁文件 .dnx/lock 记录的进程号：{pid}"))
                    .text_size(TEXT_BODY)
                    .text_color(tokens.text);
                ui.text(format!("取得锁的起始 Unix 时间：{timestamp}"))
                    .text_size(TEXT_BODY)
                    .text_color(tokens.text);
                ui.text("库层不会自动删锁。确认没有其他 Docunexus 窗口正在写这个项目后，可以移除遗留的锁并重做刚才的操作。")
                    .text_size(TEXT_CAPTION)
                    .text_color(tokens.text_muted);
                ui.row()
                    .w_fill()
                    .pt(SPACE_2)
                    .gap(SPACE_2)
                    .justify_end()
                    .children(|ui| {
                        if ui.button("取消").clicked() {
                            state.lock = None;
                            ui.close_dialog(LOCK_DIALOG_KEY);
                        }
                        if ui.button("移除遗留的锁并重试").danger().clicked() {
                            ui.open_dialog(LOCK_REMOVE_CONFIRM_KEY);
                        }
                    });
            });
        if ui.is_dialog_open(LOCK_REMOVE_CONFIRM_KEY) {
            let confirmed = ui
                .alert_dialog(
                    LOCK_REMOVE_CONFIRM_KEY,
                    "确认没有其他 Docunexus 窗口正在写这个项目？",
                )
                .description("移除遗留的锁后，如果别的进程还在写这个项目，版本库可能损坏。")
                .confirm("移除锁并重试")
                .cancel("取消")
                .danger()
                .confirmed();
            if confirmed {
                state.requests.push(HistoryRequest::RemoveLockAndRetry);
            }
        }
        // Esc / 点击遮罩关闭锁提示等同“取消”：不再保留待重做的操作。
        if ui.dialog_dismissed(LOCK_DIALOG_KEY) {
            state.lock = None;
        }
    }
    // Esc / 点击遮罩关闭提交对话框：清掉上一次的失败原因。
    if ui.dialog_dismissed(COMMIT_DIALOG_KEY) {
        state.commit_error = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn doc(title: Option<&str>) -> DocMeta {
        DocMeta {
            doc_id: "doc-test".to_owned(),
            title: title.map(str::to_owned),
            signature: None,
            date: None,
        }
    }

    fn project(title: Option<&str>) -> ProjectMeta {
        ProjectMeta {
            title: title.map(str::to_owned),
            ..ProjectMeta::default()
        }
    }

    #[test]
    fn effective_title_prefers_doc_level_including_blank_and_falls_back_to_project() {
        assert_eq!(effective_title(&doc(Some("文档标题")), &project(Some("项目标题"))), "文档标题");
        assert_eq!(
            effective_title(&doc(Some("")), &project(Some("项目标题"))),
            "",
            "文档级显式空串不回落项目级"
        );
        assert_eq!(effective_title(&doc(None), &project(Some("项目标题"))), "项目标题");
        assert_eq!(effective_title(&doc(None), &project(None)), "");
    }

    #[test]
    fn title_is_empty_matches_pipeline_blank_only() {
        assert!(title_is_empty(&doc(Some("")), &project(Some("项目标题"))));
        assert!(title_is_empty(&doc(None), &project(None)));
        assert!(!title_is_empty(&doc(None), &project(Some("项目标题"))));
        assert!(
            !title_is_empty(&doc(Some("   ")), &project(None)),
            "纯空白标题管线层不拒绝，界面也不谎报导出被拒"
        );
    }

    #[test]
    fn inherited_caption_names_project_value_or_says_unset() {
        assert_eq!(inherited_caption(Some("某某办公室")), "继承自项目默认：某某办公室");
        assert_eq!(inherited_caption(Some("")), "未设置");
        assert_eq!(inherited_caption(None), "未设置");
    }
}

// 追加到 ui/inspector.rs 末尾的模板库子页与字段编辑器代码

// ---------------------------------------------------------------------------
// 模板库子页与字段编辑器（S4.8 §3.3 §3.4；《界面与交互规范》§6.3.1）
// ---------------------------------------------------------------------------

use dnx_core::Template;
use dnx_doc::BUILTIN_TEMPLATE_NAME;

use crate::export::{
    ALIGN_OPTIONS, TemplateChoice, TemplateForm, TemplateListItem, TemplateStatus, align_literal,
};

/// 模板库“名称输入”对话框 key（新建 / 另存为 / 重命名共用）。
pub const TEMPLATE_NAME_DIALOG_KEY: &str = "templates-name-dialog";
/// 模板库删除确认对话框 key。
pub const TEMPLATE_DELETE_DIALOG_KEY: &str = "templates-delete-confirm";

/// 名称输入对话框的模式。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NameDialogMode {
    /// 新建（先开编辑器，点保存才写盘）。
    New,
    /// 把当前表单另存为新名字（确认后立即写盘）。
    SaveAs,
    /// 重命名已有模板。
    Rename {
        /// 原模板名。
        old_name: String,
    },
}

/// 名称输入对话框状态。
#[derive(Debug, Clone)]
pub struct NameDialogState {
    /// 模式。
    pub mode: NameDialogMode,
    /// 输入的模板名。
    pub name: String,
    /// 上次提交失败的原因（保留对话框并显示）。
    pub error: Option<String>,
}

impl NameDialogState {
    fn title(&self) -> &'static str {
        match self.mode {
            NameDialogMode::New => "新建模板",
            NameDialogMode::SaveAs => "另存为模板",
            NameDialogMode::Rename { .. } => "重命名模板",
        }
    }
}

/// 模板子页一帧收集到的请求（由顶层 `DnxApp` 执行编排层操作）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TemplateRequest {
    /// 打开模板子页（触发一次列表刷新，不缓存）。
    OpenSubpage,
    /// 点“新建模板”。
    BeginNew,
    /// 点“另存为”（编辑器工具栏）。
    BeginSaveAs,
    /// 点某行的“重命名”。
    BeginRename {
        /// 原模板名。
        name: String,
    },
    /// 在名称对话框点确定。
    SubmitNameDialog,
    /// 点某行的“删除”（准备弹确认框）。
    BeginDelete {
        /// 待删模板名。
        name: String,
    },
    /// 删除确认框确认。
    ConfirmDelete {
        /// 待删模板名。
        name: String,
    },
    /// 设为默认。
    SetDefault {
        /// 目标模板。
        choice: TemplateChoice,
    },
    /// 编辑 / 编辑后保存某一行。
    EditItem {
        /// 模板名。
        name: String,
    },
    /// 点编辑器里的“保存”。
    SaveForm,
}

/// 模板子页的界面状态（只存显示与表单输入；读写盘由 `DnxApp` 调编排层）。
#[derive(Debug, Default)]
pub struct TemplatesUi {
    /// 当前列表（首项固定为内置默认模板）。
    pub items: Vec<TemplateListItem>,
    /// 当前 `ui.toml` 的 `default_template`（用于标“默认”）。
    pub default_template: Option<String>,
    /// 是否已在本次会话打开过子页（首次打开时请求刷新列表）。
    pub refreshed_once: bool,
    /// 当前打开的字段编辑器表单；`None` 表示未打开编辑器。
    pub form: Option<TemplateForm>,
    /// 正在编辑的目标模板名。
    pub form_target: Option<String>,
    /// 正在编辑的目标文件路径（已有文件）。
    pub form_target_path: Option<std::path::PathBuf>,
    /// 编辑器上方的提示（如“尚未写盘”或“原文件校验未通过”）。
    pub form_message: Option<String>,
    /// 最近一次保存失败的原因（逐条列出）。
    pub errors: Vec<String>,
    /// 列表操作的反馈消息。
    pub message: Option<String>,
    /// 名称输入对话框状态。
    pub name_dialog: Option<NameDialogState>,
    /// 下一帧请求打开名称对话框。
    pub open_name_dialog: bool,
    /// 待确认删除的模板名。
    pub delete_target: Option<String>,
    /// 下一帧请求打开删除确认框。
    pub open_delete_dialog: bool,
    /// 本帧收集到的请求。
    pub requests: Vec<TemplateRequest>,
}

impl TemplatesUi {
    /// 打开模板名称输入对话框（新建 / 另存为 / 重命名）。
    pub fn open_name_dialog(&mut self, mode: NameDialogMode, name: String) {
        self.name_dialog = Some(NameDialogState {
            mode,
            name,
            error: None,
        });
        self.open_name_dialog = true;
    }

    /// 关闭模板名称输入对话框并清空草稿。
    pub fn close_name_dialog(&mut self) {
        self.name_dialog = None;
        self.open_name_dialog = false;
    }

    /// 在名称对话框里显示失败原因并保持打开。
    pub fn set_name_dialog_error(&mut self, error: String) {
        if let Some(dialog) = self.name_dialog.as_mut() {
            dialog.error = Some(error);
        }
        self.open_name_dialog = true;
    }

    /// 关闭字段编辑器并清空表单与错误。
    pub fn close_form(&mut self) {
        self.form = None;
        self.form_target = None;
        self.form_target_path = None;
        self.form_message = None;
        self.errors.clear();
    }

    /// 从列表项载入编辑器；不合法的自定义模板载入默认取值并提示保存会覆盖原文件。
    pub fn start_edit_item(&mut self, item: &TemplateListItem, target_path: Option<std::path::PathBuf>) {
        let mut form = match &item.status {
            TemplateStatus::Available(template) => TemplateForm::from_template(template),
            _ => TemplateForm::from_template(&Template::default()),
        };
        form.target_name = Some(item.name.clone());
        form.target_path = target_path.clone();
        form.is_new = false;
        form.loaded_from_invalid = matches!(item.status, TemplateStatus::Invalid(_));
        self.form_message = if form.loaded_from_invalid {
            Some(format!(
                "「{}」原文件校验未通过。表单已按默认取值载入：修改后点“保存”，通过校验才会覆盖原文件。",
                item.name
            ))
        } else {
            None
        };
        self.errors.clear();
        self.form_target = Some(item.name.clone());
        self.form_target_path = target_path;
        self.form = Some(form);
    }
}

/// 数值字段的标签、表单取值与范围表键的对应表（§3.4 页面部分 + 各要素字号 + 页码数值）。
/// 顺序与公文版式规范 §11.1 键名表一致。
fn show_numeric_input(
    ui: &mut Ui<'_>,
    label: &str,
    key: &str,
    value: &mut String,
    tokens: &Tokens,
) {
    let range = dnx_doc::template_range(key).expect("白名单数值字段应在 TEMPLATE_RANGES 里");
    let default = dnx_doc::template_range_default(key).expect("范围表字段都有默认值");
    let default_text = if default.fract() == 0.0 {
        format!("{default:.0}")
    } else {
        format!("{default}")
    };
    let error = TemplateForm::field_range_error(key, value);
    let placeholder = format!("留空用默认（{default_text}）");
    ui.field(label)
        .when_some(error, |field, text| field.error(text))
        .children(|ui| {
            ui.text_input(value)
                .aria_label(label)
                .placeholder(placeholder)
                .w_fill()
                .h(CONTROL_HEIGHT);
        });
    ui.text(format!(
        "范围 {} ~ {} {} · 默认 {}",
        range.min, range.max, range.unit, default_text
    ))
    .text_size(TEXT_CAPTION)
    .text_color(tokens.text_muted);
}

fn show_align_select(
    ui: &mut Ui<'_>,
    label: &str,
    value: &mut Option<dnx_core::Align>,
    tokens: &Tokens,
) {
    let options: Vec<(Option<dnx_core::Align>, &str)> = ALIGN_OPTIONS
        .iter()
        .map(|opt| (*opt, align_literal(*opt)))
        .collect();
    ui.field(label).children(|ui| {
        ui.select(value, &options)
            .aria_label(label)
            .w_fill();
    });
    let _ = tokens;
}

fn show_font_input(ui: &mut Ui<'_>, label: &str, value: &mut String, tokens: &Tokens) {
    ui.field(label).children(|ui| {
        ui.text_input(value)
            .aria_label(label)
            .w_fill()
            .h(CONTROL_HEIGHT);
    });
    ui.text("须为已安装字体的注册显示名（留空则沿用全局字体配置）")
        .text_size(TEXT_CAPTION)
        .text_color(tokens.text_muted);
}

/// 字段编辑器：只渲染 §3.4 白名单控件（17 数值输入 + 6 文本输入 + 10 下拉 + 1 复选框）。
pub fn show_template_field_editor(ui: &mut Ui<'_>, state: &mut TemplatesUi, tokens: &Tokens) {
    let Some(form) = state.form.as_mut() else {
        return;
    };
    let target = state.form_target.clone().unwrap_or_default();
    let mut save_clicked = false;
    let mut save_as_clicked = false;
    let mut close_clicked = false;

    ui.column()
        .w_fill()
        .gap(SPACE_2)
        .pt(SPACE_2)
        .children(|ui| {
            ui.text(format!("编辑模板：{target}"))
                .text_size(TEXT_SECTION)
                .text_color(tokens.text);

            ui.row().w_fill().gap(SPACE_2).children(|ui| {
                if ui
                    .button("保存")
                    .primary()
                    .aria_label("保存模板字段")
                    .clicked()
                {
                    save_clicked = true;
                }
                if ui.button("另存为").aria_label("另存当前表单").clicked() {
                    save_as_clicked = true;
                }
                if ui.button("关闭编辑").clicked() {
                    close_clicked = true;
                }
            });

            ui.text("保存只写白名单字段，不保留原文件里的手写注释（D-09）")
                .text_size(TEXT_CAPTION)
                .text_color(tokens.text_muted);
            if let Some(note) = &state.form_message {
                ui.text(note.as_str())
                    .text_size(TEXT_CAPTION)
                    .text_color(tokens.text_muted);
            }
            for error in &state.errors {
                ui.text(error.as_str())
                    .text_size(TEXT_CAPTION)
                    .text_color(tokens.error);
            }

            // [page]
            ui.text("页面")
                .text_size(TEXT_SECTION)
                .text_color(tokens.text);
            show_numeric_input(ui, "上边距", "margin_top_mm", &mut form.margin_top_mm, tokens);
            show_numeric_input(ui, "下边距", "margin_bottom_mm", &mut form.margin_bottom_mm, tokens);
            show_numeric_input(ui, "左边距", "margin_left_mm", &mut form.margin_left_mm, tokens);
            show_numeric_input(ui, "右边距", "margin_right_mm", &mut form.margin_right_mm, tokens);
            show_numeric_input(ui, "页脚距", "footer_mm", &mut form.footer_mm, tokens);
            show_numeric_input(ui, "行距", "line_pt", &mut form.line_pt, tokens);

            // [fonts]
            ui.text("字体")
                .text_size(TEXT_SECTION)
                .text_color(tokens.text);
            show_font_input(ui, "小标宋字体", &mut form.font_xiao_biao_song, tokens);
            show_font_input(ui, "仿宋字体", &mut form.font_fang_song, tokens);
            show_font_input(ui, "黑体字体", &mut form.font_hei_ti, tokens);
            show_font_input(ui, "楷体字体", &mut form.font_kai_ti, tokens);
            show_font_input(ui, "宋体字体", &mut form.font_song_ti, tokens);

            // [styles.*]
            ui.text("各要素样式")
                .text_size(TEXT_SECTION)
                .text_color(tokens.text);
            show_numeric_input(ui, "标题字号", "styles.title.size_pt", &mut form.title_size_pt, tokens);
            show_align_select(ui, "标题对齐", &mut form.title_align, tokens);

            show_numeric_input(ui, "正文字号", "styles.body.size_pt", &mut form.body_size_pt, tokens);
            show_align_select(ui, "正文对齐", &mut form.body_align, tokens);
            show_numeric_input(
                ui,
                "正文首行缩进",
                "styles.body.indent_chars",
                &mut form.body_indent_chars,
                tokens,
            );

            show_numeric_input(ui, "一级标题字号", "styles.heading1.size_pt", &mut form.heading1_size_pt, tokens);
            show_align_select(ui, "一级标题对齐", &mut form.heading1_align, tokens);
            show_numeric_input(ui, "二级标题字号", "styles.heading2.size_pt", &mut form.heading2_size_pt, tokens);
            show_align_select(ui, "二级标题对齐", &mut form.heading2_align, tokens);
            show_numeric_input(ui, "三级标题字号", "styles.heading3.size_pt", &mut form.heading3_size_pt, tokens);
            show_align_select(ui, "三级标题对齐", &mut form.heading3_align, tokens);
            show_numeric_input(ui, "四级标题字号", "styles.heading4.size_pt", &mut form.heading4_size_pt, tokens);
            show_align_select(ui, "四级标题对齐", &mut form.heading4_align, tokens);

            show_numeric_input(ui, "署名字号", "styles.signature.size_pt", &mut form.signature_size_pt, tokens);
            show_align_select(ui, "署名对齐", &mut form.signature_align, tokens);
            show_numeric_input(ui, "成文日期字号", "styles.date.size_pt", &mut form.date_size_pt, tokens);
            show_align_select(ui, "成文日期对齐", &mut form.date_align, tokens);

            // [page_number]
            ui.text("页码")
                .text_size(TEXT_SECTION)
                .text_color(tokens.text);
            show_numeric_input(ui, "页码字号", "page_number.size_pt", &mut form.page_number_size_pt, tokens);
            show_align_select(ui, "页码奇数页对齐", &mut form.page_number_odd_align, tokens);
            show_align_select(ui, "页码偶数页对齐", &mut form.page_number_even_align, tokens);
            show_numeric_input(
                ui,
                "页码空一字",
                "page_number.inset_chars",
                &mut form.page_number_inset_chars,
                tokens,
            );
            ui.field("页码格式").children(|ui| {
                ui.text_input(&mut form.page_number_format)
                    .aria_label("页码格式")
                    .w_fill()
                    .h(CONTROL_HEIGHT);
            });
            ui.text("须含且只含一个 {n} 占位（留空用默认格式）")
                .text_size(TEXT_CAPTION)
                .text_color(tokens.text_muted);
            ui.checkbox(&mut form.page_number_restart_per_section, "分节重编页");
        });

    if save_clicked {
        state.requests.push(TemplateRequest::SaveForm);
    }
    if save_as_clicked {
        state.requests.push(TemplateRequest::BeginSaveAs);
    }
    if close_clicked {
        state.close_form();
    }
}

/// 设置抽屉里的“模板库”子页（列表 + 新建 / 重命名 / 删除 / 设为默认 / 字段编辑器）。
pub fn show_templates_page(ui: &mut Ui<'_>, state: &mut TemplatesUi, tokens: &Tokens) {
    if !state.refreshed_once {
        state.refreshed_once = true;
        state.requests.push(TemplateRequest::OpenSubpage);
    }

    ui.column()
        .w_fill()
        .gap(SPACE_2)
        .children(|ui| {
            ui.text("模板库")
                .text_size(TEXT_SECTION)
                .text_color(tokens.text);
            ui.row().w_fill().gap(SPACE_2).children(|ui| {
                if ui.button("新建模板").aria_label("新建模板按钮").clicked() {
                    state.requests.push(TemplateRequest::BeginNew);
                }
                if ui.button("刷新列表").aria_label("刷新模板列表").clicked() {
                    state.requests.push(TemplateRequest::OpenSubpage);
                }
            });

            if let Some(message) = &state.message {
                ui.text(message.as_str())
                    .text_size(TEXT_CAPTION)
                    .text_color(tokens.text_muted);
            }

            for item in &state.items {
                let is_default = if item.choice.is_builtin() {
                    state.default_template.is_none()
                        || state.default_template.as_deref() == Some(BUILTIN_TEMPLATE_NAME)
                } else {
                    state.default_template.as_deref() == Some(item.name.as_str())
                };
                let mut badges = String::new();
                if item.choice.is_builtin() {
                    badges.push_str("［内置默认］");
                }
                if is_default {
                    badges.push_str("［默认］");
                }
                if !item.is_valid() {
                    badges.push_str("［校验不通过］");
                }

                ui.column().w_fill().gap(SPACE_1).pt(SPACE_1).children(|ui| {
                    ui.text(format!("{}{}", item.name, badges))
                        .text_size(TEXT_BODY)
                        .text_color(tokens.text);

                    if let TemplateStatus::Invalid(errors) = &item.status {
                        for err in errors {
                            ui.text(err.to_string())
                                .text_size(TEXT_CAPTION)
                                .text_color(tokens.error);
                        }
                    }

                    ui.row().w_fill().gap(SPACE_1).children(|ui| {
                        if item.is_valid() {
                            let label = if is_default { "已是默认" } else { "设为默认" };
                            if ui
                                .button(label)
                                .disabled(is_default)
                                .aria_label(format!("设为默认:{}", item.name))
                                .clicked()
                            {
                                state.requests.push(TemplateRequest::SetDefault {
                                    choice: item.choice.clone(),
                                });
                            }
                        }
                        if !item.choice.is_builtin() {
                            let edit_label = if item.is_valid() { "编辑" } else { "编辑后保存" };
                            if ui
                                .button(edit_label)
                                .aria_label(format!("编辑:{}", item.name))
                                .clicked()
                            {
                                state.requests.push(TemplateRequest::EditItem {
                                    name: item.name.clone(),
                                });
                            }
                            if item.is_valid()
                                && ui
                                    .button("重命名")
                                    .aria_label(format!("重命名:{}", item.name))
                                    .clicked()
                            {
                                state.requests.push(TemplateRequest::BeginRename {
                                    name: item.name.clone(),
                                });
                            }
                            if ui
                                .button("删除")
                                .danger()
                                .aria_label(format!("删除:{}", item.name))
                                .clicked()
                            {
                                state.requests.push(TemplateRequest::BeginDelete {
                                    name: item.name.clone(),
                                });
                            }
                        }
                    });
                });
            }

            show_template_field_editor(ui, state, tokens);
        });
}

/// 模板库的名称对话框与删除确认框。
pub fn show_template_dialogs(ui: &mut Ui<'_>, state: &mut TemplatesUi, tokens: &Tokens) {
    if state.open_name_dialog {
        state.open_name_dialog = false;
        ui.open_dialog(TEMPLATE_NAME_DIALOG_KEY);
    } else if state.name_dialog.is_none() && ui.is_dialog_open(TEMPLATE_NAME_DIALOG_KEY) {
        ui.close_dialog(TEMPLATE_NAME_DIALOG_KEY);
    }
    let mut submit = false;
    let mut cancel = false;
    ui.dialog(TEMPLATE_NAME_DIALOG_KEY)
        .title(
            state
                .name_dialog
                .as_ref()
                .map(|d| d.title())
                .unwrap_or("模板名称"),
        )
        .children(|ui| {
            let Some(dialog) = state.name_dialog.as_mut() else {
                ui.text("对话框已关闭");
                return;
            };
            ui.field("模板名（不含 .toml 扩展名）").children(|ui| {
                ui.text_input(&mut dialog.name)
                    .aria_label("模板名称输入")
                    .w_fill()
                    .autofocus();
            });
            if let Some(err) = &dialog.error {
                ui.text(err.as_str())
                    .text_size(TEXT_CAPTION)
                    .text_color(tokens.error);
            }
            ui.row()
                .w_fill()
                .pt(SPACE_2)
                .gap(SPACE_2)
                .justify_end()
                .children(|ui| {
                    if ui.button("取消").aria_label("取消模板名").clicked() {
                        cancel = true;
                    }
                    let ok_label = match dialog.mode {
                        NameDialogMode::New => "开始编辑",
                        NameDialogMode::SaveAs => "另存",
                        NameDialogMode::Rename { .. } => "确认重命名",
                    };
                    if ui.button(ok_label).primary().aria_label("确认模板名称").clicked() {
                        submit = true;
                    }
                });
        });
    if submit {
        state.requests.push(TemplateRequest::SubmitNameDialog);
    }
    if cancel {
        state.close_name_dialog();
        ui.close_dialog(TEMPLATE_NAME_DIALOG_KEY);
    }

    if state.open_delete_dialog {
        state.open_delete_dialog = false;
        ui.open_dialog(TEMPLATE_DELETE_DIALOG_KEY);
    }
    if let Some(name) = state.delete_target.clone()
        && ui.is_dialog_open(TEMPLATE_DELETE_DIALOG_KEY)
    {
        let confirmed = ui
            .alert_dialog(TEMPLATE_DELETE_DIALOG_KEY, format!("删除模板「{name}」？"))
            .description("删除后无法恢复。若它是默认导出模板，默认设置会一并清除。")
            .confirm("确认删除")
            .cancel("取消")
            .danger()
            .confirmed();
        if confirmed {
            state.requests.push(TemplateRequest::ConfirmDelete { name: name.clone() });
        }
        if !ui.is_dialog_open(TEMPLATE_DELETE_DIALOG_KEY) {
            state.delete_target = None;
        }
    } else if state.delete_target.is_some() {
        state.delete_target = None;
    }
}
