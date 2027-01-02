//! C 方向写作页外框（S5.5 §3；S5.6 接入右侧历史栏与历史悬浮面板）：64px 窄图标栏 +
//! 写作顶栏 + 纸面编辑区 + 左侧滑出（公文列表 / 结构大纲）+ 右侧历史栏（默认收起）+
//! 历史悬浮面板 + 文档属性悬浮面板；旧右侧抽屉只暂留“设置”。
//!
//! - 窄图标栏：公文 / 大纲切换左侧滑出面板，底部“设置”暂时打开旧设置抽屉（S5.7 替换）。
//! - 写作顶栏：返回项目页、项目名与当前生效标题、保存状态、属性、历史（右侧历史栏开关）、提交、导出。
//! - 右侧历史栏：默认收起，宽 300；只读显示当前公文已提交历史，点击条目打开历史悬浮面板。
//! - 左侧滑出：覆盖编辑区左边缘（不占常驻宽度），遮罩/再次点击/关闭按钮/Esc 收起；
//!   面板收起时不渲染公文列表与大纲，不保留左侧 240px 空列。
//! - 文档属性悬浮面板：cpui 模态对话框（约 512px 宽，随内容调整），复用
//!   [`crate::ui::inspector::show_meta_page`]；点 ×、Esc 或遮罩关闭，不丢弃草稿、不取消防抖。
//! - 编辑区仍由 [`super::editor::show_editor`] 渲染；本模块只调整外框、阅读列与令牌。

use cpui::{IconName, Key, Style, Ui};
use dnx_doc::ProjectMeta;
use dnx_font::FontSet;

use crate::attrs::ProjectAttrs;
use crate::draft::{EditorSession, OutlineItem};
use crate::history::HistorySnapshot;
use crate::settings::ThemePreference;

use super::editor::{EditorUi, show_editor};
use super::font_gate::FontSetupForm;
use super::history_panel::{
    HistoryPanelArgs, HistoryPanelTab, show_history_panel, show_history_sidebar,
};
use super::inspector::{
    BACKUP_RESTORE_CONFIRM_KEY, COMMIT_DIALOG_KEY, DELETE_TAG_CONFIRM_KEY, HistoryUi,
    LOCK_DIALOG_KEY, LOCK_REMOVE_CONFIRM_KEY, PURGE_CONFIRM_KEY, PURGE_FINAL_KEY,
    ROLLBACK_CONFIRM_KEY, TEMPLATE_DELETE_DIALOG_KEY, TEMPLATE_NAME_DIALOG_KEY, TemplatesUi,
    effective_title, show_meta_page,
};
use super::shell::{
    DrawerTab, EMPTY_PROJECT_LABEL, LegacyDrawerArgs, LegacyDrawerOutcome, ShellState,
    merge_save_states, show_legacy_drawer,
};
use super::sidebar::{
    OutlineView, ProjectWorkspace, SidebarState, UNTITLED_DOC_LABEL, show_docs_panel,
    show_outline_panel,
};
use super::theme::{
    BORDER_WIDTH, EDITOR_READING_WIDTH, ICONBAR_BUTTON_SIZE, RADIUS_MD, RADIUS_SM, SPACE_2, SPACE_3,
    SPACE_4, STATUS_BAR_HEIGHT, TEXT_BODY, TEXT_CAPTION, TEXT_META, TEXT_SECTION, Tokens, UiFonts,
    WRITING_ICONBAR_WIDTH, WRITING_TOPBAR_HEIGHT,
};

/// 文档属性悬浮面板的对话框 key。
pub const META_PANEL_KEY: &str = "writing-doc-properties";

/// 左侧滑出面板宽度（覆盖编辑区左边缘，不占常驻宽度）。
pub const LEFT_PANEL_WIDTH: f32 = 260.0;

