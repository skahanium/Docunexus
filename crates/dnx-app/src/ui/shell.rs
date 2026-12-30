//! 应用外壳（《界面与交互规范》§1、S4.1 §3.3）：顶栏 44、左导航 240、编辑区、右侧抽屉 360。
//!
//! 所有尺寸取自 [`super::theme`] 常量，颜色取自 [`Tokens`]。
//! S4.1 只放占位文字与"打开 / 关闭抽屉"、三个标签页及设置页主题切换，不接业务数据。

use cpui::Ui;

use crate::settings::ThemePreference;

use super::theme::{
    DRAWER_WIDTH, SIDEBAR_WIDTH, SPACE_1, SPACE_2, SPACE_3, SPACE_4, TEXT_BODY, TEXT_CAPTION,
    TEXT_META, TEXT_SECTION, TOPBAR_HEIGHT, Tokens,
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

/// 外壳界面状态（S4.1 起累积字段，S4.2 填入项目名与文档列表）。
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

/// 顶栏左侧的项目名文本（空态占位固定文案，便于离屏测试定位顶栏）。
pub const EMPTY_PROJECT_LABEL: &str = "未打开项目";

/// 渲染外壳。返回 `(是否切换了主题, 切换后的主题)`，由调用方负责持久化。
pub fn show_shell(
    ui: &mut Ui<'_>,
    state: &mut ShellState,
    theme_pref: ThemePreference,
    tokens: &Tokens,
) -> Option<ThemePreference> {
    let mut next_theme = None;

    ui.column()
        .w_fill()
        .h_fill()
        .bg(tokens.bg_window)
        .children(|ui| {
            // 顶栏 44：项目名 + 保存状态占位 + 抽屉开关
            ui.row()
                .w_fill()
                .h(TOPBAR_HEIGHT)
                .px(SPACE_4)
                .gap(SPACE_3)
                .items_center()
                .bg(tokens.surface)
                .border(1.0, tokens.border)
                .children(|ui| {
                    let name = state
                        .project_name
                        .as_deref()
                        .unwrap_or(EMPTY_PROJECT_LABEL);
                    ui.text(name).text_size(TEXT_BODY).text_color(tokens.text);
                    ui.text("保存状态：占位")
                        .text_size(TEXT_CAPTION)
                        .text_color(tokens.text_muted);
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
                    ui.column()
                        .w(SIDEBAR_WIDTH)
                        .h_fill()
                        .p(SPACE_3)
                        .gap(SPACE_4)
                        .bg(tokens.surface_alt)
                        .children(|ui| {
                            ui.column()
                                .w_fill()
                                .gap(SPACE_1)
                                .children(|ui| {
                                    ui.text("文档列表")
                                        .text_size(TEXT_SECTION)
                                        .text_color(tokens.text);
                                    ui.text("（无项目或无公文时显示入口）")
                                        .text_size(TEXT_CAPTION)
                                        .text_color(tokens.text_muted);
                                });
                            ui.column()
                                .w_fill()
                                .gap(SPACE_1)
                                .children(|ui| {
                                    ui.text("结构大纲")
                                        .text_size(TEXT_SECTION)
                                        .text_color(tokens.text);
                                    ui.text("（编辑正文后显示标题层级）")
                                        .text_size(TEXT_CAPTION)
                                        .text_color(tokens.text_muted);
                                });
                        });

                    ui.column()
                        .w_fill()
                        .h_fill()
                        .p(SPACE_4)
                        .gap(SPACE_2)
                        .bg(tokens.surface)
                        .children(|ui| {
                            ui.text("编辑区")
                                .text_size(TEXT_SECTION)
                                .text_color(tokens.text);
                            ui.text("Markdown 正文编辑区（S4.3 接入 TextInput）")
                                .text_size(TEXT_META)
                                .text_color(tokens.text_muted);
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
                                        ui.text("外观主题").text_size(TEXT_SECTION).text_color(tokens.text);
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
                                            next_theme = Some(current);
                                        }
                                    }
                                }
                            });
                    }
                });
        });

    next_theme
}
