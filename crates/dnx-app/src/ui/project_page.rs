//! 项目页（S5.4 §3.1 ~ §3.4）：完整项目头部、公文列表、新建公文对话框与项目设置对话框。
//!
//! 数据来自进入项目页 / 保存成功后缓存的 [`ProjectPageState`]（公文行、说明、标签），
//! 不在每帧渲染时扫盘；项目名来自 `workspace.name`（保存成功后更新，空名回退文件夹名）。
//! 项目设置对话框只绑定 [`ProjectAttrs`] 草稿；防抖保存、关闭前 flush、移除登记编排由
//! 顶层 [`super::DnxApp`] 负责。本页不出现历史入口、公文标签或版本数；左下角悬浮齿轮
//! 打开全局设置悬浮面板（S5.7 §3.1），项目属性编辑仍在“项目设置”对话框中。

use std::path::Path;
use std::time::Instant;

use cpui::{Align, Style, Ui};
use dnx_doc::load_project_meta;

use crate::attrs::{self, ProjectAttrs};
use crate::autosave::SaveState;
use crate::project::{self, DocumentEntry};

use super::home::error_banner;
use super::sidebar::UNTITLED_DOC_LABEL;
use super::theme::{
    BORDER_WIDTH, ButtonKind, CONTROL_HEIGHT, HOME_TOPNAV_HEIGHT, RADIUS_SM, SPACE_2, SPACE_3,
    SPACE_4, SPACE_5, SPACE_6, TEXT_BODY, TEXT_CAPTION, TEXT_DISPLAY, TEXT_SECTION, Tokens,
    UiFonts, button, chip, list_row_style,
};

/// 项目页“新建公文”对话框 key。
pub const NEW_DOC_DIALOG_KEY: &str = "project-page-new-doc";
/// 项目页“项目设置”对话框 key。
pub const SETTINGS_DIALOG_KEY: &str = "project-page-settings";

/// 项目页公文列表的一行（进入项目页 / 保存后读取一次并缓存）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DocRow {
    /// 可读公文：标题、生效成文日期（文档级覆盖或项目级默认）。
    Normal {
        /// 公文 `doc-id`。
        doc_id: String,
        /// 生效标题（可能为空串，显示时用占位文案）。
        title: String,
        /// 生效成文日期（缺失或空白为 None）。
        date: Option<String>,
    },
    /// 损坏条目：显示目录名与原因，不可打开；排在正常条目之后。
    Broken {
        /// `docs/` 下的条目名。
        dir_name: String,
        /// 打不开的原因。
        reason: String,
    },
}

/// 项目页的会话缓存（公文列表、项目头部说明与标签、两个对话框的表单状态）。
#[derive(Debug, Default)]
pub struct ProjectPageState {
    /// 当前项目的公文行（正常在前、损坏在后）。
    pub rows: Vec<DocRow>,
    /// 成功保存后的项目说明（空或纯空白为 None）。
    pub description: Option<String>,
    /// 成功保存后的项目标签（规范化后的首次写法）。
    pub tags: Vec<String>,
    /// “新建公文”对话框是否打开。
    pub new_doc_open: bool,
    /// 新建公文对话框里的标题输入。
    pub new_doc_title: String,
    /// 新建公文对话框里的内联错误。
    pub new_doc_error: Option<String>,
    /// “项目设置”对话框是否打开。
    pub settings_open: bool,
    /// 项目设置关闭 / 移除前 flush 失败时的提示（草稿仍保留在 `ProjectAttrs`）。
    pub settings_error: Option<String>,
}

impl ProjectPageState {
    /// 清空项目页缓存与对话框状态（打开 / 新建 / 移除项目后调用）。
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    /// 从磁盘重新读取公文列表与项目说明 / 标签（进入项目页、返回项目页、保存成功后调用）。
    ///
    /// 不重置对话框状态：项目设置保存成功时对话框保持打开。
    pub fn refresh_from_disk(&mut self, root: &Path) {
        self.rows = load_doc_rows(root);
        match load_project_meta(&root.join("project.toml")) {
            Ok(meta) => {
                self.description = meta.description.filter(|text| !text.trim().is_empty());
                self.tags = dnx_doc::normalize_project_tags(&meta.tags);
            }
            Err(_) => {
                self.description = None;
                self.tags.clear();
            }
        }
    }

    /// 可读公文数（损坏条目不计数，但仍在列表中展示）。
    pub fn readable_count(&self) -> usize {
        self.rows
            .iter()
            .filter(|row| matches!(row, DocRow::Normal { .. }))
            .count()
    }
}

