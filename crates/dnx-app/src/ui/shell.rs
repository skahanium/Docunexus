//! 写作页旧右侧抽屉（S5.5 过渡期）：只保留“历史 / 设置”两个标签，默认关闭；
//! 由写作页顶栏“历史”或窄栏底部“设置”打开，S5.6 / S5.7 将分别替换并删除本抽屉。
//!
//! 旧四区写作布局（顶栏 44 + 左导航 240 + 编辑区 + 右侧抽屉）已由
//! [`super::editor_screen`] 取代；本文件保留屏幕分发、抽屉状态与临时承载的历史/设置页。

use cpui::Ui;

use crate::autosave::SaveState;
use crate::draft::EditorSession;
use crate::history::HistorySnapshot;
use crate::settings::ThemePreference;

use super::font_gate::FontSetupForm;
use super::inspector::{
    HistoryPageArgs, HistoryUi, SettingsPageArgs, TemplatesUi, show_history_page,
    show_settings_page, show_templates_page,
};
use super::theme::{DRAWER_WIDTH, SPACE_2, SPACE_3, Tokens};

/// 旧右侧抽屉的两个标签页（S5.5：属性标签已迁到写作顶栏“属性”悬浮面板）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DrawerTab {
    /// 历史（S5.6 将迁移到右侧历史栏）。
    History,
    /// 设置（S5.7 将迁移到设置悬浮面板）。
    Settings,
}

/// 外壳界面状态。
pub struct ShellState {
    /// 当前项目名；`None` 时显示空态占位。
    pub project_name: Option<String>,
    /// 旧右侧抽屉是否打开（按需打开，不占常驻宽度；默认关闭）。
    pub drawer_open: bool,
    /// 当前选中的抽屉标签页。
    pub drawer_tab: DrawerTab,
    /// 设置抽屉内当前子页（常规 / 模板库）。
    pub settings_subtab: SettingsSubtab,
}

/// 设置抽屉的两个子页（S4.8 §6.3.1：模板分区是设置页里专门的子页）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SettingsSubtab {
    /// 常规（主题、备份、模板、字体）。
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
            drawer_tab: DrawerTab::History,
            settings_subtab: SettingsSubtab::General,
        }
    }
}

/// 顶栏与底部状态栏的空态项目名占位文案。
pub const EMPTY_PROJECT_LABEL: &str = "未打开项目";

/// 旧抽屉一帧的交互结果：主题切换与设置页动作由顶层 `DnxApp` 处理。
#[derive(Debug, Default)]
pub struct LegacyDrawerOutcome {
    /// 切换主题请求。
    pub theme_changed: Option<ThemePreference>,
    /// 设置页字体表单保存成功（顶层重载字体集并强制重算编辑器）。
    pub font_saved: bool,
    /// 请求重新检查当前字体状态。
    pub recheck_fonts_clicked: bool,
    /// 设置页点“导出备份”。
    pub backup_export_clicked: bool,
    /// 设置页点“从备份恢复”。
    pub backup_restore_clicked: bool,
}