/// 窄图标栏 40×40 图标按钮（S5.2/S5.5）：用 cpui 内置 16px 线性图标；
/// 选中（滑出面板打开或抽屉停在对应页）时用 selected_bg 托底。
fn icon_bar_button(
    ui: &mut Ui<'_>,
    icon: IconName,
    name: &str,
    tooltip: &str,
    active: bool,
    tokens: &Tokens,
) -> bool {
    let mut clicked = false;
    let wrapper = Style::row()
        .w(ICONBAR_BUTTON_SIZE)
        .h(ICONBAR_BUTTON_SIZE)
        .rounded(RADIUS_SM)
        .bg(if active {
            tokens.selected_bg
        } else {
            tokens.surface_alt
        });
    ui.container(wrapper).p(0.0).children(|ui| {
        if ui
            .button(name)
            .icon(icon)
            .icon_only()
            .aria_label(name)
            .tooltip(tooltip)
            .large()
            .w(ICONBAR_BUTTON_SIZE)
            .ghost()
            .clicked()
        {
            clicked = true;
        }
    });
    clicked
}

/// 左侧滑出面板当前显示的页面。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LeftPanel {
    /// 公文列表。
    Docs,
    /// 结构大纲。
    Outline,
}

/// 写作页界面状态（由 `DnxApp` 持有；离开写作页/重新进入公文时重置）。
#[derive(Debug, Default)]
pub struct WritingUi {
    /// 左侧滑出面板：`None` 表示收起。
    pub left_panel: Option<LeftPanel>,
    /// 文档属性悬浮面板是否打开。
    pub properties_open: bool,
    /// 右侧历史栏是否展开；进入公文与切换公文时重置为 `false`（S5.6 §3.1）。
    pub history_sidebar_open: bool,
    /// 历史悬浮面板是否打开；仅在历史栏展开且选中了提交时可为 `true`。
    pub history_panel_open: bool,
    /// 历史面板详情页（差异默认 / 全文）。
    pub history_panel_tab: HistoryPanelTab,
    /// 当前选中提交的历史正文全文（尚未加载为 `None`）。
    pub full_text: Option<String>,
    /// 当前选中提交的历史正文读取失败原因。
    pub full_text_error: Option<String>,
}

impl WritingUi {
    /// 回到默认关闭状态（从项目页返回再进入公文、关闭项目视图时调用）。
    pub fn reset(&mut self) {
        self.left_panel = None;
        self.properties_open = false;
        self.history_sidebar_open = false;
        self.clear_history_cache();
    }

    /// 关闭历史悬浮面板并把详情页回到默认“差异”；不清除选中提交或历史栏状态。
    pub fn close_history_panel(&mut self) {
        self.history_panel_open = false;
        self.history_panel_tab = HistoryPanelTab::Diff;
    }

    /// 清空选中提交的全文缓存与错误，并关闭历史面板（选中变化/清除历史/切换公文时调用）。
    pub fn clear_history_cache(&mut self) {
        self.close_history_panel();
        self.full_text = None;
        self.full_text_error = None;
    }
}

/// 写作页一帧的交互结果：导航与业务动作由顶层 `DnxApp` 处理。
#[derive(Debug, Default)]
pub struct EditorScreenOutcome {
    /// 顶栏“返回项目页”被点击。
    pub back_clicked: bool,
    /// 公文列表点击了某份可读公文（顶层先 flush 再切换，成功后关闭滑出面板）。
    pub doc_clicked: Option<String>,
    /// 顶栏“提交”按钮被点击。
    pub commit_clicked: bool,
    /// 顶栏“导出”按钮被点击。
    pub export_clicked: bool,
    /// 切换主题请求（旧设置抽屉）。
    pub theme_changed: Option<ThemePreference>,
    /// 设置页字体表单保存成功。
    pub font_saved: bool,
    /// 请求重新检查当前字体状态。
    pub recheck_fonts_clicked: bool,
    /// 设置页点“导出备份”。
    pub backup_export_clicked: bool,
    /// 设置页点“从备份恢复”。
    pub backup_restore_clicked: bool,
}

