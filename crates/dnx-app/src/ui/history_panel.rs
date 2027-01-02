//! 写作页右侧历史栏与历史悬浮面板（S5.6 §3.2 §3.3）。
//!
//! 只做显示与收集操作请求：提交列表来自 `HistorySnapshot`，选中提交、diff、标签输入、
//! 提示消息与 `HistoryRequest` 队列在 `inspector::HistoryUi`；全文读取与写操作都由顶层
//! `DnxApp` 经 [`crate::history`] 执行；本模块不碰 `.dnx/`，不每帧读对象库。
//! 旧历史抽屉页已删除，历史 UI 只有这一处。

use cpui::{IconName, Style, Ui};
use dnx_doc::format_utc_timestamp;
use dnx_vcs::{CommitRecord, ObjectId};

use crate::history::{
    HistoryRequest, HistorySnapshot, asset_change_text, body_line_display, field_name, value_text,
};

use super::inspector::{DELETE_TAG_CONFIRM_KEY, HistoryUi, ROLLBACK_CONFIRM_KEY};
use super::theme::{
    BORDER_WIDTH, CONTROL_HEIGHT, HISTORY_PANEL_HEIGHT, HISTORY_PANEL_WIDTH, HISTORY_ROW_HEIGHT,
    HISTORY_SIDEBAR_WIDTH, RADIUS_MD, RADIUS_SM, SPACE_1, SPACE_2, SPACE_3, SPACE_4, TEXT_BODY,
    TEXT_CAPTION, TEXT_META, TEXT_SECTION, Tokens, UiFonts,
};

/// 面板左侧提交列表宽度。
const PANEL_LIST_WIDTH: f32 = 240.0;
/// 标签列表滚动区最大高度。
const TAG_LIST_MAX_HEIGHT: f32 = 88.0;
/// 单行标签条目高度。
const TAG_ROW_HEIGHT: f32 = 28.0;

/// 历史面板右侧详情页：差异（默认）或全文。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum HistoryPanelTab {
    /// 与父提交的差异。
    #[default]
    Diff,
    /// 选中提交的历史正文 markdown 原文。
    Full,
}

/// 历史栏一帧的交互结果。
#[derive(Debug, Default)]
pub struct HistorySidebarOutcome {
    /// 点了栏头收起按钮。
    pub collapse_clicked: bool,
}

/// 历史面板一帧的交互结果。
#[derive(Debug, Default)]
pub struct HistoryPanelOutcome {
    /// 点了面板右上角关闭按钮。
    pub close_clicked: bool,
}

/// 渲染历史面板所需的全部可变状态。
pub struct HistoryPanelArgs<'a> {
    /// 历史界面状态（选中提交、diff、标签输入、消息与请求队列）。
    pub state: &'a mut HistoryUi,
    /// 历史列表快照（提交与标签）。
    pub snapshot: &'a HistorySnapshot,
    /// 当前公文的 `doc-id`。
    pub doc_id: &'a str,
    /// 工作区与最新提交不同（有未提交改动）：回滚前需要确认。
    pub workspace_dirty: bool,
    /// 当前详情页（差异 / 全文）。
    pub tab: &'a mut HistoryPanelTab,
    /// 选中提交的历史正文全文（尚未加载为 `None`）。
    pub full_text: Option<&'a str>,
    /// 选中提交的历史正文读取失败原因。
    pub full_text_error: Option<&'a str>,
}

fn short_id(id: ObjectId) -> String {
    id.to_hex()[..8].to_owned()
}

/// 提交说明首行；空说明显示“未填写说明”。
fn message_or_placeholder(message: &str) -> &str {
    let first_line = message.lines().next().unwrap_or("").trim();
    if first_line.is_empty() {
        "未填写说明"
    } else {
        first_line
    }
}