/// 从磁盘读取当前项目的公文列表与生效成文日期（进入/返回项目页时调用一次）。
///
/// 沿用 [`project::list_documents`] 的条目与排序规则（正常按标题排序、损坏条目最后），
/// 再为正常条目读取 [`project::load_effective_meta`] 得到生效成文日期。
pub fn load_doc_rows(root: &Path) -> Vec<DocRow> {
    let project_toml = root.join("project.toml");
    project::list_documents(root)
        .into_iter()
        .map(|entry| match entry {
            DocumentEntry::Normal { doc_id, title } => {
                let attr = root.join("docs").join(&doc_id).join("属性.toml");
                let date = project::load_effective_meta(&project_toml, &attr)
                    .ok()
                    .and_then(|(meta, _)| meta.date)
                    .filter(|value| !value.trim().is_empty());
                DocRow::Normal {
                    doc_id,
                    title,
                    date,
                }
            }
            DocumentEntry::Broken { dir_name, reason } => DocRow::Broken { dir_name, reason },
        })
        .collect()
}

/// 渲染项目页所需的数据。
pub struct ProjectPageArgs<'a> {
    /// 项目显示名（项目名，缺省回退文件夹名）。
    pub project_name: &'a str,
    /// 项目页缓存与对话框状态。
    pub page: &'a mut ProjectPageState,
    /// 打开/登记/移除失败的提示。
    pub error: Option<&'a str>,
    /// 当前项目级属性草稿（项目设置对话框绑定；没有打开项目时为 None）。
    pub attrs: Option<&'a mut ProjectAttrs>,
    /// 设计令牌。
    pub tokens: &'a Tokens,
    /// 界面字体种类。
    pub ui_fonts: UiFonts,
    /// 当前字体状态问题（顶栏常驻提示，S5.8 §3.5）。
    pub font_issue: Option<&'a crate::fonts::FontIssue>,
    /// 是否已关闭首次字体引导横幅（S5.9 §3.4）。
    pub font_guide_dismissed: bool,
    /// 引导关闭标记写盘失败提示。
    pub font_guide_warning: Option<&'a str>,
}

/// 项目页一帧的交互结果（由顶层转交导航 / 编排方法）。
#[derive(Debug, Default)]
pub struct ProjectPageOutcome {
    /// 点击“返回项目库”。
    pub back_clicked: bool,
    /// 点击某份可读公文（进入现有写作页）。
    pub open_doc: Option<String>,
    /// 点击“新建公文”（顶部或空态）：打开新建对话框。
    pub new_doc_clicked: bool,
    /// 新建公文对话框点“新建”：顶层创建公文。
    pub submit_new_doc: bool,
    /// 点击“项目设置”：打开项目设置对话框。
    pub settings_clicked: bool,
    /// 项目设置对话框点“关闭”：顶层 flush 后决定是否关闭。
    pub close_settings_clicked: bool,
    /// 项目设置对话框被 Esc / 遮罩关闭：顶层 flush 失败时重新打开。
    pub settings_dismissed: bool,
    /// 项目设置对话框点“从项目库移除”：顶层 flush 后打开共用确认框。
    pub remove_clicked: bool,
    /// 左下角悬浮齿轮被点击（顶层打开全局设置悬浮面板，与“项目设置”区分）。
    pub global_settings_clicked: bool,
    /// 顶栏常驻字体提示被点击（顶层打开设置 → 字体，S5.8 §3.5）。
    pub font_settings_clicked: bool,
    /// 首次引导横幅“去配置字体”被点击（打开设置 → 字体且不置关闭标记，S5.9 §3.4）。
    pub font_guide_settings_clicked: bool,
    /// 首次引导横幅“稍后”被点击（写 `font_guide_dismissed = true`）。
    pub font_guide_dismissed_clicked: bool,
}