/// 渲染写作页外框所需的全部可变状态与字体引用。
pub struct EditorScreenArgs<'a> {
    /// 写作页界面状态（左侧滑出、属性悬浮面板）。
    pub writing: &'a mut WritingUi,
    /// 旧抽屉状态（历史/设置，过渡期）。
    pub state: &'a mut ShellState,
    /// 当前主题偏好。
    pub theme_pref: ThemePreference,
    /// 界面字体种类（展示字体用于顶栏项目名与面板标题）。
    pub ui_fonts: UiFonts,
    /// 当前项目工作区。
    pub workspace: &'a mut Option<ProjectWorkspace>,
    /// 侧栏状态（当前选中公文与状态栏文字）。
    pub sidebar: &'a mut SidebarState,
    /// 已加载的公文字体集（编辑区校验用）。
    pub fonts: Option<&'a FontSet>,
    /// 当前公文编辑会话。
    pub editor: &'a mut Option<EditorSession>,
    /// 编辑器界面侧状态（查找条、唤醒排程）。
    pub editor_ui: &'a mut EditorUi,
    /// 当前项目的项目级属性草稿与自动保存（生效标题/继承显示用）。
    pub project_attrs: &'a mut Option<ProjectAttrs>,
    /// 历史抽屉界面状态（S4.6）。
    pub history: &'a mut HistoryUi,
    /// 历史列表快照（提交与标签）。
    pub history_snapshot: &'a HistorySnapshot,
    /// 顶栏“提交”按钮是否可用（S4.6 §3.2）。
    pub commit_enabled: bool,
    /// 提交按钮不可用的原因（版本库读不出 / 损坏）；状态栏显示。
    pub commit_blocked_reason: Option<String>,
    /// 工作区与最新提交不同（有未提交改动）：回滚前需要确认。
    pub workspace_dirty: bool,
    /// 顶栏“导出”按钮是否可用（没有打开公文时不可用）。
    pub export_enabled: bool,
    /// 模板库子页的界面状态。
    pub templates: &'a mut TemplatesUi,
    /// 字体配置表单实例（旧设置抽屉字体分区复用）。
    pub font_form: &'a mut FontSetupForm,
    /// `fonts.toml` 路径。
    pub fonts_toml: &'a std::path::Path,
    /// 设置页顶部的字体当前验证状态文字。
    pub font_status: &'a str,
    /// 字体验证状态是否通过。
    pub font_status_ok: bool,
    /// 主题保存失败提示。
    pub theme_save_warning: Option<&'a str>,
    /// 备份操作成功消息。
    pub backup_message: Option<&'a str>,
    /// 备份操作失败原因。
    pub backup_error: Option<&'a str>,
    /// 是否已打开项目。
    pub has_project: bool,
    /// 自定义模板数量（用于模板分区摘要）。
    pub custom_template_count: usize,
}

