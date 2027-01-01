//! 应用外壳（《界面与交互规范》§1、S4.1 §3.3、S4.2 §3.3、S4.3 §3.3）：顶栏 44、左导航 240、
//! 编辑区、右侧抽屉 360（按需）与底部状态栏 28。
//!
//! 所有尺寸取自 [`super::theme`] 常量，颜色取自 [`Tokens`]。
//! 左导航的项目与公文列表及结构大纲在 [`super::sidebar`]；编辑区正文在 [`super::editor`]。

use cpui::Ui;
use dnx_font::FontSet;

use crate::attrs::ProjectAttrs;
use super::font_gate::FontSetupForm;
use crate::autosave::SaveState;
use crate::draft::{EditorSession, OutlineItem};
use crate::history::HistorySnapshot;
use crate::settings::ThemePreference;

use super::editor::{EditorUi, show_editor};
use super::inspector::{
    HistoryPageArgs, HistoryUi, SettingsPageArgs, TemplatesUi, effective_title, show_history_page,
    show_meta_page, show_settings_page, show_templates_page,
};
use super::sidebar::{
    OutlineView, ProjectWorkspace, SidebarState, UNTITLED_DOC_LABEL, show_sidebar,
};
use super::theme::{
    DRAWER_WIDTH, ROW_HEIGHT, SPACE_2, SPACE_3, SPACE_4, TEXT_BODY, TEXT_CAPTION, TEXT_META,
    TEXT_SECTION, TOPBAR_HEIGHT, Tokens, UiFonts,
};

/// 右侧抽屉的三个标签页。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DrawerTab {
    /// 属性。
    Meta,
    /// 历史。
    History,
    /// 设置。
    Settings,
}

/// 外壳界面状态。
pub struct ShellState {
    /// 当前项目名；`None` 时显示空态占位。
    pub project_name: Option<String>,
    /// 右侧抽屉是否打开（按需打开，不占常驻宽度）。
    pub drawer_open: bool,
    /// 当前选中的抽屉标签页。
    pub drawer_tab: DrawerTab,
    /// 设置抽屉内当前子页（常规 / 模板库）。
    pub settings_subtab: SettingsSubtab,
}

/// 设置抽屉的两个子页（S4.8 §6.3.1：模板分区是设置页里专门的子页）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SettingsSubtab {
    /// 常规（主题、项目分区）。
    #[default]
    General,
    /// 模板库（列表、五项操作与字段白名单编辑器）。
    Templates,
}

impl Default for ShellState {
    fn default() -> Self {
        Self {
            project_name: None,
            drawer_open: false,
            drawer_tab: DrawerTab::Meta,
            settings_subtab: SettingsSubtab::General,
        }
    }
}

/// 顶栏左侧的空态项目名占位文案。
pub const EMPTY_PROJECT_LABEL: &str = "未打开项目";

/// 一帧外壳交互的结果：主题切换与目录对话框请求由顶层 `DnxApp` 处理。
#[derive(Debug, Default)]
pub struct ShellOutcome {
    /// 切换主题请求。
    pub theme_changed: Option<ThemePreference>,
    /// 侧栏请求的目录选择对话框 key。
    pub folder_dialog_request: Option<&'static str>,
    /// 顶栏“提交”按钮被点击（顶层据此打开提交说明对话框）。
    pub commit_clicked: bool,
    /// 顶栏“导出”按钮被点击（顶层据此打开导出对话框）。
    pub export_clicked: bool,
    /// 设置页字体表单保存成功（顶层重载字体集并强制重算编辑器）。
    pub font_saved: bool,
    /// 请求重新检查当前字体状态。
    pub recheck_fonts_clicked: bool,
    /// 设置页点“导出备份”。
    pub backup_export_clicked: bool,
    /// 设置页点“从备份恢复”。
    pub backup_restore_clicked: bool,
}