/// 一条只读提交行（历史栏与面板左侧列表共用）：时间、说明、标签；点击选中该提交。
fn history_row(
    ui: &mut Ui<'_>,
    state: &mut HistoryUi,
    snapshot: &HistorySnapshot,
    record: &CommitRecord,
    selected: bool,
    tokens: &Tokens,
) {
    // 未选中用 `surface`（与 theme::list_row_style 一致），避免与侧栏 `surface_alt` 底色相近而削弱选中高亮。
    let bg = if selected {
        tokens.selected_bg
    } else {
        tokens.surface
    };
    let time = format_utc_timestamp(record.commit.timestamp);
    let message = message_or_placeholder(&record.commit.message);
    let tags: Vec<String> = snapshot
        .tags_of(record.id)
        .into_iter()
        .map(str::to_owned)
        .collect();
    let style = Style::column()
        .w_fill()
        .h(HISTORY_ROW_HEIGHT)
        .px(SPACE_2)
        .py(SPACE_1)
        .gap(SPACE_1)
        .rounded(RADIUS_SM)
        .bg(bg);
    let (_, response) = ui.container(style).children_with_response(|ui| {
        ui.row().w_fill().gap(SPACE_1).items_center().children(|ui| {
            ui.text(time)
                .text_size(TEXT_CAPTION)
                .text_color(tokens.text_muted);
            for tag in &tags {
                ui.text(tag.as_str())
                    .text_size(TEXT_CAPTION)
                    .text_color(tokens.text_muted);
            }
            ui.spacer();
        });
        ui.row().w_fill().children(|ui| {
            ui.text(message)
                .text_size(TEXT_CAPTION)
                .text_color(tokens.text)
                .truncate();
        });
    });
    if response.clicked() {
        state.requests.push(HistoryRequest::Select(record.id));
    }
}

/// 差异视图：正文按行（`+ ` / `- ` 前缀与底色）、属性逐字段、资源逐路径。
fn show_diff_content(ui: &mut Ui<'_>, state: &HistoryUi, tokens: &Tokens) {
    if let Some(err) = &state.diff_error {
        ui.text(err.as_str())
            .text_size(TEXT_CAPTION)
            .text_color(tokens.error);
        return;
    }
    let Some(diff) = &state.diff else {
        ui.text("正在读取差异…")
            .text_size(TEXT_CAPTION)
            .text_color(tokens.text_muted);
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
            if ui.button("打标签").aria_label("打标签").clicked() {
                if state.selected.is_none() {
                    state.message = Some("先在列表里选中一条提交，再打标签".to_owned());
                } else {
                    let name = state.tag_input.trim().to_owned();
                    state.requests.push(HistoryRequest::CreateTag { name });
                }
            }
        });
    ui.scroll().w_fill().max_h(TAG_LIST_MAX_HEIGHT).children(|ui| {
        ui.column().w_fill().gap(SPACE_1).children(|ui| {
            for tag in &snapshot.tags {
                ui.row()
                    .w_fill()
                    .h(TAG_ROW_HEIGHT)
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
                        if ui
                            .button("删除")
                            .small()
                            .aria_label("删除")
                            .clicked()
                        {
                            state.pending_delete_tag = Some(tag.name.clone());
                            ui.open_dialog(DELETE_TAG_CONFIRM_KEY);
                        }
                    });
            }
        });
    });
}

/// 渲染右侧历史栏：只读提交列表 + 选中交互；不含详情、属性、设置或跨文档历史。
pub fn show_history_sidebar(
    ui: &mut Ui<'_>,
    state: &mut HistoryUi,
    snapshot: &HistorySnapshot,
    doc_id: Option<&str>,
    tokens: &Tokens,
    ui_fonts: UiFonts,
) -> HistorySidebarOutcome {
    let mut outcome = HistorySidebarOutcome::default();
    ui.column()
        .w(HISTORY_SIDEBAR_WIDTH)
        .h_fill()
        .p(SPACE_3)
        .gap(SPACE_2)
        .bg(tokens.surface_alt)
        .border(BORDER_WIDTH, tokens.border)
        .children(|ui| {
            ui.row()
                .w_fill()
                .items_center()
                .gap(SPACE_2)
                .children(|ui| {
                    ui.text("历史")
                        .text_size(TEXT_SECTION)
                        .text_color(tokens.text)
                        .font(ui_fonts.display);
                    ui.spacer();
                    if ui
                        .button("收起历史栏")
                        .icon(IconName::Close)
                        .icon_only()
                        .aria_label("收起历史栏")
                        .tooltip("收起")
                        .clicked()
                    {
                        outcome.collapse_clicked = true;
                    }
                });
            if let Some(doc_id) = doc_id {
                ui.text(format!("doc-id：{doc_id}"))
                    .text_size(TEXT_CAPTION)
                    .text_color(tokens.text_muted);
            }
            if let Some(err) = &snapshot.error {
                ui.text(format!("读取历史失败：{err}"))
                    .text_size(TEXT_CAPTION)
                    .text_color(tokens.error);
                return;
            }
            ui.text(format!("提交总数：{}", snapshot.commits.len()))
                .text_size(TEXT_CAPTION)
                .text_color(tokens.text_muted);
            if let Some(message) = &state.message {
                ui.text(message.as_str())
                    .text_size(TEXT_CAPTION)
                    .text_color(tokens.text_muted);
            }
            ui.scroll().w_fill().h_fill().children(|ui| {
                ui.column().w_fill().gap(SPACE_2).children(|ui| {
                    if snapshot.commits.is_empty() {
                        ui.text("还没有提交过")
                            .text_size(TEXT_CAPTION)
                            .text_color(tokens.text_muted);
                    } else {
                        for record in &snapshot.commits {
                            let selected = state.selected == Some(record.id);
                            history_row(ui, state, snapshot, record, selected, tokens);
                        }
                    }
                });
            });
        });
    outcome
}

