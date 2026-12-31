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

/// 设置页一帧的交互结果。
#[derive(Debug, Default)]
pub struct SettingsOutcome {
    /// 切换主题请求。
    pub theme_changed: Option<ThemePreference>,
}

/// 渲染设置页（抽屉“设置”标签）：外观主题 + 项目分区（项目级默认四项）。
pub fn show_settings_page(
    ui: &mut Ui<'_>,
    theme_pref: ThemePreference,
    project_attrs: Option<&mut ProjectAttrs>,
    tokens: &Tokens,
) -> SettingsOutcome {
    let mut outcome = SettingsOutcome::default();
    ui.column()
        .w_fill()
        .gap(SPACE_3)
        .children(|ui| {
            ui.text("外观主题")
                .text_size(TEXT_SECTION)
                .text_color(tokens.text);
            let mut current = theme_pref;
            if ui
                .select(
                    &mut current,
                    &[
                        (ThemePreference::Light, "浅色"),
                        (ThemePreference::Dark, "深色"),
                    ],
                )
                .changed()
            {
                outcome.theme_changed = Some(current);
            }

            ui.text("项目")
                .text_size(TEXT_SECTION)
                .text_color(tokens.text);
            match project_attrs {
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