/// 渲染外壳所需的全部可变状态与字体引用（打包成一个结构体，避免参数过多）。
pub struct ShellArgs<'a> {
    /// 外壳界面状态（项目名、抽屉开关与标签）。
    pub state: &'a mut ShellState,
    /// 当前主题偏好。
    pub theme_pref: ThemePreference,
    /// 界面字体种类（展示字体用于项目名 / 页面大标题）。
    pub ui_fonts: UiFonts,
    /// 当前项目工作区。
    pub workspace: &'a mut Option<ProjectWorkspace>,
    /// 左导航状态。
    pub sidebar: &'a mut SidebarState,
    /// 已加载的公文字体集（编辑区校验用）。
    pub fonts: Option<&'a FontSet>,
    /// 当前公文编辑会话。
    pub editor: &'a mut Option<EditorSession>,
    /// 编辑器界面侧状态（查找条、唤醒排程）。
    pub editor_ui: &'a mut EditorUi,
    /// 当前项目的项目级属性草稿与自动保存（S4.5）。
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
    /// S4.1 字体配置表单实例（设置抽屉“字体”分区复用）。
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

/// 合并正文、文档属性与项目属性的保存状态：任一失败即显示失败（取第一条原因）；
/// 否则任一待保存/保存中即“保存中…”；都干净即“已保存”。没有任何目标时返回未修改。
fn merge_save_states(
    editor: Option<&EditorSession>,
    project_attrs: Option<&ProjectAttrs>,
) -> (bool, bool, Option<String>) {
    let mut has_target = false;
    let mut pending = false;
    let mut failure: Option<String> = None;
    let mut scan = |state: &SaveState| {
        has_target = true;
        match state {
            SaveState::Pending { .. } | SaveState::Saving => pending = true,
            SaveState::Failed { reason } => {
                if failure.is_none() {
                    failure = Some(reason.clone());
                }
            }
            SaveState::Clean => {}
        }
    };
    if let Some(session) = editor {
        scan(session.save_state());
        scan(session.meta_save_state());
    }
    if let Some(attrs) = project_attrs {
        scan(attrs.save_state());
    }
    (has_target, pending, failure)
}

/// 顶层屏幕分发（S5.3 §3.1）：`Home` → 首页项目库，`Project` → 项目页骨架，
/// `Writing` → 过渡期沿用阶段 4 写作外壳（S5.5 整体替换）。
pub fn show_screen(app: &mut super::DnxApp, ui: &mut Ui<'_>, tokens: &Tokens) {
    match app.screen {
        super::Screen::Home => app.show_home_screen(ui, tokens),
        super::Screen::Project => app.show_project_screen(ui, tokens),
        super::Screen::Writing => app.show_writing_screen(ui, tokens),
    }
}