/// 渲染项目页：顶部返回项目库 / 项目名 / 新建公文 / 项目设置，头部说明、标签、文档数，
/// 公文列表或空态，以及新建公文与项目设置对话框。
pub fn show_project_page(ui: &mut Ui<'_>, args: ProjectPageArgs<'_>) -> ProjectPageOutcome {
    let ProjectPageArgs {
        project_name,
        page,
        error,
        mut attrs,
        tokens,
        ui_fonts,
        font_issue,
        font_guide_dismissed,
        font_guide_warning,
    } = args;
    let ProjectPageState {
        rows,
        description,
        tags,
        new_doc_open,
        new_doc_title,
        new_doc_error,
        settings_open,
        settings_error,
    } = page;
    let mut outcome = ProjectPageOutcome::default();
    let readable_count = rows
        .iter()
        .filter(|row| matches!(row, DocRow::Normal { .. }))
        .count();

    ui.column()
        .w_fill()
        .h_fill()
        .bg(tokens.bg_window)
        .children(|ui| {
            // 顶部导航 56：返回项目库 + 项目名 + 右侧“新建公文”“项目设置”
            ui.column()
                .w_fill()
                .children(|ui| {
                    ui.row()
                        .w_fill()
                        .h(HOME_TOPNAV_HEIGHT)
                        .px(SPACE_5)
                        .gap(SPACE_4)
                        .items_center()
                        .bg(tokens.surface)
                        .children(|ui| {
                            if button(ui, "返回项目库", ButtonKind::Secondary).clicked() {
                                outcome.back_clicked = true;
                            }
                            ui.text(project_name)
                                .text_size(TEXT_SECTION)
                                .text_color(tokens.text)
                                .font(ui_fonts.display)
                                .truncate();
                            ui.spacer();
                            if super::font_form::font_issue_badge(ui, font_issue) {
                                outcome.font_settings_clicked = true;
                            }
                            if button(ui, "新建公文", ButtonKind::Primary).clicked() {
                                outcome.new_doc_clicked = true;
                            }
                            if button(ui, "项目设置", ButtonKind::Secondary).clicked() {
                                outcome.settings_clicked = true;
                            }
                        });
                    ui.container(Style::row().w_fill().h(BORDER_WIDTH).bg(tokens.border));
                });

            // 首次字体引导横幅（S5.9 §3.4）：顶栏下方、正文上方；不是模态、不遮挡内容。
            match super::font_guide::show_font_guide_banner(
                ui,
                super::font_guide::FontGuideArgs {
                    issue: font_issue,
                    dismissed: font_guide_dismissed,
                    warning: font_guide_warning,
                },
                tokens,
                ui_fonts,
            ) {
                super::font_guide::FontGuideAction::OpenFontSettings => {
                    outcome.font_guide_settings_clicked = true;
                }
                super::font_guide::FontGuideAction::Dismiss => {
                    outcome.font_guide_dismissed_clicked = true;
                }
                super::font_guide::FontGuideAction::None => {}
            }

            // 正文
            ui.scroll().w_fill().h_fill().children(|ui| {
                ui.column()
                    .w_fill()
                    .px(SPACE_6)
                    .pt(SPACE_5)
                    .pb(SPACE_6)
                    .gap(SPACE_4)
                    .children(|ui| {
                        ui.text(project_name)
                            .text_size(TEXT_DISPLAY)
                            .text_color(tokens.text)
                            .font(ui_fonts.display)
                            .truncate();
                        if let Some(text) = description.as_deref()
                            && !text.trim().is_empty()
                        {
                            ui.text(text)
                                .w_fill()
                                .text_size(TEXT_BODY)
                                .text_color(tokens.text_muted);
                        }
                        if !tags.is_empty() {
                            ui.row()
                                .w_fill()
                                .gap(SPACE_2)
                                .items_center()
                                .children(|ui| {
                                    for tag in tags.iter() {
                                        chip(ui, tag.as_str(), tokens);
                                    }
                                });
                        }
                        ui.text(format!("文档数：{readable_count}"))
                            .text_size(TEXT_CAPTION)
                            .text_color(tokens.text_muted);
                        if let Some(message) = error {
                            error_banner(ui, message, tokens);
                        }
                        if rows.is_empty() {
                            ui.column()
                                .w_fill()
                                .pt(SPACE_6)
                                .gap(SPACE_2)
                                .items_center()
                                .children(|ui| {
                                    ui.text("这个项目还没有公文")
                                        .text_size(TEXT_SECTION)
                                        .text_color(tokens.text_muted)
                                        .text_align(Align::Center);
                                    ui.text("创建公文后，这里会列出每份公文的标题与成文日期。")
                                        .text_size(TEXT_CAPTION)
                                        .text_color(tokens.text_muted)
                                        .text_align(Align::Center);
                                    ui.row().pt(SPACE_2).children(|ui| {
                                        if button(ui, "新建公文", ButtonKind::Primary).clicked() {
                                            outcome.new_doc_clicked = true;
                                        }
                                    });
                                });
                        } else {
                            ui.column().w_fill().children(|ui| {
                                for row in rows.iter() {
                                    match row {
                                        DocRow::Normal { doc_id, title, date } => {
                                            let empty = title.trim().is_empty();
                                            let label = if empty {
                                                UNTITLED_DOC_LABEL
                                            } else {
                                                title.as_str()
                                            };
                                            let date_text = match date.as_deref() {
                                                Some(value) => format!("成文日期：{value}"),
                                                None => "成文日期：—".to_owned(),
                                            };
                                            let (_, response) = ui
                                                .container(list_row_style(tokens, false))
                                                .children_with_response(|ui| {
                                                    ui.text(label)
                                                        .text_size(TEXT_BODY)
                                                        .text_color(if empty {
                                                            tokens.text_muted
                                                        } else {
                                                            tokens.text
                                                        })
                                                        .truncate();
                                                    ui.spacer();
                                                    ui.text(date_text.as_str())
                                                        .text_size(TEXT_CAPTION)
                                                        .text_color(tokens.text_muted);
                                                });
                                            if response.clicked() {
                                                outcome.open_doc = Some(doc_id.clone());
                                            }
                                        }
                                        DocRow::Broken { dir_name, reason } => {
                                            // 损坏原因必须完整可读：单独占一块并按容器宽度换行，不能省略截断。
                                            let style = Style::column()
                                                .w_fill()
                                                .px(SPACE_3)
                                                .py(SPACE_2)
                                                .rounded(RADIUS_SM)
                                                .bg(tokens.surface);
                                            ui.container(style).children(|ui| {
                                                ui.text(format!("{dir_name}（{reason}）"))
                                                    .w_fill()
                                                    .text_size(TEXT_CAPTION)
                                                    .text_color(tokens.error);
                                            });
                                        }
                                    }
                                    ui.container(
                                        Style::row().w_fill().h(BORDER_WIDTH).bg(tokens.border),
                                    );
                                }
                            });
                        }
                    });
            });
            // 左下角悬浮齿轮：打开全局设置悬浮面板（S5.7 §3.1）；绝对定位，不占内容布局。
            if super::settings_panel::floating_settings_gear(ui, tokens) {
                outcome.global_settings_clicked = true;
            }
        });

    // “新建公文”对话框
    if *new_doc_open {
        if !ui.is_dialog_open(NEW_DOC_DIALOG_KEY) {
            ui.open_dialog(NEW_DOC_DIALOG_KEY);
        }
        let mut cancel_clicked = false;
        let mut submit_clicked = false;
        ui.dialog(NEW_DOC_DIALOG_KEY)
            .title("新建公文")
            .children(|ui| {
                ui.field("公文标题（必填）").children(|ui| {
                    if ui
                        .text_input(new_doc_title)
                        .placeholder("输入公文标题")
                        .aria_label("公文标题（必填）")
                        .w_fill()
                        .h(CONTROL_HEIGHT)
                        .autofocus()
                        .changed()
                    {
                        *new_doc_error = None;
                    }
                });
                if let Some(message) = new_doc_error.as_deref() {
                    ui.text(message)
                        .w_fill()
                        .text_size(TEXT_CAPTION)
                        .text_color(tokens.error);
                }
                ui.row()
                    .w_fill()
                    .pt(SPACE_2)
                    .gap(SPACE_2)
                    .justify_end()
                    .children(|ui| {
                        if button(ui, "取消", ButtonKind::Secondary).clicked() {
                            cancel_clicked = true;
                        }
                        if button(ui, "新建", ButtonKind::Primary).clicked() {
                            submit_clicked = true;
                        }
                    });
            });
        if cancel_clicked {
            ui.close_dialog(NEW_DOC_DIALOG_KEY);
            *new_doc_open = false;
            new_doc_title.clear();
            *new_doc_error = None;
        } else if submit_clicked {
            outcome.submit_new_doc = true;
        } else if ui.dialog_dismissed(NEW_DOC_DIALOG_KEY) {
            *new_doc_open = false;
            new_doc_title.clear();
            *new_doc_error = None;
        }
    }

    // “项目设置”对话框
    if *settings_open {
        if !ui.is_dialog_open(SETTINGS_DIALOG_KEY) {
            ui.open_dialog(SETTINGS_DIALOG_KEY);
        }
        let mut changed = false;
        let mut close_clicked = false;
        let mut remove_clicked = false;
        ui.dialog(SETTINGS_DIALOG_KEY)
            .title("项目设置")
            .children(|ui| {
                if let Some(attrs) = attrs.as_deref_mut() {
                    if let Some(reason) = &attrs.load_error {
                        ui.text(format!(
                            "项目级属性读取失败，为避免覆盖原文件未写盘：{reason}"
                        ))
                        .w_fill()
                        .text_size(TEXT_CAPTION)
                        .text_color(tokens.error);
                    }
                    ui.field("项目名称").children(|ui| {
                        if ui
                            .text_input(&mut attrs.name)
                            .placeholder("留空则使用文件夹名")
                            .aria_label("项目名称")
                            .w_fill()
                            .h(CONTROL_HEIGHT)
                            .changed()
                        {
                            changed = true;
                        }
                    });
                    ui.field("说明").children(|ui| {
                        if ui
                            .text_input(&mut attrs.description)
                            .placeholder("一句话说明这个项目（可留空）")
                            .aria_label("说明")
                            .w_fill()
                            .multiline(2)
                            .changed()
                        {
                            changed = true;
                        }
                    });
                    ui.field("标签").children(|ui| {
                        if ui
                            .text_input(&mut attrs.tags_text)
                            .placeholder("多个标签用逗号分隔（半角 , 或全角 ，）")
                            .aria_label("标签")
                            .w_fill()
                            .h(CONTROL_HEIGHT)
                            .changed()
                        {
                            changed = true;
                        }
                    });
                    let preview = attrs::parse_tags_text(&attrs.tags_text);
                    if preview.is_empty() {
                        ui.text("标签预览：暂无")
                            .text_size(TEXT_CAPTION)
                            .text_color(tokens.text_muted);
                    } else {
                        ui.row()
                            .w_fill()
                            .gap(SPACE_2)
                            .items_center()
                            .children(|ui| {
                                ui.text("标签预览：")
                                    .text_size(TEXT_CAPTION)
                                    .text_color(tokens.text_muted);
                                for tag in &preview {
                                    chip(ui, tag.as_str(), tokens);
                                }
                            });
                    }
                    ui.field("默认标题").children(|ui| {
                        if ui
                            .text_input(&mut attrs.title)
                            .aria_label("默认标题")
                            .w_fill()
                            .h(CONTROL_HEIGHT)
                            .changed()
                        {
                            changed = true;
                        }
                    });
                    ui.field("默认署名").children(|ui| {
                        if ui
                            .text_input(&mut attrs.signature)
                            .aria_label("默认署名")
                            .w_fill()
                            .h(CONTROL_HEIGHT)
                            .changed()
                        {
                            changed = true;
                        }
                    });
                    ui.field("默认成文日期").children(|ui| {
                        if ui
                            .text_input(&mut attrs.date)
                            .aria_label("默认成文日期")
                            .w_fill()
                            .h(CONTROL_HEIGHT)
                            .changed()
                        {
                            changed = true;
                        }
                    });
                    match attrs.save_state() {
                        SaveState::Clean => {
                            ui.text("已保存")
                                .text_size(TEXT_CAPTION)
                                .text_color(tokens.success);
                        }
                        SaveState::Pending { .. } | SaveState::Saving => {
                            ui.text("保存中…")
                                .text_size(TEXT_CAPTION)
                                .text_color(tokens.text_muted);
                        }
                        SaveState::Failed { reason } => {
                            ui.text(format!("保存失败：{reason}"))
                                .w_fill()
                                .text_size(TEXT_CAPTION)
                                .text_color(tokens.error);
                        }
                    }
                } else {
                    ui.text("尚未打开项目")
                        .text_size(TEXT_CAPTION)
                        .text_color(tokens.text_muted);
                }
                if let Some(message) = settings_error.as_deref() {
                    ui.text(message)
                        .w_fill()
                        .text_size(TEXT_CAPTION)
                        .text_color(tokens.error);
                }
                ui.row()
                    .w_fill()
                    .pt(SPACE_2)
                    .gap(SPACE_2)
                    .items_center()
                    .children(|ui| {
                        if button(ui, "从项目库移除", ButtonKind::Secondary).clicked() {
                            remove_clicked = true;
                        }
                        ui.spacer();
                        if button(ui, "关闭", ButtonKind::Primary).clicked() {
                            close_clicked = true;
                        }
                    });
            });
        if changed {
            if let Some(attrs) = attrs {
                attrs.sync_draft(Instant::now());
            }
            *settings_error = None;
        }
        if close_clicked {
            outcome.close_settings_clicked = true;
        }
        if ui.dialog_dismissed(SETTINGS_DIALOG_KEY) {
            outcome.settings_dismissed = true;
        }
        if remove_clicked {
            outcome.remove_clicked = true;
        }
    }

    outcome
}
