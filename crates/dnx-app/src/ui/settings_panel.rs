//! 设置悬浮面板（S5.7 §3.1 ~ §3.7）：首页 / 项目页 / 写作页共用的全局设置入口。
//!
//! - 状态由顶层 `DnxApp` 持有（[`SettingsOverlay`]）：`open` / `section` / `return_screen`；
//!   打开记录当前屏幕，不切换独立页面、不卸载当前页面；关闭后回到原屏幕（当前屏幕未变时
//!   即 `return_screen`）。
//! - 入口：首页、项目页左下角的悬浮齿轮（[`floating_settings_gear`]）与写作页窄图标栏底部
//!   齿轮；顶层面板覆盖层由 `shell::show_screen` 叠加在当前屏幕之上。
//! - 外框约 860×690，宽高不超过窗口约 90%（最小 960×600 窗口保留 32px 边距）；左侧导航
//!   固定五个子页（常规 / 字体 / 模板库 / 版本历史 / 关于），右侧内容区只滚动自身。
//! - 本模块只做显示与收集请求：主题持久化、字体重载 / 重算、备份导出恢复、模板库编排与
//!   对话框都由顶层 `DnxApp` 处理；模板对话框与备份确认框由顶层在每帧统一渲染，位于
//!   面板之上。

use std::path::Path;

use cpui::{IconName, Style, Ui};

use crate::fonts::{FontDetectionState, FontState};
use crate::settings::ThemePreference;

use super::Screen;
use super::font_form::{FontSetupForm, Slot};
use super::inspector::{TemplatesUi, show_templates_page};
use super::theme::{
    BORDER_WIDTH, ICONBAR_BUTTON_SIZE, PANEL_PADDING, RADIUS_MD, RADIUS_SM, SETTINGS_NAV_ITEM_HEIGHT,
    SETTINGS_NAV_WIDTH, SETTINGS_PANEL_HEIGHT, SETTINGS_PANEL_WIDTH, SPACE_1, SPACE_2, SPACE_3,
    SPACE_4, SPACE_6, TEXT_BODY, TEXT_CAPTION, TEXT_META, TEXT_SECTION, TEXT_TITLE, Tokens,
    UiFonts, panel_style,
};

/// 设置悬浮面板的五个固定子页。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SettingsSection {
    /// 常规：主题、属性备份、数据位置、启动行为。
    #[default]
    General,
    /// 字体：当前验证状态、重新检查字体与字体配置表单。
    Fonts,
    /// 模板库：模板列表、全部既有操作与字段编辑器。
    Templates,
    /// 版本历史：只读说明（不显示任何公文的提交列表，不提供可调项）。
    VersionHistory,
    /// 关于：应用名与版本、数据位置、字体不内置与离线说明。
    About,
}

impl SettingsSection {
    /// 左侧导航的固定顺序。
    pub const ALL: [SettingsSection; 5] = [
        SettingsSection::General,
        SettingsSection::Fonts,
        SettingsSection::Templates,
        SettingsSection::VersionHistory,
        SettingsSection::About,
    ];

    /// 左侧导航显示的文案。
    pub fn label(self) -> &'static str {
        match self {
            SettingsSection::General => "常规",
            SettingsSection::Fonts => "字体",
            SettingsSection::Templates => "模板库",
            SettingsSection::VersionHistory => "版本历史",
            SettingsSection::About => "关于",
        }
    }
}

/// 悬浮设置面板状态（由 `DnxApp` 持有；S5.7 §3.1）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SettingsOverlay {
    /// 设置面板是否打开。
    pub open: bool,
    /// 当前子页。
    pub section: SettingsSection,
    /// 打开前所在屏幕，用于关闭后原位返回。
    pub return_screen: Screen,
}

impl Default for SettingsOverlay {
    fn default() -> Self {
        Self {
            open: false,
            section: SettingsSection::General,
            return_screen: Screen::Home,
        }
    }
}

impl SettingsOverlay {
    /// 打开面板并定位到指定子页，同时记录当前屏幕作为返回屏幕。
    pub fn open_at(&mut self, section: SettingsSection, return_screen: Screen) {
        self.open = true;
        self.section = section;
        self.return_screen = return_screen;
    }