/// 渲染旧右侧抽屉所需的全部可变状态（打包成一个结构体，避免参数过多）。
pub struct LegacyDrawerArgs<'a> {
    /// 旧抽屉界面状态（标签与设置子页）。
    pub state: &'a mut ShellState,
    /// 当前公文编辑会话（历史页取 doc-id）。
    pub editor: &'a mut Option<EditorSession>,
    /// 历史页界面状态（S4.6）。
    pub history: &'a mut HistoryUi,
    /// 历史列表快照（提交与标签）。
    pub history_snapshot: &'a HistorySnapshot,
    /// 工作区与最新提交不同（有未提交改动）：回滚前需要确认。
    pub workspace_dirty: bool,
    /// 顶栏“提交”按钮是否可用（S4.6 §3.2）。
    pub commit_enabled: bool,
    /// 提交按钮不可用的原因（版本库读不出 / 损坏）；状态栏显示。
    pub commit_blocked_reason: Option<&'a str>,
    /// 当前主题偏好。
    pub theme_pref: ThemePreference,
    /// 模板库子页的界面状态。
    pub templates: &'a mut TemplatesUi,
    /// 字体配置表单实例（设置抽屉“字体”分区复用）。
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
pub(crate) fn merge_save_states(
    editor: Option<&EditorSession>,
    project_attrs: Option<&crate::attrs::ProjectAttrs>,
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

/// 顶层屏幕分发（S5.3 §3.1）：`Home` → 首页项目库，`Project` → 项目页，
/// `Writing` → C 方向写作页外框（S5.5）。
pub fn show_screen(app: &mut super::DnxApp, ui: &mut Ui<'_>, tokens: &Tokens) {
    match app.screen {
        super::Screen::Home => app.show_home_screen(ui, tokens),
        super::Screen::Project => app.show_project_screen(ui, tokens),
        super::Screen::Writing => app.show_writing_screen(ui, tokens),
    }
}

/// 渲染旧右侧抽屉（S5.5 过渡期）：左侧标签只保留“历史 / 设置”，内容委托
/// [`show_history_page`] 与 [`show_settings_page`] / [`show_templates_page`]。
pub fn show_legacy_drawer(
    ui: &mut Ui<'_>,
    args: LegacyDrawerArgs<'_>,
    tokens: &Tokens,
) -> LegacyDrawerOutcome {
    let LegacyDrawerArgs {
        state,
        editor,
        history,
        history_snapshot,
        workspace_dirty,
        commit_enabled,
        commit_blocked_reason,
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
    } = args;
    let mut outcome = LegacyDrawerOutcome::default();
    ui.column()
        .w(DRAWER_WIDTH)
        .h_fill()
        .p(SPACE_3)
        .gap(SPACE_3)
        .bg(tokens.surface_alt)
        .children(|ui| {
            ui.tabs(
                &mut state.drawer_tab,
                &[(DrawerTab::History, "历史"), (DrawerTab::Settings, "设置")],
            );
            match state.drawer_tab {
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
                            commit_blocked_reason,
                        },
                        tokens,
                    );
                }
                DrawerTab::Settings => {
                    ui.row().w_fill().gap(SPACE_2).children(|ui| {
                        let general_btn = ui.button("常规").aria_label("设置子页常规");
                        let general_btn = if state.settings_subtab == SettingsSubtab::General {
                            general_btn.primary()
                        } else {
                            general_btn
                        };
                        if general_btn.clicked() {
                            state.settings_subtab = SettingsSubtab::General;
                            templates.refreshed_once = false;
                        }
                        let tpl_btn = ui.button("模板库").aria_label("设置子页模板库");
                        let tpl_btn = if state.settings_subtab == SettingsSubtab::Templates {
                            tpl_btn.primary()
                        } else {
                            tpl_btn
                        };
                        if tpl_btn.clicked() {
                            state.settings_subtab = SettingsSubtab::Templates;
                            templates
                                .requests
                                .push(super::inspector::TemplateRequest::OpenSubpage);
                        }
                    });
                    match state.settings_subtab {
                        SettingsSubtab::General => {
                            ui.scroll().w_fill().h_fill().children(|ui| {
                                let settings = show_settings_page(
                                    ui,
                                    SettingsPageArgs {
                                        theme_pref,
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
                                outcome.recheck_fonts_clicked |=
                                    settings.recheck_fonts_requested;
                                outcome.backup_export_clicked |= settings.export_backup_clicked;
                                outcome.backup_restore_clicked |= settings.restore_backup_clicked;
                                if settings.open_templates_subpage_clicked {
                                    state.settings_subtab = SettingsSubtab::Templates;
                                    templates
                                        .requests
                                        .push(super::inspector::TemplateRequest::OpenSubpage);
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
    outcome
}