/// 渲染历史悬浮面板（约 860×600）：左侧提交列表，右侧选中提交详情（差异/全文）与操作区。
pub fn show_history_panel(
    ui: &mut Ui<'_>,
    args: HistoryPanelArgs<'_>,
    tokens: &Tokens,
    ui_fonts: UiFonts,
) -> HistoryPanelOutcome {
    let HistoryPanelArgs {
        state,
        snapshot,
        doc_id,
        workspace_dirty,
        tab,
        full_text,
        full_text_error,
    } = args;
    let mut outcome = HistoryPanelOutcome::default();
    let panel_style = Style::column()
        .w_fill()
        .max_w(HISTORY_PANEL_WIDTH)
        .h_fill()
        .max_h(HISTORY_PANEL_HEIGHT)
        .p(SPACE_4)
        .gap(SPACE_3)
        .bg(tokens.surface)
        .border(BORDER_WIDTH, tokens.border)
        .rounded(RADIUS_MD);
    // 用带响应的容器包住整个面板：点面板内空白处归面板本身，不穿透到下层遮罩而误关面板。
    let ((), _panel_guard) = ui.container(panel_style).children_with_response(|ui| {
            ui.row()
                .w_fill()
                .items_center()
                .gap(SPACE_2)
                .children(|ui| {
                    ui.text("历史")
                        .text_size(TEXT_SECTION)
                        .text_color(tokens.text)
                        .font(ui_fonts.display);
                    ui.spacer();
                    if ui
                        .button("关闭历史面板")
                        .icon(IconName::Close)
                        .icon_only()
                        .aria_label("关闭历史面板")
                        .tooltip("关闭")
                        .clicked()
                    {
                        outcome.close_clicked = true;
                    }
                });

            ui.row().w_fill().h_fill().gap(SPACE_3).children(|ui| {
                // 左侧：当前公文的提交列表（与历史栏同一数据源）。
                ui.column()
                    .w(PANEL_LIST_WIDTH)
                    .h_fill()
                    .gap(SPACE_2)
                    .children(|ui| {
                        ui.text(format!("doc-id：{doc_id}"))
                            .text_size(TEXT_CAPTION)
                            .text_color(tokens.text_muted);
                        if let Some(err) = &snapshot.error {
                            ui.text(format!("读取历史失败：{err}"))
                                .text_size(TEXT_CAPTION)
                                .text_color(tokens.error);
                            return;
                        }
                        ui.text(format!("提交总数：{}", snapshot.commits.len()))
                            .text_size(TEXT_CAPTION)
                            .text_color(tokens.text_muted);
                        ui.scroll().w_fill().h_fill().children(|ui| {
                            ui.column().w_fill().gap(SPACE_2).children(|ui| {
                                if snapshot.commits.is_empty() {
                                    ui.text("还没有提交过")
                                        .text_size(TEXT_CAPTION)
                                        .text_color(tokens.text_muted);
                                } else {
                                    for record in &snapshot.commits {
                                        let selected = state.selected == Some(record.id);
                                        history_row(ui, state, snapshot, record, selected, tokens);
                                    }
                                }
                            });
                        });
                    });

                // 右侧：选中提交详情与操作区。
                ui.column()
                    .w_fill()
                    .h_fill()
                    .gap(SPACE_2)
                    .children(|ui| {
                        if let Some(err) = &snapshot.error {
                            ui.text(format!("读取历史失败：{err}"))
                                .text_size(TEXT_CAPTION)
                                .text_color(tokens.error);
                            return;
                        }
                        let Some(record) = snapshot
                            .commits
                            .iter()
                            .find(|record| Some(record.id) == state.selected)
                            .cloned()
                        else {
                            ui.text("先在左侧选择一条提交")
                                .text_size(TEXT_META)
                                .text_color(tokens.text_muted);
                            return;
                        };
                        let tags: Vec<String> = snapshot
                            .tags_of(record.id)
                            .into_iter()
                            .map(str::to_owned)
                            .collect();
                        ui.text(format!(
                            "提交 {} · {}",
                            short_id(record.id),
                            format_utc_timestamp(record.commit.timestamp)
                        ))
                        .text_size(TEXT_META)
                        .text_color(tokens.text_muted);
                        ui.text(message_or_placeholder(&record.commit.message))
                            .text_size(TEXT_BODY)
                            .text_color(tokens.text)
                            .truncate();
                        if !tags.is_empty() {
                            ui.text(format!("标签：{}", tags.join("、")))
                                .text_size(TEXT_CAPTION)
                                .text_color(tokens.text_muted);
                        }
                        if let Some(message) = &state.message {
                            let color = if state.export_font_block.is_some() {
                                tokens.error
                            } else {
                                tokens.text_muted
                            };
                            ui.text(message.as_str())
                                .text_size(TEXT_CAPTION)
                                .text_color(color);
                        }

                        // 差异 / 全文切换。
                        ui.row().w_fill().gap(SPACE_2).children(|ui| {
                            let diff_btn = ui.button("差异").aria_label("差异");
                            let diff_btn = if *tab == HistoryPanelTab::Diff {
                                diff_btn.primary()
                            } else {
                                diff_btn
                            };
                            if diff_btn.clicked() {
                                *tab = HistoryPanelTab::Diff;
                            }
                            let full_btn = ui.button("全文").aria_label("全文");
                            let full_btn = if *tab == HistoryPanelTab::Full {
                                full_btn.primary()
                            } else {
                                full_btn
                            };
                            if full_btn.clicked() {
                                *tab = HistoryPanelTab::Full;
                                state.requests.push(HistoryRequest::LoadFullText);
                            }
                        });

                        ui.scroll().w_fill().h_fill().children(|ui| {
                            ui.column().w_fill().gap(SPACE_2).children(|ui| match *tab {
                                HistoryPanelTab::Diff => show_diff_content(ui, state, tokens),
                                HistoryPanelTab::Full => {
                                    if let Some(err) = full_text_error {
                                        ui.text(format!("读取历史全文失败：{err}"))
                                            .text_size(TEXT_CAPTION)
                                            .text_color(tokens.error);
                                    } else if let Some(text) = full_text {
                                        ui.text(text)
                                            .text_size(TEXT_BODY)
                                            .text_color(tokens.text)
                                            .w_fill();
                                    } else {
                                        ui.text("正在读取全文…")
                                            .text_size(TEXT_CAPTION)
                                            .text_color(tokens.text_muted);
                                    }
                                }
                            });
                        });

                        if state.export_font_block.is_some() {
                            ui.row()
                                .w_fill()
                                .gap(SPACE_2)
                                .items_center()
                                .children(|ui| {
                                    ui.text("字体配置不可用，无法另存历史版本。")
                                        .text_size(TEXT_CAPTION)
                                        .text_color(tokens.error);
                                    if ui.button("去配置字体").small().clicked() {
                                        state.requests.push(HistoryRequest::OpenFontSettings);
                                    }
                                });
                        }

                        ui.row().w_fill().gap(SPACE_2).children(|ui| {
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
                                    state.requests.push(HistoryRequest::Rollback {
                                        commit: record.id,
                                        force: false,
                                    });
                                }
                            }
                            ui.spacer();
                        });

                        show_tag_section(ui, state, snapshot, tokens);
                        if ui
                            .button("清除历史…")
                            .danger()
                            .w_fill()
                            .aria_label("清除历史…")
                            .clicked()
                        {
                            // 第二次确认里的复选框每次询问、默认不勾选（C-61）。
                            state.purge_delete_workspace = false;
                            ui.open_dialog(super::inspector::PURGE_CONFIRM_KEY);
                        }
                    });
            });
        });
    outcome
}