    /// 关闭面板（只置 `open = false`；不改当前屏幕，底层若已改变则回到当前真实屏幕）。
    pub fn close(&mut self) {
        self.open = false;
    }
}

/// 首页 / 项目页左下角的悬浮设置齿轮（40×40、绝对定位）；点击返回 `true`。
///
/// 与写作页窄图标栏底部齿轮使用同一套 `IconName::Gear`、aria 标签与 40px 尺寸。
pub fn floating_settings_gear(ui: &mut Ui<'_>, tokens: &Tokens) -> bool {
    let mut clicked = false;
    let wrapper = Style::row()
        .absolute()
        .left(SPACE_4)
        .bottom(SPACE_4)
        .w(ICONBAR_BUTTON_SIZE)
        .h(ICONBAR_BUTTON_SIZE)
        .rounded(RADIUS_SM)
        .bg(tokens.surface_alt);
    ui.container(wrapper).p(0.0).children(|ui| {
        if ui
            .button("设置")
            .icon(IconName::Gear)
            .icon_only()
            .aria_label("设置")
            .tooltip("设置")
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

/// 悬浮设置面板一帧的交互结果（顶层转交主题持久化 / 字体保存 / 备份与关闭处理）。
#[derive(Debug, Default)]
pub struct SettingsPanelOutcome {
    /// 点了面板右上角关闭按钮。
    pub close_clicked: bool,
    /// 点了面板外的遮罩。
    pub scrim_clicked: bool,
    /// 左侧导航切换到另一子页。
    pub section_changed: Option<SettingsSection>,
    /// 主题切换请求（浅色 / 深色）。
    pub theme_changed: Option<ThemePreference>,
    /// 字体表单保存并写盘成功（顶层重载字体集并强制编辑器重算）。
    pub font_saved: bool,
    /// 点“重新检查字体”。
    pub recheck_fonts_requested: bool,
    /// 点“重新探测”（清掉旧报告并重新启动后台探测，S5.9 §3.2）。
    pub redetect_fonts_requested: bool,
    /// 点“导出备份”。
    pub export_backup_clicked: bool,
    /// 点“从备份恢复”。
    pub restore_backup_clicked: bool,
}

/// 渲染设置悬浮面板所需的全部状态（字体表单与模板库状态由顶层传入同一实例复用）。
pub struct SettingsPanelArgs<'a> {
    /// 当前子页。
    pub section: SettingsSection,
    /// 当前主题偏好。
    pub theme_pref: ThemePreference,
    /// 共享的字体验证 / 保存表单。
    pub font_form: &'a mut FontSetupForm,
    /// `fonts.toml` 路径。
    pub fonts_toml: &'a Path,
    /// 当前公文字体状态（S5.8 §3.5：状态文字与是否可用都从 `FontState` 派生）。
    pub font_state: &'a FontState,
    /// 本机字体探测会话状态（S5.9 §3.2）。
    pub font_detection: &'a FontDetectionState,
    /// 引导关闭标记写盘失败提示（非阻断，S5.9 §3.4）。
    pub font_guide_warning: Option<&'a str>,
    /// 主题写 `ui.toml` 失败时的提示（“主题选择未能保存…”）。
    pub theme_save_warning: Option<&'a str>,
    /// 最近一次属性备份导出 / 恢复成功提示。
    pub backup_message: Option<&'a str>,
    /// 最近一次属性备份导出 / 恢复失败原因。
    pub backup_error: Option<&'a str>,
    /// 是否已打开项目（属性备份操作可用前提）。
    pub has_project: bool,
    /// 模板库界面状态（列表、字段编辑器、对话框与请求队列）。
    pub templates: &'a mut TemplatesUi,
}

/// 渲染悬浮设置面板（遮罩 + 居中面板 + 左侧五子页导航 + 右侧可滚动内容区）。
pub fn show_settings_panel(
    ui: &mut Ui<'_>,
    args: SettingsPanelArgs<'_>,
    tokens: &Tokens,
    ui_fonts: UiFonts,
) -> SettingsPanelOutcome {
    let SettingsPanelArgs {
        section,
        theme_pref,
        font_form,
        fonts_toml,
        font_state,
        font_detection,
        font_guide_warning,
        theme_save_warning,
        backup_message,
        backup_error,
        has_project,
        templates,
    } = args;
    let mut outcome = SettingsPanelOutcome::default();

    // 遮罩：铺满窗口、压暗主界面并接收点击（点击关闭面板，不穿透到主界面）。
    let (_, scrim) = ui
        .container(Style::default().w_fill().h_fill().bg(tokens.overlay))
        .children_with_response(|_| {});
    if scrim.clicked() {
        outcome.scrim_clicked = true;
    }

    // 居中列：四周留出 32px 边距；最小 960×600 窗口下宽高仍不超过窗口约 90%。
    ui.column()
        .w_fill()
        .h_fill()
        .p(SPACE_6)
        .items_center()
        .justify_center()
        .children(|ui| {
            let panel = panel_style(tokens)
                .w_fill()
                .max_w(SETTINGS_PANEL_WIDTH)
                .h_fill()
                .max_h(SETTINGS_PANEL_HEIGHT)
                .p(0.0)
                .gap(0.0);
            // 面板根用带响应的容器包住：点面板内空白处归面板本身，不穿透到下层遮罩而误关面板。
            let ((), _panel_guard) = ui.container(panel).children_with_response(|ui| {
                // 顶部：标题“设置” + 关闭按钮（底部不放全局保存按钮）。
                ui.row()
                    .w_fill()
                    .px(PANEL_PADDING)
                    .pt(PANEL_PADDING)
                    .pb(SPACE_3)
                    .items_center()
                    .children(|ui| {
                        ui.text("设置")
                            .text_size(TEXT_TITLE)
                            .text_color(tokens.text)
                            .font(ui_fonts.display);
                        ui.spacer();
                        if ui
                            .button("关闭设置面板")
                            .icon(IconName::Close)
                            .icon_only()
                            .aria_label("关闭设置面板")
                            .tooltip("关闭")
                            .clicked()
                        {
                            outcome.close_clicked = true;
                        }
                    });
                ui.container(Style::row().w_fill().h(BORDER_WIDTH).bg(tokens.border));

                // 主体行：左侧导航 190 + 分隔线 + 右侧可滚动内容区。
                ui.row().w_fill().h_fill().children(|ui| {
                    ui.column()
                        .w(SETTINGS_NAV_WIDTH)
                        .h_fill()
                        .p(SPACE_3)
                        .gap(SPACE_1)
                        .children(|ui| {
                            for item in SettingsSection::ALL {
                                let active = item == section;
                                if settings_nav_item(ui, item, active, tokens) {
                                    outcome.section_changed = Some(item);
                                }
                            }
                        });
                    ui.container(Style::row().w(BORDER_WIDTH).h_fill().bg(tokens.border));
                    ui.scroll().w_fill().h_fill().children(|ui| {
                        ui.column()
                            .w_fill()
                            .p(PANEL_PADDING)
                            .gap(SPACE_4)
                            .children(|ui| match section {
                                SettingsSection::General => show_general_page(
                                    ui,
                                    theme_pref,
                                    theme_save_warning,
                                    backup_message,
                                    backup_error,
                                    has_project,
                                    &mut outcome,
                                    tokens,
                                    ui_fonts,
                                ),
                                SettingsSection::Fonts => show_fonts_page(
                                    ui,
                                    font_form,
                                    fonts_toml,
                                    font_state,
                                    font_detection,
                                    font_guide_warning,
                                    &mut outcome,
                                    tokens,
                                    ui_fonts,
                                ),
                                SettingsSection::Templates => {
                                    show_templates_page(ui, templates, tokens);
                                }
                                SettingsSection::VersionHistory => {
                                    show_version_history_page(ui, tokens, ui_fonts);
                                }
                                SettingsSection::About => {
                                    show_about_page(ui, tokens, ui_fonts);
                                }
                            });
                    });
                });
            });
        });

    outcome
}

/// 一个左侧导航项：整行可点，当前子页 `selected_bg` 高亮 + `text` 文字。
fn settings_nav_item(ui: &mut Ui<'_>, item: SettingsSection, active: bool, tokens: &Tokens) -> bool {
    let style = Style::row()
        .w_fill()
        .h(SETTINGS_NAV_ITEM_HEIGHT)
        .px(SPACE_3)
        .items_center()
        .rounded(RADIUS_SM)
        .bg(if active {
            tokens.selected_bg
        } else {
            tokens.surface_alt
        });
    let (_, response) = ui.container(style).children_with_response(|ui| {
        ui.text(item.label())
            .text_size(TEXT_BODY)
            .text_color(if active {
                tokens.text
            } else {
                tokens.text_muted
            });
    });
    response.clicked()
}

/// 常规子页（§3.3）：主题、属性备份、数据位置、启动行为四项，不出现项目 / 字体 / 模板分区。
#[allow(clippy::too_many_arguments)]
fn show_general_page(
    ui: &mut Ui<'_>,
    theme_pref: ThemePreference,
    theme_save_warning: Option<&str>,
    backup_message: Option<&str>,
    backup_error: Option<&str>,
    has_project: bool,
    outcome: &mut SettingsPanelOutcome,
    tokens: &Tokens,
    ui_fonts: UiFonts,
) {
    ui.text("常规")
        .text_size(TEXT_TITLE)
        .text_color(tokens.text)
        .font(ui_fonts.display);

    // 1. 主题：浅色 / 深色立即生效并持久化；写盘失败显示既有提示。
    ui.text("主题")
        .text_size(TEXT_SECTION)
        .text_color(tokens.text);
    let mut current = theme_pref;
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
    if let Some(warning) = theme_save_warning {
        ui.text(warning)
            .text_size(TEXT_CAPTION)
            .text_color(tokens.error);
    }

    // 2. 属性备份：沿用 C-65 / S4.9 流程与确认；无打开项目时禁用。
    ui.text("属性备份")
        .text_size(TEXT_SECTION)
        .text_color(tokens.text);
    ui.text("导出与恢复项目属性及各公文属性，正文与历史不受影响（C-65）。")
        .text_size(TEXT_CAPTION)
        .text_color(tokens.text_muted);
    ui.row().w_fill().gap(SPACE_2).children(|ui| {
        if ui
            .button("导出备份")
            .disabled(!has_project)
            .clicked()
        {
            outcome.export_backup_clicked = true;
        }
        if ui
            .button("从备份恢复")
            .disabled(!has_project)
            .clicked()
        {
            outcome.restore_backup_clicked = true;
        }
    });
    if let Some(err) = backup_error {
        ui.text(err)
            .text_size(TEXT_CAPTION)
            .text_color(tokens.error);
    } else if let Some(msg) = backup_message {
        ui.text(msg)
            .text_size(TEXT_CAPTION)
            .text_color(tokens.success);
    }

    // 3. 数据位置：只读说明，不提供“打开目录”。
    ui.text("数据位置")
        .text_size(TEXT_SECTION)
        .text_color(tokens.text);
    ui.text("用户配置目录：%APPDATA%\\Docunexus")
        .text_size(TEXT_META)
        .text_color(tokens.text);
    ui.text("项目数据（项目属性、公文、资源与版本历史）位于各项目文件夹内。")
        .text_size(TEXT_CAPTION)
        .text_color(tokens.text_muted);

    // 4. 启动行为：只读说明，不提供开关。
    ui.text("启动行为")
        .text_size(TEXT_SECTION)
        .text_color(tokens.text);
    ui.text("启动进入项目库；不自动打开上次项目。")
        .text_size(TEXT_META)
        .text_color(tokens.text_muted);
}

/// 字体子页（§3.4；S5.9 §3.3 增加本机字体检测卡片与“填入检测结果”）：现有字体验证状态、
/// 重新检查字体、本机字体检测卡片与共用的紧凑字体表单。
#[allow(clippy::too_many_arguments)]
fn show_fonts_page(
    ui: &mut Ui<'_>,
    font_form: &mut FontSetupForm,
    fonts_toml: &Path,
    font_state: &FontState,
    font_detection: &FontDetectionState,
    font_guide_warning: Option<&str>,
    outcome: &mut SettingsPanelOutcome,
    tokens: &Tokens,
    ui_fonts: UiFonts,
) {
    let font_status = font_state.status_text();
    let font_status_ok = font_state.is_available();
    ui.text("字体")
        .text_size(TEXT_TITLE)
        .text_color(tokens.text)
        .font(ui_fonts.display);
    ui.text(format!("字体验证状态：{font_status}"))
        .text_size(TEXT_CAPTION)
        .text_color(if font_status_ok {
            tokens.text_muted
        } else {
            tokens.error
        });
    if ui.button("重新检查字体").clicked() {
        outcome.recheck_fonts_requested = true;
    }
    if let Some(warning) = font_guide_warning {
        ui.text(warning)
            .w_fill()
            .text_size(TEXT_CAPTION)
            .text_color(tokens.error);
    }

    // 本机字体检测卡片（S5.9 §3.3）：探测只提供候选，只有点“填入检测结果”才改表单。
    ui.column()
        .w_fill()
        .p(SPACE_3)
        .rounded(RADIUS_MD)
        .bg(tokens.surface_alt)
        .gap(SPACE_2)
        .children(|ui| {
            ui.row()
                .w_fill()
                .items_center()
                .gap(SPACE_2)
                .children(|ui| {
                    ui.text("本机字体检测")
                        .text_size(TEXT_SECTION)
                        .text_color(tokens.text);
                    ui.spacer();
                    let running = font_detection.is_running();
                    if ui.button("重新探测").disabled(running).clicked() && !running {
                        outcome.redetect_fonts_requested = true;
                    }
                });
            match font_detection {
                FontDetectionState::Idle => {
                    ui.text("进入本页后自动检测")
                        .text_size(TEXT_CAPTION)
                        .text_color(tokens.text_muted);
                }
                FontDetectionState::Running { .. } => {
                    ui.text("正在检测本机字体…")
                        .text_size(TEXT_CAPTION)
                        .text_color(tokens.text_muted);
                }
                FontDetectionState::Failed(reason) => {
                    ui.text(format!("本机字体检测不可用：{reason}"))
                        .w_fill()
                        .text_size(TEXT_CAPTION)
                        .text_color(tokens.error);
                    ui.text("可继续手动填写字体路径并保存；探测失败不影响字体验证与导出判断。")
                        .w_fill()
                        .text_size(TEXT_CAPTION)
                        .text_color(tokens.text_muted);
                }
                FontDetectionState::Done(report) => {
                    for slot in Slot::ALL {
                        let target = slot.target();
                        let strict = report
                            .matches
                            .iter()
                            .filter(|font| font.target == target && font.strict);
                        let alternatives = report
                            .matches
                            .iter()
                            .filter(|font| font.target == target && !font.strict);
                        let strict_count = report
                            .matches
                            .iter()
                            .filter(|font| font.target == target && font.strict)
                            .count();
                        let alternative_count = report
                            .matches
                            .iter()
                            .filter(|font| font.target == target && !font.strict)
                            .count();
                        ui.column().w_fill().gap(SPACE_1).children(|ui| {
                            ui.text(slot.label())
                                .text_size(TEXT_BODY)
                                .text_color(tokens.text);
                            if let Some(first) = strict.into_iter().next() {
                                ui.text(format!(
                                    "严格口径：{}（{}，face {}）",
                                    first.family,
                                    first.path.display(),
                                    first.face_index
                                ))
                                .w_fill()
                                .text_size(TEXT_CAPTION)
                                .text_color(tokens.success);
                                if strict_count > 1 {
                                    ui.text(format!("另有 {} 个严格候选", strict_count - 1))
                                        .w_fill()
                                        .text_size(TEXT_CAPTION)
                                        .text_color(tokens.text_muted);
                                }
                            } else if slot == Slot::ExtB && alternative_count == 0 {
                                ui.text("可选，未找到")
                                    .w_fill()
                                    .text_size(TEXT_CAPTION)
                                    .text_color(tokens.text_muted);
                            } else {
                                ui.text("未找到严格口径字体")
                                    .w_fill()
                                    .text_size(TEXT_CAPTION)
                                    .text_color(tokens.text_muted);
                            }
                            if let Some(first) = alternatives.into_iter().next() {
                                ui.text(format!(
                                    "替代（非严格口径）：{}（{}，face {}）",
                                    first.family,
                                    first.path.display(),
                                    first.face_index
                                ))
                                .w_fill()
                                .text_size(TEXT_CAPTION)
                                .text_color(tokens.warning);
                                if alternative_count > 1 {
                                    ui.text(format!("另有 {} 个替代候选", alternative_count - 1))
                                        .w_fill()
                                        .text_size(TEXT_CAPTION)
                                        .text_color(tokens.text_muted);
                                }
                            }
                        });
                    }
                    for note in &report.notes {
                        ui.text(note.as_str())
                            .w_fill()
                            .text_size(TEXT_CAPTION)
                            .text_color(tokens.text_muted);
                    }
                    if ui.button("填入检测结果").clicked() {
                        font_form.fill_from_detection(report);
                    }
                }
            }
            if let Some(message) = font_form.fill_message.as_deref() {
                ui.text(message)
                    .w_fill()
                    .text_size(TEXT_CAPTION)
                    .text_color(tokens.text_muted);
            }
            if font_form.uses_non_strict_font() {
                ui.text("当前包含非严格口径字体（替代候选）；可确认后点“保存”，不会被自动拒绝或替换。")
                    .w_fill()
                    .text_size(TEXT_CAPTION)
                    .text_color(tokens.warning);
            }
        });

    ui.text("保存时逐角色验证字体文件：全部通过才写 fonts.toml（C-62）。")
        .text_size(TEXT_CAPTION)
        .text_color(tokens.text_muted);
    let mut font_saved = false;
    font_form.show_compact_form(ui, fonts_toml, tokens, "settings-font", "保存", &mut font_saved);
    outcome.font_saved |= font_saved;
}

/// 版本历史子页（§3.6）：只读说明，不显示任何公文的提交列表，不提供任何可调项。
fn show_version_history_page(ui: &mut Ui<'_>, tokens: &Tokens, ui_fonts: UiFonts) {
    ui.text("版本历史")
        .text_size(TEXT_TITLE)
        .text_color(tokens.text)
        .font(ui_fonts.display);
    for line in [
        "版本历史只记录单篇公文已提交的版本；本页仅说明当前行为，不显示任何公文的提交列表。",
        "提交由作者手动触发：在写作页顶栏点“提交”。提交说明可选，留空也能提交；没有任何改动时不能提交；提交前会先把未保存的正文与属性落盘。",
        "回滚、标签与清除历史都是单篇公文的操作，入口在写作页右侧历史栏 / 历史面板中。",
        "彻底清除历史需要两次确认，每次确认都会询问是否同时删除工作区文件，默认不勾选。",
        "当前没有自动保留或自动清理策略，后续版本再定义。",
    ] {
        ui.text(line)
            .w_fill()
            .text_size(TEXT_BODY)
            .text_color(tokens.text);
    }
    ui.text("本页暂无可调项。")
        .w_fill()
        .text_size(TEXT_META)
        .text_color(tokens.text_muted);
}

/// 关于子页（§3.7）：应用名与版本、数据位置、字体不内置与离线说明；只读，无外部入口。
fn show_about_page(ui: &mut Ui<'_>, tokens: &Tokens, ui_fonts: UiFonts) {
    ui.text("关于")
        .text_size(TEXT_TITLE)
        .text_color(tokens.text)
        .font(ui_fonts.display);
    ui.text("应用名称：Docunexus")
        .text_size(TEXT_BODY)
        .text_color(tokens.text);
    ui.text(format!("版本：{}", env!("CARGO_PKG_VERSION")))
        .text_size(TEXT_BODY)
        .text_color(tokens.text);
    ui.text("数据位置：%APPDATA%\\Docunexus")
        .text_size(TEXT_BODY)
        .text_color(tokens.text);
    ui.text("公文字体不内置、不分发、由用户配置；应用只读取本机已安装的字体文件。")
        .w_fill()
        .text_size(TEXT_BODY)
        .text_color(tokens.text);
    ui.text("离线运行：应用完全离线，不联网，也不上传任何数据。")
        .w_fill()
        .text_size(TEXT_BODY)
        .text_color(tokens.text);
}
