//! 应用外壳（《界面与交互规范》§1、S4.1 §3.3、S4.2 §3.3、S4.3 §3.3）：顶栏 44、左导航 240、
//! 编辑区、右侧抽屉 360（按需）与底部状态栏 28。
//!
//! 所有尺寸取自 [`super::theme`] 常量，颜色取自 [`Tokens`]。
//! 左导航的项目与公文列表及结构大纲在 [`super::sidebar`]；编辑区正文在 [`super::editor`]。

use cpui::Ui;
use dnx_font::FontSet;

use crate::autosave::SaveState;
use crate::draft::{EditorSession, OutlineItem};
use crate::settings::ThemePreference;

use super::editor::{EditorUi, show_editor};
use super::sidebar::{OutlineView, ProjectWorkspace, SidebarState, show_sidebar};
use super::theme::{
    DRAWER_WIDTH, ROW_HEIGHT, SPACE_2, SPACE_3, SPACE_4, TEXT_BODY, TEXT_CAPTION, TEXT_META,
    TEXT_SECTION, TOPBAR_HEIGHT, Tokens,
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
}

impl Default for ShellState {
    fn default() -> Self {
        Self {
            project_name: None,
            drawer_open: false,
            drawer_tab: DrawerTab::Meta,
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
}

/// 渲染外壳所需的全部可变状态与字体引用（打包成一个结构体，避免参数过多）。
pub struct ShellArgs<'a> {
    /// 外壳界面状态（项目名、抽屉开关与标签）。
    pub state: &'a mut ShellState,
    /// 当前主题偏好。
    pub theme_pref: ThemePreference,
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
}

/// 渲染外壳。
pub fn show_shell(ui: &mut Ui<'_>, args: ShellArgs<'_>, tokens: &Tokens) -> ShellOutcome {
    let ShellArgs {
        state,
        theme_pref,
        workspace,
        sidebar,
        fonts,
        editor,
        editor_ui,
    } = args;
    let mut outcome = ShellOutcome::default();
    // 顶栏与底部状态栏显示的保存状态（本帧渲染前快照；编辑器列可能在同一帧落盘）。
    let save_state = editor.as_ref().map(|session| session.save_state().clone());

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
                    ui.text(name).text_size(TEXT_BODY).text_color(tokens.text);
                    // 保存状态三态（S4.4 §3.3）：保存中…（Pending / Saving）、已保存、保存失败（error 色）
                    let (save_text, save_color) = match save_state.as_ref() {
                        None => ("保存状态：未修改", tokens.text_muted),
                        Some(SaveState::Clean) => ("已保存", tokens.text_muted),
                        Some(SaveState::Pending { .. } | SaveState::Saving) => {
                            ("保存中…", tokens.text_muted)
                        }
                        Some(SaveState::Failed { .. }) => ("保存失败", tokens.error),
                    };
                    ui.text(save_text)
                        .text_size(TEXT_META)
                        .text_color(save_color);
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
                        show_sidebar(ui, workspace.as_mut(), outline_view, sidebar, tokens);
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
                                            .text_color(tokens.text);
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
                                        ui.text("属性抽屉占位（S4.5 接入）")
                                            .text_size(TEXT_META)
                                            .text_color(tokens.text_muted);
                                    }
                                    DrawerTab::History => {
                                        ui.text("历史抽屉占位（S4.6 接入）")
                                            .text_size(TEXT_META)
                                            .text_color(tokens.text_muted);
                                    }
                                    DrawerTab::Settings => {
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
                                    }
                                }
                            });
                    }
                });

            // 底部状态栏 28：保存失败时显示原因（S4.4 §3.1）；否则显示侧栏反馈
            let save_failure = editor.as_ref().and_then(|session| {
                match session.save_state() {
                    SaveState::Failed { reason } => Some(reason.clone()),
                    _ => None,
                }
            });
            ui.row()
                .w_fill()
                .h(ROW_HEIGHT)
                .px(SPACE_3)
                .items_center()
                .bg(tokens.surface_alt)
                .children(|ui| {
                    if let Some(reason) = &save_failure {
                        ui.text(format!("保存失败：{reason}"))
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