/// 渲染写作页外框。
pub fn show_editor_screen(
    ui: &mut Ui<'_>,
    args: EditorScreenArgs<'_>,
    tokens: &Tokens,
) -> EditorScreenOutcome {
    let EditorScreenArgs {
        writing,
        state,
        theme_pref,
        ui_fonts,
        workspace,
        sidebar,
        fonts,
        editor,
        editor_ui,
        project_attrs,
        history,
        history_snapshot,
        commit_enabled,
        commit_blocked_reason,
        workspace_dirty,
        export_enabled,
        templates,
        font_form,
        fonts_toml,
        font_status,
        font_status_ok,
        theme_save_warning,
        backup_message,
        backup_error,
        has_project,
        custom_template_count,
    } = args;
    let mut outcome = EditorScreenOutcome::default();
    let mut legacy_outcome = LegacyDrawerOutcome::default();

    // 本帧渲染前快照保存状态、生效标题与项目默认（顶栏与属性面板共用）。
    let (has_target, any_pending, failure_reason) =
        merge_save_states(editor.as_ref(), project_attrs.as_ref());
    let project_meta: ProjectMeta = project_attrs
        .as_ref()
        .map(|attrs| attrs.meta.clone())
        .unwrap_or_default();
    let document_title: Option<String> = editor
        .as_ref()
        .map(|session| effective_title(&session.doc_meta, &project_meta));
    let outline_items: Vec<OutlineItem> = editor
        .as_ref()
        .map(|session| session.draft.outline.clone())
        .unwrap_or_default();
    let caret = editor.as_ref().and_then(|session| session.caret);
    let meta_was_open = writing.properties_open;
    let history_doc_id: Option<String> = editor.as_ref().map(|session| session.doc_id.clone());
    // 历史面板只在历史栏展开且选中了提交（且历史可读、有编辑会话）时显示（S5.6 §3.1）。
    if !writing.history_sidebar_open
        || history_snapshot.error.is_some()
        || history.selected.is_none()
        || editor.is_none()
    {
        writing.history_panel_open = false;
    }
    let mut close_slide = false;

    ui.stack().w_fill().h_fill().children(|ui| {
        ui.column()
            .w_fill()
            .h_fill()
            .bg(tokens.bg_window)
            .children(|ui| {
            ui.row().w_fill().h_fill().children(|ui| {
                // 左侧窄图标栏 64：公文 / 大纲 / 底部设置（齿轮，暂开旧设置抽屉）。
                ui.column()
                    .w(WRITING_ICONBAR_WIDTH)
                    .h_fill()
                    .py(SPACE_3)
                    .px(SPACE_2)
                    .gap(SPACE_2)
                    .items_center()
                    .bg(tokens.surface_alt)
                    .children(|ui| {
                        let docs_active = writing.left_panel == Some(LeftPanel::Docs);
                        if icon_bar_button(
                            ui,
                            IconName::Files,
                            "打开公文列表",
                            "公文列表",
                            docs_active,
                            tokens,
                        ) {
                            writing.left_panel = if docs_active {
                                None
                            } else {
                                Some(LeftPanel::Docs)
                            };
                        }
                        let outline_active = writing.left_panel == Some(LeftPanel::Outline);
                        if icon_bar_button(
                            ui,
                            IconName::ListTree,
                            "打开结构大纲",
                            "结构大纲",
                            outline_active,
                            tokens,
                        ) {
                            writing.left_panel = if outline_active {
                                None
                            } else {
                                Some(LeftPanel::Outline)
                            };
                        }
                        ui.spacer();
                        let settings_active = state.drawer_open;
                        if icon_bar_button(
                            ui,
                            IconName::Gear,
                            "设置",
                            "设置",
                            settings_active,
                            tokens,
                        ) {
                            if settings_active {
                                state.drawer_open = false;
                            } else {
                                state.drawer_open = true;
                                state.drawer_tab = DrawerTab::Settings;
                            }
                        }
                    });

                // 主列：顶栏 48 + 主体（编辑区 + 可选旧抽屉）+ 底部状态栏 28。
                ui.column()
                    .w_fill()
                    .h_fill()
                    .children(|ui| {
                        // 写作顶栏 48。
                        ui.row()
                            .w_fill()
                            .h(WRITING_TOPBAR_HEIGHT)
                            .px(SPACE_4)
                            .gap(SPACE_3)
                            .items_center()
                            .bg(tokens.surface)
                            .children(|ui| {
                                if ui.button("返回项目页").clicked() {
                                    outcome.back_clicked = true;
                                }
                                let name = state
                                    .project_name
                                    .as_deref()
                                    .unwrap_or(EMPTY_PROJECT_LABEL);
                                ui.text(name)
                                    .text_size(TEXT_BODY)
                                    .text_color(tokens.text)
                                    .font(ui_fonts.display)
                                    .truncate();
                                if let Some(title) = document_title.as_deref() {
                                    let (shown, color) = if title.is_empty() {
                                        (UNTITLED_DOC_LABEL, tokens.text_muted)
                                    } else {
                                        (title, tokens.text)
                                    };
                                    ui.text("·")
                                        .text_size(TEXT_BODY)
                                        .text_color(tokens.text_muted);
                                    ui.text(shown)
                                        .text_size(TEXT_BODY)
                                        .text_color(color)
                                        .truncate();
                                }
                                // 保存状态三态（S4.4 §3.3、S4.5 §3.2）。
                                let (save_text, save_color) = if !has_target {
                                    ("保存状态：未修改", tokens.text_muted)
                                } else if failure_reason.is_some() {
                                    ("保存失败", tokens.error)
                                } else if any_pending {
                                    ("保存中…", tokens.text_muted)
                                } else {
                                    ("已保存", tokens.text_muted)
                                };
                                ui.text(save_text)
                                    .text_size(TEXT_META)
                                    .text_color(save_color);
                                ui.spacer();
                                if ui.button("属性").clicked() {
                                    writing.properties_open = true;
                                }
                                if ui.button("历史").clicked() {
                                    if writing.history_sidebar_open {
                                        writing.history_sidebar_open = false;
                                        writing.close_history_panel();
                                    } else {
                                        writing.history_sidebar_open = true;
                                    }
                                }
                                if ui.button("提交").disabled(!commit_enabled).clicked() {
                                    outcome.commit_clicked = true;
                                }
                                if ui.button("导出").disabled(!export_enabled).clicked() {
                                    outcome.export_clicked = true;
                                }
                            });

                        // 主体行：编辑区（含左侧滑出）+ 可选旧右侧抽屉。
                        ui.row().w_fill().h_fill().children(|ui| {
                            ui.stack().w_fill().h_fill().children(|ui| {
                                // 纸面编辑区：居中阅读列，最大宽度由令牌定义；窄窗口时收缩。
                                ui.column()
                                    .w_fill()
                                    .h_fill()
                                    .p(SPACE_3)
                                    .bg(tokens.bg_window)
                                    .children(|ui| {
                                        ui.row()
                                            .w_fill()
                                            .h_fill()
                                            .justify_center()
                                            .children(|ui| {
                                                ui.column()
                                                    .w_fill()
                                                    .max_w(EDITOR_READING_WIDTH)
                                                    .h_fill()
                                                    .p(SPACE_4)
                                                    .gap(SPACE_2)
                                                    .bg(tokens.surface)
                                                    .border(BORDER_WIDTH, tokens.border)
                                                    .rounded(RADIUS_MD)
                                                    .children(|ui| {
                                                        if let (Some(session), Some(fonts)) =
                                                            (editor.as_mut(), fonts)
                                                        {
                                                            show_editor(
                                                                ui, session, fonts, editor_ui,
                                                                tokens,
                                                            );
                                                        } else {
                                                            ui.text("字体尚未加载，暂时无法编辑正文。")
                                                                .text_size(TEXT_META)
                                                                .text_color(tokens.text_muted);
                                                        }
                                                    });
                                            });
                                    });

                                // 左侧滑出：遮罩 + 从窄栏右侧展开的面板（覆盖编辑区左边缘）。
                                if let Some(panel) = writing.left_panel {
                                    let mut scrim_clicked = false;
                                    let (_, scrim) = ui
                                        .container(
                                            Style::default()
                                                .w_fill()
                                                .h_fill()
                                                .bg(tokens.overlay),
                                        )
                                        .children_with_response(|_| {});
                                    if scrim.clicked() {
                                        scrim_clicked = true;
                                    }
                                    ui.row().w_fill().h_fill().children(|ui| {
                                        let panel_style = Style::column()
                                            .w(LEFT_PANEL_WIDTH)
                                            .h_fill()
                                            .p(SPACE_3)
                                            .gap(SPACE_3)
                                            .bg(tokens.surface_alt)
                                            .border(BORDER_WIDTH, tokens.border);
                                        ui.container(panel_style).children_with_response(|ui| {
                                            ui.row()
                                                .w_fill()
                                                .items_center()
                                                .gap(SPACE_2)
                                                .children(|ui| {
                                                    let title = match panel {
                                                        LeftPanel::Docs => "公文",
                                                        LeftPanel::Outline => "结构大纲",
                                                    };
                                                    ui.text(title)
                                                        .text_size(TEXT_SECTION)
                                                        .text_color(tokens.text)
                                                        .font(ui_fonts.display);
                                                    ui.spacer();
                                                    if ui
                                                        .button("关闭滑出面板")
                                                        .icon(IconName::Close)
                                                        .icon_only()
                                                        .aria_label("关闭滑出面板")
                                                        .tooltip("关闭")
                                                        .clicked()
                                                    {
                                                        close_slide = true;
                                                    }
                                                });
                                            match panel {
                                                LeftPanel::Docs => {
                                                    let docs = show_docs_panel(
                                                        ui,
                                                        workspace.as_mut(),
                                                        sidebar,
                                                        tokens,
                                                    );
                                                    if docs.doc_clicked.is_some() {
                                                        outcome.doc_clicked = docs.doc_clicked;
                                                    }
                                                }
                                                LeftPanel::Outline => {
                                                    let view = Some(OutlineView {
                                                        items: &outline_items,
                                                        caret,
                                                    });
                                                    if let Some(span) =
                                                        show_outline_panel(ui, view, tokens)
                                                    {
                                                        if let Some(session) = editor.as_mut() {
                                                            session.pending_jump = Some(span);
                                                        }
                                                        close_slide = true;
                                                    }
                                                }
                                            }
                                        });
                                        ui.spacer();
                                    });
                                    if scrim_clicked || close_slide {
                                        writing.left_panel = None;
                                    }
                                }
                            });

                            // 右侧历史栏 300（S5.6）：展开时占据编辑区右侧空间，默认收起。
                            if writing.history_sidebar_open {
                                let sidebar = show_history_sidebar(
                                    ui,
                                    &mut *history,
                                    history_snapshot,
                                    history_doc_id.as_deref(),
                                    tokens,
                                    ui_fonts,
                                );
                                if sidebar.collapse_clicked {
                                    writing.history_sidebar_open = false;
                                    writing.close_history_panel();
                                }
                            }

                            if state.drawer_open {
                                let drawer = show_legacy_drawer(
                                    ui,
                                    LegacyDrawerArgs {
                                        state,
                                        theme_pref,
                                        templates,
                                        font_form,
                                        fonts_toml,
                                        font_status,
                                        font_status_ok,
                                        theme_save_warning,
                                        backup_message,
                                        backup_error,
                                        has_project,
                                        custom_template_count,
                                    },
                                    tokens,
                                );
                                legacy_outcome = drawer;
                            }
                        });

                        // 底部状态栏 28：失败原因优先，其次提交不可用，再其次侧栏反馈。
                        ui.row()
                            .w_fill()
                            .h(STATUS_BAR_HEIGHT)
                            .px(SPACE_3)
                            .items_center()
                            .bg(tokens.surface_alt)
                            .children(|ui| {
                                if let Some(reason) = &failure_reason {
                                    ui.text(format!("保存失败：{reason}"))
                                        .text_size(TEXT_CAPTION)
                                        .text_color(tokens.error);
                                } else if let Some(reason) = &commit_blocked_reason {
                                    ui.text(format!("提交不可用：{reason}"))
                                        .text_size(TEXT_CAPTION)
                                        .text_color(tokens.error);
                                } else {
                                    ui.text(sidebar.status_bar.as_str())
                                        .text_size(TEXT_CAPTION)
                                        .text_color(tokens.text_muted);
                                }
                            });
                    });
            });
        });

        // 历史悬浮面板（S5.6）：压暗主体并覆盖写作页；顶栏 48 保持可点，让顶栏“历史”开关
        // 再次点击时能同时收起历史栏与面板。点 X、Esc 或遮罩关闭。
        if writing.history_panel_open {
            let mut scrim_clicked = false;
            // 遮罩：左侧窄图标栏整列 + 顶栏以下的主区域；顶栏本身不压暗、不拦截点击。
            ui.row().w_fill().h_fill().children(|ui| {
                let (_, left_scrim) = ui
                    .container(
                        Style::default()
                            .w(WRITING_ICONBAR_WIDTH)
                            .h_fill()
                            .bg(tokens.overlay),
                    )
                    .children_with_response(|_| {});
                if left_scrim.clicked() {
                    scrim_clicked = true;
                }
                ui.column().w_fill().h_fill().children(|ui| {
                    ui.container(Style::default().w_fill().h(WRITING_TOPBAR_HEIGHT));
                    let (_, main_scrim) = ui
                        .container(Style::default().w_fill().h_fill().bg(tokens.overlay))
                        .children_with_response(|_| {});
                    if main_scrim.clicked() {
                        scrim_clicked = true;
                    }
                });
            });
            let mut tab = writing.history_panel_tab;
            let panel_outcome = ui
                .column()
                .w_fill()
                .h_fill()
                .children(|ui| {
                    ui.container(Style::default().w_fill().h(WRITING_TOPBAR_HEIGHT));
                    ui.column()
                        .w_fill()
                        .h_fill()
                        .p(SPACE_4)
                        .items_center()
                        .justify_center()
                        .children(|ui| {
                            show_history_panel(
                                ui,
                                HistoryPanelArgs {
                                    state: &mut *history,
                                    snapshot: history_snapshot,
                                    doc_id: history_doc_id.as_deref().unwrap_or(""),
                                    workspace_dirty,
                                    tab: &mut tab,
                                    full_text: writing.full_text.as_deref(),
                                    full_text_error: writing.full_text_error.as_deref(),
                                },
                                tokens,
                                ui_fonts,
                            )
                        })
                });
            writing.history_panel_tab = tab;
            if scrim_clicked || panel_outcome.close_clicked {
                writing.close_history_panel();
            }
        }
    });

    outcome.theme_changed = legacy_outcome.theme_changed;
    outcome.font_saved = legacy_outcome.font_saved;
    outcome.recheck_fonts_clicked = legacy_outcome.recheck_fonts_clicked;
    outcome.backup_export_clicked = legacy_outcome.backup_export_clicked;
    outcome.backup_restore_clicked = legacy_outcome.backup_restore_clicked;

    // 文档属性悬浮面板（模态对话框：约 512px、遮罩、Esc/遮罩/× 关闭）。
    if writing.properties_open {
        if editor.is_none() {
            writing.properties_open = false;
        } else {
            if !ui.is_dialog_open(META_PANEL_KEY) {
                ui.open_dialog(META_PANEL_KEY);
            }
            let mut close_clicked = false;
            if let Some(session) = editor.as_mut() {
                ui.dialog(META_PANEL_KEY)
                    .title("文档属性")
                    .children(|ui| {
                        ui.row().w_fill().justify_end().children(|ui| {
                            if ui
                                .button("关闭文档属性")
                                .icon(IconName::Close)
                                .icon_only()
                                .aria_label("关闭文档属性")
                                .tooltip("关闭")
                                .clicked()
                            {
                                close_clicked = true;
                            }
                        });
                        show_meta_page(ui, session, Some(&project_meta), tokens);
                    });
            }
            if close_clicked {
                ui.close_dialog(META_PANEL_KEY);
                writing.properties_open = false;
            } else if ui.dialog_dismissed(META_PANEL_KEY) {
                writing.properties_open = false;
            }
        }
    }

    // 按“属性面板 → 历史面板 → 滑出面板 → 其他”的优先级，只让 Esc 关闭最上层：
    // 任一模态对话框（属性、提交说明、回滚、删标签、清除历史、写锁、备份、模板、导出、
    // 配置损坏提示）打开时 Esc 交给对话框，不关闭历史面板或滑出面板。
    let any_dialog_open = meta_was_open
        || writing.properties_open
        || ui.is_dialog_open(META_PANEL_KEY)
        || ui.is_dialog_open(COMMIT_DIALOG_KEY)
        || ui.is_dialog_open(ROLLBACK_CONFIRM_KEY)
        || ui.is_dialog_open(DELETE_TAG_CONFIRM_KEY)
        || ui.is_dialog_open(PURGE_CONFIRM_KEY)
        || ui.is_dialog_open(PURGE_FINAL_KEY)
        || ui.is_dialog_open(LOCK_DIALOG_KEY)
        || ui.is_dialog_open(LOCK_REMOVE_CONFIRM_KEY)
        || ui.is_dialog_open(BACKUP_RESTORE_CONFIRM_KEY)
        || ui.is_dialog_open(TEMPLATE_NAME_DIALOG_KEY)
        || ui.is_dialog_open(TEMPLATE_DELETE_DIALOG_KEY)
        || ui.is_dialog_open(super::export::EXPORT_DIALOG_KEY)
        || ui.is_dialog_open(super::export::MISSING_ITEMS_DIALOG_KEY)
        || ui.is_dialog_open("ui-config-notice");
    if !any_dialog_open {
        if writing.history_panel_open {
            if ui.take_key(Key::Escape) {
                writing.close_history_panel();
            }
        } else if writing.left_panel.is_some() && ui.take_key(Key::Escape) {
            writing.left_panel = None;
        }
    }

    outcome
}

/// 写作页缺少当前公文/编辑会话时的简短空态（不显示可编辑的假输入框）。
/// 返回作者是否点击了“返回项目页”。
pub fn show_writing_empty_state(ui: &mut Ui<'_>, tokens: &Tokens, ui_fonts: UiFonts) -> bool {
    let mut back_clicked = false;
    ui.column()
        .w_fill()
        .h_fill()
        .bg(tokens.bg_window)
        .gap(SPACE_3)
        .items_center()
        .justify_center()
        .children(|ui| {
            ui.text("没有可编辑的公文")
                .text_size(TEXT_SECTION)
                .text_color(tokens.text)
                .font(ui_fonts.display);
            ui.text("请返回项目页选择一份公文。")
                .text_size(TEXT_META)
                .text_color(tokens.text_muted);
            if ui.button("返回项目页").primary().clicked() {
                back_clicked = true;
            }
        });
    back_clicked
}