/// 渲染外壳。
pub fn show_shell(ui: &mut Ui<'_>, args: ShellArgs<'_>, tokens: &Tokens) -> ShellOutcome {
    let ShellArgs {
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
    let mut outcome = ShellOutcome::default();
    // 顶栏与底部状态栏显示的保存状态（本帧渲染前快照；编辑器列可能在同一帧落盘）。
    let (has_target, any_pending, failure_reason) =
        merge_save_states(editor.as_ref(), project_attrs.as_ref());
    // 顶栏公文标题显示当前生效的标题（文档级有则用文档级，否则项目级）；按当前属性草稿
    // 计算，作者在属性页 / 项目分区改动时无需等落盘即可看到生效标题变化。
    let project_meta = project_attrs
        .as_ref()
        .map(|attrs| attrs.meta.clone())
        .unwrap_or_default();
    let document_title: Option<String> = editor
        .as_ref()
        .map(|session| effective_title(&session.doc_meta, &project_meta));

    ui.column()
        .w_fill()
        .h_fill()
        .bg(tokens.bg_window)
        .children(|ui| {
            // 顶栏 44
            ui.row()
                .w_fill()
                .h(TOPBAR_HEIGHT)
                .px(SPACE_4)
                .gap(SPACE_3)
                .items_center()
                .bg(tokens.surface)
                .children(|ui| {
                    let name = state.project_name.as_deref().unwrap_or(EMPTY_PROJECT_LABEL);
                    ui.text(name)
                        .text_size(TEXT_BODY)
                        .text_color(tokens.text)
                        .font(ui_fonts.display);
                    if let Some(title) = document_title.as_deref() {
                        let (shown, color) = if title.is_empty() {
                            (UNTITLED_DOC_LABEL, tokens.text_muted)
                        } else {
                            (title, tokens.text)
                        };
                        ui.text("·")
                            .text_size(TEXT_BODY)
                            .text_color(tokens.text_muted);
                        ui.text(shown).text_size(TEXT_BODY).text_color(color);
                    }
                    // 保存状态三态（S4.4 §3.3、S4.5 §3.2）：保存中…（任一目标 Pending / Saving）、
                    // 已保存、保存失败（任一目标 Failed，error 色）。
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
                    // 提交（S4.6 §3.2）：工作区与最新提交不同时可用；无改动或版本库读不出时禁用。
                    if ui.button("提交").disabled(!commit_enabled).clicked() {
                        outcome.commit_clicked = true;
                    }
                    // 导出（S4.7 §3.2）：打开导出对话框（先选模板、校验通过才另存）。
                    if ui.button("导出").disabled(!export_enabled).clicked() {
                        outcome.export_clicked = true;
                    }
                    ui.spacer();
                    if ui.button("抽屉").clicked() {
                        state.drawer_open = !state.drawer_open;
                    }
                    if ui.button("关闭抽屉").clicked() {
                        state.drawer_open = false;
                    }
                });

            // 主体三栏：左 240 / 编辑区占满 / 右 360（按需）
            ui.row()
                .w_fill()
                .h_fill()
                .children(|ui| {
                    // 侧栏先画（左侧布局），需要当前大纲快照；大纲条目很少，克隆一份避免与
                    // 编辑器的可变借用冲突。
                    let outline_items: Vec<OutlineItem> = editor
                        .as_ref()
                        .map(|session| session.draft.outline.clone())
                        .unwrap_or_default();
                    let caret = editor.as_ref().and_then(|session| session.caret);
                    let outline_view = if editor.is_some() {
                        Some(OutlineView {
                            items: &outline_items,
                            caret,
                        })
                    } else {
                        None
                    };
                    let sidebar_outcome =
                        show_sidebar(ui, workspace.as_mut(), outline_view, sidebar, tokens, ui_fonts);
                    outcome.folder_dialog_request = sidebar_outcome.folder_request;
                    let jump = sidebar_outcome.jump;

                    ui.column()
                        .w_fill()
                        .h_fill()
                        .p(SPACE_4)
                        .gap(SPACE_2)
                        .bg(tokens.surface)
                        .children(|ui| {
                            if let (Some(session), Some(fonts)) = (editor.as_mut(), fonts) {
                                if let Some(span) = jump {
                                    session.pending_jump = Some(span);
                                }
                                show_editor(ui, session, fonts, editor_ui, tokens);
                            } else {
                                // 没有打开公文或无编辑会话时，主区居中给出当前状态说明
                                // （不重复放按钮：入口都在左栏）。
                                let has_docs = workspace
                                    .as_ref()
                                    .is_some_and(|ws| !ws.documents.is_empty());
                                let (headline, hint) = if workspace.is_none() {
                                    ("尚未打开项目", "请在左侧打开已有项目，或新建一个项目。")
                                } else if !has_docs {
                                    ("这个项目还没有公文", "请在左侧点击“新建公文”创建第一份公文。")
                                } else {
                                    ("尚未选中公文", "请在左侧文档列表中选择一份公文。")
                                };
                                ui.column()
                                    .w_fill()
                                    .h_fill()
                                    .gap(SPACE_2)
                                    .items_center()
                                    .justify_center()
                                    .children(|ui| {
                                        ui.text(headline)
                                            .text_size(TEXT_SECTION)
                                            .text_color(tokens.text)
                                            .font(ui_fonts.display);
                                        ui.text(hint)
                                            .text_size(TEXT_META)
                                            .text_color(tokens.text_muted);
                                    });
                            }
                        });

                    if state.drawer_open {
                        ui.column()
                            .w(DRAWER_WIDTH)
                            .h_fill()
                            .p(SPACE_3)
                            .gap(SPACE_3)
                            .bg(tokens.surface_alt)
                            .children(|ui| {
                                ui.tabs(
                                    &mut state.drawer_tab,
                                    &[
                                        (DrawerTab::Meta, "属性"),
                                        (DrawerTab::History, "历史"),
                                        (DrawerTab::Settings, "设置"),
                                    ],
                                );
                                match state.drawer_tab {
                                    DrawerTab::Meta => {
                                        if let Some(session) = editor.as_mut() {
                                            show_meta_page(
                                                ui,
                                                session,
                                                Some(&project_meta),
                                                tokens,
                                            );
                                        } else {
                                            ui.text("尚未选中公文")
                                                .text_size(TEXT_META)
                                                .text_color(tokens.text_muted);
                                        }
                                    }
                                    DrawerTab::History => {
                                        let doc_id = editor.as_ref().map(|session| session.doc_id.clone());
                                        show_history_page(
                                            ui,
                                            HistoryPageArgs {
                                                state: history,
                                                snapshot: history_snapshot,
                                                doc_id: doc_id.as_deref(),
                                                workspace_dirty,
                                                commit_enabled,
                                                commit_blocked_reason: commit_blocked_reason
                                                    .as_deref(),
                                            },
                                            tokens,
                                        );
                                    }
                                    DrawerTab::Settings => {
                                        ui.row().w_fill().gap(SPACE_2).children(|ui| {
                                            let general_btn = ui.button("常规").aria_label("设置子页常规");
                                            let general_btn = if state.settings_subtab == SettingsSubtab::General { general_btn.primary() } else { general_btn };
                                            if general_btn.clicked() {
                                                state.settings_subtab = SettingsSubtab::General;
                                                templates.refreshed_once = false;
                                            }
                                            let tpl_btn = ui.button("模板库").aria_label("设置子页模板库");
                                            let tpl_btn = if state.settings_subtab == SettingsSubtab::Templates { tpl_btn.primary() } else { tpl_btn };
                                            if tpl_btn.clicked() {
                                                state.settings_subtab = SettingsSubtab::Templates;
                                                templates.requests.push(
                                                    super::inspector::TemplateRequest::OpenSubpage,
                                                );
                                            }
                                        });
                                        match state.settings_subtab {
                                            SettingsSubtab::General => {
                                                ui.scroll().w_fill().h_fill().children(|ui| {
                                                    let settings = show_settings_page(
                                                        ui,
                                                        SettingsPageArgs {
                                                            theme_pref,
                                                            project_attrs: project_attrs.as_mut(),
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
                                                    if settings.theme_changed.is_some() {
                                                        outcome.theme_changed = settings.theme_changed;
                                                    }
                                                    outcome.font_saved |= settings.font_saved;
                                                    outcome.recheck_fonts_clicked |= settings.recheck_fonts_requested;
                                                    outcome.backup_export_clicked |= settings.export_backup_clicked;
                                                    outcome.backup_restore_clicked |= settings.restore_backup_clicked;
                                                    if settings.open_templates_subpage_clicked {
                                                        state.settings_subtab = SettingsSubtab::Templates;
                                                        templates.requests.push(
                                                            super::inspector::TemplateRequest::OpenSubpage,
                                                        );
                                                    }
                                                });
                                            }
                                            SettingsSubtab::Templates => {
                                                ui.scroll().w_fill().h_fill().children(|ui| {
                                                    show_templates_page(ui, templates, tokens);
                                                });
                                            }
                                        }
                                    }
                                }
                            });
                    }
                });

            // 底部状态栏 28：任一目标保存失败时显示原因（S4.4 §3.1、S4.5 §3.2）；否则显示侧栏反馈
            ui.row()
                .w_fill()
                .h(ROW_HEIGHT)
                .px(SPACE_3)
                .items_center()
                .bg(tokens.surface_alt)
                .children(|ui| {
                    if let Some(reason) = &failure_reason {
                        ui.text(format!("保存失败：{reason}"))
                            .text_size(TEXT_CAPTION)
                            .text_color(tokens.error);
                    } else if let Some(reason) = &commit_blocked_reason {
                        // 版本库读不出 / 损坏：提交按钮不可用，状态栏显示原因（S4.6 §3.2）。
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

    outcome
}
