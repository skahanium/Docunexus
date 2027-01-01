//! 设计令牌（《美术设计规范》§3 ~ §6，C · 留白）。
//!
//! **全 crate 唯一允许写十六进制色值、`rgb(`、`Color::hex(` 的文件**（同文件单测机械检查）。
//! 界面代码从 [`Tokens`] 取颜色、从本模块常量取尺寸，不自行构造颜色或写布局数字；
//! 基础组件样式与界面字体栈也从本模块统一取得。

use cpui::{
    Appearance, Button, Color, Element, FontKind, FontSet, FontSpec, FontStack, Style, Theme, Ui,
};

use crate::settings::ThemePreference;

// ---------------------------------------------------------------------------
// 字号与行高（§4）
// ---------------------------------------------------------------------------

/// 首页 / 项目页大标题、项目名字号（展示字体）。
pub const TEXT_DISPLAY: f32 = 36.0;
/// 展示标题行高。
pub const TEXT_DISPLAY_LINE: f32 = 44.0;
/// 辅助说明、状态栏字号。
pub const TEXT_CAPTION: f32 = 12.0;
/// 辅助说明行高。
pub const TEXT_CAPTION_LINE: f32 = 18.0;
/// 次要信息、按钮、标签字号。
pub const TEXT_META: f32 = 13.0;
/// 次要信息行高。
pub const TEXT_META_LINE: f32 = 20.0;
/// 正文、表单、按钮字号。
pub const TEXT_BODY: f32 = 14.0;
/// 正文行高。
pub const TEXT_BODY_LINE: f32 = 22.0;
/// 区块标题字号。
pub const TEXT_SECTION: f32 = 16.0;
/// 区块标题行高。
pub const TEXT_SECTION_LINE: f32 = 24.0;
/// 编辑区 markdown 正文字号（编辑字体）。
pub const TEXT_EDITOR: f32 = 16.0;
/// 编辑区正文行高。
pub const TEXT_EDITOR_LINE: f32 = 28.0;
/// 页面 / 对话框标题字号。
pub const TEXT_TITLE: f32 = 20.0;
/// 页面标题行高。
pub const TEXT_TITLE_LINE: f32 = 28.0;

// ---------------------------------------------------------------------------
// 间距阶梯与 C 方向布局常量（§5）
// ---------------------------------------------------------------------------

/// 间距 4。
pub const SPACE_1: f32 = 4.0;
/// 间距 8。
pub const SPACE_2: f32 = 8.0;
/// 间距 12。
pub const SPACE_3: f32 = 12.0;
/// 间距 16。
pub const SPACE_4: f32 = 16.0;
/// 间距 24。
pub const SPACE_5: f32 = 24.0;
/// 间距 32。
pub const SPACE_6: f32 = 32.0;
/// 间距 48。
pub const SPACE_7: f32 = 48.0;

/// 首页 / 项目页顶部导航高度 56。
pub const HOME_TOPNAV_HEIGHT: f32 = 56.0;
/// 首页顶部导航搜索框宽度 280。
pub const HOME_SEARCH_WIDTH: f32 = 280.0;
/// 写作页窄图标栏宽度 64。
pub const WRITING_ICONBAR_WIDTH: f32 = 64.0;
/// 写作顶栏高度 48。
pub const WRITING_TOPBAR_HEIGHT: f32 = 48.0;
/// 窄图标栏图标按钮边长 40。
pub const ICONBAR_BUTTON_SIZE: f32 = 40.0;
/// 历史侧栏展开宽度 300。
pub const HISTORY_SIDEBAR_WIDTH: f32 = 300.0;
/// 设置悬浮面板宽度 860。
pub const SETTINGS_PANEL_WIDTH: f32 = 860.0;
/// 设置悬浮面板高度 690。
pub const SETTINGS_PANEL_HEIGHT: f32 = 690.0;
/// 设置面板左侧导航宽度 190。
pub const SETTINGS_NAV_WIDTH: f32 = 190.0;
/// 设置导航每项高度 40。
pub const SETTINGS_NAV_ITEM_HEIGHT: f32 = 40.0;
/// 历史悬浮面板宽度 860。
pub const HISTORY_PANEL_WIDTH: f32 = 860.0;
/// 历史悬浮面板高度 600。
pub const HISTORY_PANEL_HEIGHT: f32 = 600.0;
/// 文档属性悬浮面板参考宽度 520。
pub const DOC_PANEL_WIDTH: f32 = 520.0;
/// 编辑区最大阅读宽度 820。
pub const EDITOR_READING_WIDTH: f32 = 820.0;
/// 悬浮面板内边距下限 24。
pub const PANEL_PADDING: f32 = SPACE_5;
/// 悬浮面板内边距上限 32。
pub const PANEL_PADDING_LG: f32 = SPACE_6;
/// 悬浮面板相对窗口尺寸的上限 90%。
pub const PANEL_MAX_WINDOW_RATIO: f32 = 0.9;
/// 悬浮面板与窗口边缘的最小边距 24。
pub const PANEL_MARGIN: f32 = SPACE_5;
/// 项目行高度 64。
pub const PROJECT_ROW_HEIGHT: f32 = 64.0;
/// 设置行高度 48。
pub const SETTINGS_ROW_HEIGHT: f32 = 48.0;
/// 历史条目行高度 48。
pub const HISTORY_ROW_HEIGHT: f32 = 48.0;
/// 列表行高度 32。
pub const LIST_ROW_HEIGHT: f32 = 32.0;
/// 写作页底部状态栏高度 28（沿用 S4 外壳状态栏高度）。
pub const STATUS_BAR_HEIGHT: f32 = 28.0;

/// 左侧栏宽度 240（S4 旧布局过渡期兼容保留；新页面改用 C 布局常量）。
pub const SIDEBAR_WIDTH: f32 = 240.0;
/// 右侧抽屉宽度 360（旧布局过渡期兼容保留；S5.7 起设置迁到悬浮面板）。
pub const DRAWER_WIDTH: f32 = 360.0;
/// 顶栏高度 44（旧布局过渡期兼容保留；C 方向用 56 / 48）。
pub const TOPBAR_HEIGHT: f32 = 44.0;
/// 按钮与输入框高度 32。
pub const CONTROL_HEIGHT: f32 = 32.0;
/// 查找条高度 36。
pub const FIND_BAR_HEIGHT: f32 = 36.0;
/// 旧列表行高度 28（过渡期兼容保留；C 方向列表行 32）。
pub const ROW_HEIGHT: f32 = 28.0;
/// 按钮 / 输入框 / 标签圆角 4。
pub const RADIUS_SM: f32 = 4.0;
/// 面板 / 对话框圆角 6。
pub const RADIUS_MD: f32 = 6.0;
/// 分隔线 / 输入框边框宽度 1px。
pub const BORDER_WIDTH: f32 = 1.0;
/// 焦点环宽度 2px。
pub const FOCUS_RING_WIDTH: f32 = 2.0;

/// 窗口默认宽度 1280。
pub const WINDOW_WIDTH: f32 = 1280.0;
/// 窗口默认高度 800。
pub const WINDOW_HEIGHT: f32 = 800.0;
/// 窗口最小宽度 960（C 方向最小可用宽度：写作窄栏 64 + 纸面阅读列 / 可选抽屉）。
pub const WINDOW_MIN_WIDTH: f32 = 960.0;
/// 窗口最小高度 600。
pub const WINDOW_MIN_HEIGHT: f32 = 600.0;

/// 字体表单左侧标签列宽（角色名 + 用途说明）。
pub const FONT_LABEL_WIDTH: f32 = 220.0;
/// 字体表单 face 下拉框宽度。
pub const FACE_SELECT_WIDTH: f32 = 210.0;
/// 查找条：查找输入框宽度。
pub const FIND_QUERY_WIDTH: f32 = 180.0;
/// 查找条：替换输入框宽度。
pub const FIND_REPLACE_WIDTH: f32 = 180.0;

// ---------------------------------------------------------------------------
// 界面字体栈（§4）
// ---------------------------------------------------------------------------

/// 界面字体栈：控件、正文界面、状态栏和辅助文字。
pub const UI_FONT_STACK: [&str; 3] = ["Microsoft YaHei UI", "Segoe UI", "Microsoft YaHei"];
/// 展示字体栈：页面大标题、项目名等强调文字。
pub const DISPLAY_FONT_STACK: [&str; 4] = [
    "Noto Serif SC",
    "Source Han Serif SC",
    "SimSun",
    "Songti SC",
];
/// 编辑区字体栈：S5.5 写作页 markdown 源文阅读与输入。
pub const EDITOR_FONT_STACK: [&str; 3] = ["Noto Serif SC", "Source Han Serif SC", "SimSun"];

/// 展示字体栈在 `FontSet::stacks` 中的固定索引。
pub const DISPLAY_FONT_KIND: FontKind = FontKind::Custom(0);
/// 编辑区字体栈在 `FontSet::stacks` 中的固定索引。
pub const EDITOR_FONT_KIND: FontKind = FontKind::Custom(1);

/// 界面共用字体种类（与 [`app_font_set`] 按同一顺序注册）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UiFonts {
    /// 界面字体（控件、正文界面、状态栏）。
    pub ui: FontKind,
    /// 展示字体（页面大标题、项目名）。
    pub display: FontKind,
    /// 编辑区字体（markdown 正文；S5.5 使用）。
    pub editor: FontKind,
}

impl UiFonts {
    /// 标准字体种类常量，与 [`app_font_set`] 的栈顺序一一对应。
    pub const STANDARD: Self = Self {
        ui: FontKind::Ui,
        display: DISPLAY_FONT_KIND,
        editor: EDITOR_FONT_KIND,
    };
}

impl Default for UiFonts {
    fn default() -> Self {
        Self::STANDARD
    }
}

fn font_specs(names: &[&str]) -> Vec<FontSpec> {
    names
        .iter()
        .map(|name| FontSpec::Name((*name).to_owned()))
        .collect()
}

/// 构造窗口渲染使用的 cpui 字体集：界面、展示、编辑区三份系统字体栈。
///
/// 只引用系统已安装字体，不读取 `fonts.toml`，也不内置字体；展示/编辑区字体缺失时由
/// cpui 按栈顺序回退到界面字体。
pub fn app_font_set() -> FontSet {
    let mut fonts = FontSet::default();
    fonts.ui = font_specs(&UI_FONT_STACK);
    let display = fonts.add(FontStack::proportional(font_specs(&DISPLAY_FONT_STACK)));
    let editor = fonts.add(FontStack::proportional(font_specs(&EDITOR_FONT_STACK)));
    debug_assert_eq!(display, DISPLAY_FONT_KIND);
    debug_assert_eq!(editor, EDITOR_FONT_KIND);
    fonts.cjk_language = Some("zh-CN".to_owned());
    fonts
}

/// 原生窗口标题栏外观：浅色 → `Light`，深色 → `Dark`；不使用 `System`。
pub fn appearance_for(theme: ThemePreference) -> Appearance {
    match theme {
        ThemePreference::Light => Appearance::Light,
        ThemePreference::Dark => Appearance::Dark,
    }
}

// ---------------------------------------------------------------------------
// 颜色令牌（§3）
// ---------------------------------------------------------------------------

/// 17 个颜色角色（《美术设计规范》§3），浅色与深色两套用同一组字段名。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Tokens {
    /// 窗口底色（暖白 / 暖黑）。
    pub bg_window: Color,
    /// 面板、编辑区、项目行悬停底。
    pub surface: Color,
    /// 窄图标栏、标签底、禁用控件底。
    pub surface_alt: Color,
    /// 分隔线、输入框边框、项目行分隔。
    pub border: Color,
    /// 正文文字、标题。
    pub text: Color,
    /// 次要文字、占位符、说明。
    pub text_muted: Color,
    /// 主按钮底、焦点环、活动态、标题。
    pub accent: Color,
    /// 主按钮悬停、强调悬停。
    pub accent_hover: Color,
    /// 主按钮文字。
    pub on_accent: Color,
    /// 列表 / 大纲 / 导航选中底。
    pub selected_bg: Color,
    /// 悬浮面板的压暗遮罩（唯一允许的半透明叠加）。
    pub overlay: Color,
    /// 错误文字、危险按钮底。
    pub error: Color,
    /// 校验错误色带、错误提示底。
    pub error_bg: Color,
    /// 警告文字 / 图标、一次性引导。
    pub warning: Color,
    /// 警告提示底、一次性引导底。
    pub warning_bg: Color,
    /// 成功文字 / 图标。
    pub success: Color,
    /// 成功提示底。
    pub success_bg: Color,
}

impl Tokens {
    /// 浅色令牌（§3 C 方向浅色列）。
    pub fn light() -> Self {
        Self {
            bg_window: Color::hex(0xf8f7f4),
            surface: Color::hex(0xffffff),
            surface_alt: Color::hex(0xf1efea),
            border: Color::hex(0xddd9d0),
            text: Color::hex(0x141414),
            text_muted: Color::hex(0x6b665d),
            accent: Color::hex(0x141414),
            accent_hover: Color::hex(0x000000),
            on_accent: Color::hex(0xffffff),
            selected_bg: Color::hex(0xece8e0),
            overlay: Color::hex(0x141414).alpha(0.35),
            error: Color::hex(0xb3261e),
            error_bg: Color::hex(0xfbeae8),
            warning: Color::hex(0x7a5600),
            warning_bg: Color::hex(0xfbf3df),
            success: Color::hex(0x1b6e3a),
            success_bg: Color::hex(0xe6f2ea),
        }
    }

    /// 深色令牌（§3 C 方向深色列）。
    pub fn dark() -> Self {
        Self {
            bg_window: Color::hex(0x121211),
            surface: Color::hex(0x1a1917),
            surface_alt: Color::hex(0x24221f),
            border: Color::hex(0x35322d),
            text: Color::hex(0xf0ede6),
            text_muted: Color::hex(0xa8a296),
            accent: Color::hex(0xf0ede6),
            accent_hover: Color::hex(0xffffff),
            on_accent: Color::hex(0x121211),
            selected_bg: Color::hex(0x33302b),
            overlay: Color::hex(0x000000).alpha(0.55),
            error: Color::hex(0xff8a80),
            error_bg: Color::hex(0x3a1e1e),
            warning: Color::hex(0xffc66d),
            warning_bg: Color::hex(0x3a2e14),
            success: Color::hex(0x7bd89a),
            success_bg: Color::hex(0x153323),
        }
    }

    /// 按主题偏好取对应令牌。
    pub fn for_preference(preference: ThemePreference) -> Self {
        match preference {
            ThemePreference::Light => Self::light(),
            ThemePreference::Dark => Self::dark(),
        }
    }
}

// ---------------------------------------------------------------------------
// 基础组件样式辅助（§6）
// ---------------------------------------------------------------------------

/// 基础按钮类型：主按钮、次按钮、危险按钮。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ButtonKind {
    /// `accent` 实底 + `on_accent` 文字。
    Primary,
    /// `surface` 底 + `border` 边框 + `text` 文字。
    Secondary,
    /// `error` 实底，仅用于确认后的不可逆操作。
    Danger,
}

/// 按基础按钮类型构造按钮；主按钮 / 次按钮 / 危险按钮共用同一入口。
pub fn button<'u, 'a>(
    ui: &'u mut Ui<'a>,
    label: impl std::fmt::Display,
    kind: ButtonKind,
) -> Element<'u, 'a, Button> {
    let button = ui.button(label);
    match kind {
        ButtonKind::Primary => button.primary(),
        ButtonKind::Secondary => button.outline(),
        ButtonKind::Danger => button.danger(),
    }
}

/// 输入框状态：常规、聚焦、错误。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum InputState {
    /// 1px `border`。
    #[default]
    Normal,
    /// 2px `accent` 焦点环。
    Focused,
    /// 1px `error` 边框（调用方在下方显示错误文字）。
    Error,
}

/// 输入框外框样式：`surface` 底 + 圆角 4 + 按状态取边框。
pub fn input_style(tokens: &Tokens, state: InputState) -> Style {
    let (width, color) = match state {
        InputState::Normal => (BORDER_WIDTH, tokens.border),
        InputState::Focused => (FOCUS_RING_WIDTH, tokens.accent),
        InputState::Error => (BORDER_WIDTH, tokens.error),
    };
    Style::row()
        .items_center()
        .h(CONTROL_HEIGHT)
        .px(SPACE_2)
        .bg(tokens.surface)
        .rounded(RADIUS_SM)
        .border(width, color)
}

/// 标签 / chip 样式：`surface_alt` 底 + `text_muted` 文字 + 圆角 4。
pub fn chip_style(tokens: &Tokens) -> Style {
    Style::row()
        .items_center()
        .bg(tokens.surface_alt)
        .rounded(RADIUS_SM)
        .px(SPACE_2)
        .py(SPACE_1)
}

/// 渲染一个标签 / chip（仅项目标签与提交标签使用）。
pub fn chip(ui: &mut Ui<'_>, label: &str, tokens: &Tokens) {
    ui.container(chip_style(tokens)).children(|ui| {
        ui.text(label)
            .text_size(TEXT_CAPTION)
            .text_color(tokens.text_muted);
    });
}

/// 标签页条样式。
pub fn tab_bar_style(tokens: &Tokens) -> Style {
    Style::row()
        .w_fill()
        .items_center()
        .gap(SPACE_4)
        .bg(tokens.surface)
}

/// 标签页单项样式：活动项用 `selected_bg` 底，非活动项用 `surface` 底。
pub fn tab_item_style(tokens: &Tokens, active: bool) -> Style {
    Style::row()
        .items_center()
        .h(CONTROL_HEIGHT)
        .px(SPACE_2)
        .rounded(RADIUS_SM)
        .bg(if active {
            tokens.selected_bg
        } else {
            tokens.surface
        })
}

/// 标签页文字色：活动项 `text`，非活动项 `text_muted`。
pub fn tab_text_color(tokens: &Tokens, active: bool) -> Color {
    if active {
        tokens.text
    } else {
        tokens.text_muted
    }
}

/// 悬浮面板 / 对话框样式：`surface` 底 + 1px `border` + 圆角 6，不使用重阴影。
pub fn panel_style(tokens: &Tokens) -> Style {
    Style::column()
        .bg(tokens.surface)
        .rounded(RADIUS_MD)
        .border(BORDER_WIDTH, tokens.border)
        .p(PANEL_PADDING)
        .gap(SPACE_4)
}

/// 悬浮面板背后的压暗遮罩样式：铺满父容器，只用 `overlay`。
pub fn overlay_style(tokens: &Tokens) -> Style {
    Style::default()
        .absolute()
        .inset(0.0)
        .bg(tokens.overlay)
}

/// 空态：居中 `text_muted` 说明 + 一个主按钮；返回主按钮是否被点击。
pub fn empty_state(
    ui: &mut Ui<'_>,
    title: &str,
    hint: &str,
    action: &str,
    tokens: &Tokens,
) -> bool {
    let mut clicked = false;
    ui.column()
        .w_fill()
        .h_fill()
        .gap(SPACE_3)
        .items_center()
        .justify_center()
        .children(|ui| {
            ui.text(title)
                .text_size(TEXT_SECTION)
                .text_color(tokens.text_muted);
            ui.text(hint)
                .text_size(TEXT_CAPTION)
                .text_color(tokens.text_muted);
            if button(ui, action, ButtonKind::Primary).clicked() {
                clicked = true;
            }
        });
    clicked
}

/// 一次性引导横幅样式：`warning_bg` 底 + 1px `warning` 边框。
pub fn banner_style(tokens: &Tokens) -> Style {
    Style::row()
        .w_fill()
        .items_center()
        .gap(SPACE_3)
        .bg(tokens.warning_bg)
        .border(BORDER_WIDTH, tokens.warning)
        .rounded(RADIUS_SM)
        .px(SPACE_4)
        .py(SPACE_3)
}

/// 一次性引导横幅文字色。
pub fn banner_text_color(tokens: &Tokens) -> Color {
    tokens.warning
}

/// 列表 / 大纲行样式：选中 `selected_bg`，未选中 `surface`。
pub fn list_row_style(tokens: &Tokens, selected: bool) -> Style {
    Style::row()
        .w_fill()
        .h(LIST_ROW_HEIGHT)
        .items_center()
        .px(SPACE_3)
        .rounded(RADIUS_SM)
        .bg(if selected {
            tokens.selected_bg
        } else {
            tokens.surface
        })
}

/// 项目行样式：高 64、`surface` 底，不使用卡片和阴影。
pub fn project_row_style(tokens: &Tokens) -> Style {
    Style::column()
        .w_fill()
        .h(PROJECT_ROW_HEIGHT)
        .px(SPACE_4)
        .py(SPACE_2)
        .gap(SPACE_1)
        .bg(tokens.surface)
}

/// cpui 自带控件使用的 `Theme`：以 `Theme::light()` / `Theme::dark()` 为底，用 `with_accent`
/// 对齐 `accent` 令牌，并把窗口底 / 面板底 / 文字 / 边框 / 遮罩 / 字号 / 控件尺寸对齐到设计令牌。
///
/// 核对（深色主题）：`Theme::dark()` 默认焦点环 / 悬停 / 禁用态都是围绕它的 `accent` 计算的，
/// 本函数在 `with_accent` 基础上再把 `ring` 设为 `accent` 的图层（深 `F0EDE6` / 浅 `141414`，
/// 均为黑白灰），`muted` 取 `surface_alt`，所以焦点环、悬停、禁用态都不与"主色黑白灰"冲突。
pub fn cpui_theme(preference: ThemePreference) -> Theme {
    let tokens = Tokens::for_preference(preference);
    let base = match preference {
        ThemePreference::Light => Theme::light(),
        ThemePreference::Dark => Theme::dark(),
    };
    let accent = tokens.accent;
    let base = base.with_accent(accent);
    Theme {
        background: tokens.bg_window,
        foreground: tokens.text,
        surface: tokens.surface,
        muted: tokens.surface_alt,
        muted_foreground: tokens.text_muted,
        border: tokens.border,
        border_strong: tokens.border,
        accent_hover: tokens.accent_hover,
        accent_active: tokens.accent_hover,
        accent_foreground: tokens.on_accent,
        secondary: tokens.surface_alt,
        secondary_foreground: tokens.text,
        danger: tokens.error,
        danger_foreground: tokens.on_accent,
        success: tokens.success,
        warning: tokens.warning,
        ring: Color {
            a: 0.45,
            ..tokens.accent
        },
        scrim: tokens.overlay,
        selection: tokens.selected_bg,
        font_size: TEXT_BODY,
        font_size_sm: TEXT_META,
        font_size_heading: TEXT_SECTION,
        font_size_title: TEXT_TITLE,
        radius_sm: RADIUS_SM,
        radius: RADIUS_SM,
        radius_lg: RADIUS_MD,
        control_height: CONTROL_HEIGHT,
        control_height_sm: ROW_HEIGHT,
        row_height: ROW_HEIGHT,
        ..base
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::Path;

    fn scan(dir: &Path, bad: &mut Vec<String>) {
        for entry in fs::read_dir(dir).expect("读取 src 目录") {
            let path = entry.expect("目录项").path();
            if path.is_dir() {
                scan(&path, bad);
            } else if path.extension().and_then(|s| s.to_str()) == Some("rs") {
                // 只有本文件（src/ui/theme.rs）允许出现色值构造
                if path
                    == Path::new(env!("CARGO_MANIFEST_DIR"))
                        .join("src")
                        .join("ui")
                        .join("theme.rs")
                {
                    continue;
                }
                let text = fs::read_to_string(&path).expect("读取 rs 文件");
                for (i, line) in text.lines().enumerate() {
                    let trimmed = line.trim_start();
                    if trimmed.starts_with("//") {
                        continue;
                    }
                    if line.contains("Color::hex(") || line.contains("rgb(") {
                        bad.push(format!("{}:{}", path.display(), i + 1));
                    }
                }
            }
        }
    }

    #[test]
    fn hex_and_rgb_constructors_only_appear_in_theme_rs() {
        let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut bad = Vec::new();
        scan(&src, &mut bad);
        assert!(bad.is_empty(), "以下位置出现了十六进制色值或 rgb(: {bad:?}");
    }

    #[test]
    fn light_and_dark_tokens_match_the_17_design_roles_and_contrast() {
        let light = Tokens::light();
        let dark = Tokens::dark();

        // 逐项核对 C 方向规范色值（浅色 / 深色）。
        assert_eq!(light.bg_window, Color::hex(0xf8f7f4));
        assert_eq!(light.surface, Color::hex(0xffffff));
        assert_eq!(light.surface_alt, Color::hex(0xf1efea));
        assert_eq!(light.border, Color::hex(0xddd9d0));
        assert_eq!(light.text, Color::hex(0x141414));
        assert_eq!(light.text_muted, Color::hex(0x6b665d));
        assert_eq!(light.accent, Color::hex(0x141414));
        assert_eq!(light.accent_hover, Color::hex(0x000000));
        assert_eq!(light.on_accent, Color::hex(0xffffff));
        assert_eq!(light.selected_bg, Color::hex(0xece8e0));
        assert_eq!(light.overlay, Color::hex(0x141414).alpha(0.35));
        assert_eq!(light.error, Color::hex(0xb3261e));
        assert_eq!(light.error_bg, Color::hex(0xfbeae8));
        assert_eq!(light.warning, Color::hex(0x7a5600));
        assert_eq!(light.warning_bg, Color::hex(0xfbf3df));
        assert_eq!(light.success, Color::hex(0x1b6e3a));
        assert_eq!(light.success_bg, Color::hex(0xe6f2ea));

        assert_eq!(dark.bg_window, Color::hex(0x121211));
        assert_eq!(dark.surface, Color::hex(0x1a1917));
        assert_eq!(dark.surface_alt, Color::hex(0x24221f));
        assert_eq!(dark.border, Color::hex(0x35322d));
        assert_eq!(dark.text, Color::hex(0xf0ede6));
        assert_eq!(dark.text_muted, Color::hex(0xa8a296));
        assert_eq!(dark.accent, Color::hex(0xf0ede6));
        assert_eq!(dark.accent_hover, Color::hex(0xffffff));
        assert_eq!(dark.on_accent, Color::hex(0x121211));
        assert_eq!(dark.selected_bg, Color::hex(0x33302b));
        assert_eq!(dark.overlay, Color::hex(0x000000).alpha(0.55));
        assert_eq!(dark.error, Color::hex(0xff8a80));
        assert_eq!(dark.error_bg, Color::hex(0x3a1e1e));
        assert_eq!(dark.warning, Color::hex(0xffc66d));
        assert_eq!(dark.warning_bg, Color::hex(0x3a2e14));
        assert_eq!(dark.success, Color::hex(0x7bd89a));
        assert_eq!(dark.success_bg, Color::hex(0x153323));

        // 浅 / 深字段集合一致：同一组 17 个角色都必须有定义且两套取值不同。
        let Tokens {
            bg_window: lbg,
            surface: lsurface,
            surface_alt: lsalt,
            border: lborder,
            text: ltext,
            text_muted: ltmuted,
            accent: laccent,
            accent_hover: lhover,
            on_accent: lon,
            selected_bg: lselected,
            overlay: loverlay,
            error: lerror,
            error_bg: lerror_bg,
            warning: lwarning,
            warning_bg: lwarning_bg,
            success: lsuccess,
            success_bg: lsuccess_bg,
        } = light;
        let Tokens {
            bg_window: dbg,
            surface: dsurface,
            surface_alt: dsalt,
            border: dborder,
            text: dtext,
            text_muted: dtmuted,
            accent: daccent,
            accent_hover: dhover,
            on_accent: don,
            selected_bg: dselected,
            overlay: doverlay,
            error: derror,
            error_bg: derror_bg,
            warning: dwarning,
            warning_bg: dwarning_bg,
            success: dsuccess,
            success_bg: dsuccess_bg,
        } = dark;
        for (label, l, d) in [
            ("bg_window", lbg, dbg),
            ("surface", lsurface, dsurface),
            ("surface_alt", lsalt, dsalt),
            ("border", lborder, dborder),
            ("text", ltext, dtext),
            ("text_muted", ltmuted, dtmuted),
            ("accent", laccent, daccent),
            ("accent_hover", lhover, dhover),
            ("on_accent", lon, don),
            ("selected_bg", lselected, dselected),
            ("overlay", loverlay, doverlay),
            ("error", lerror, derror),
            ("error_bg", lerror_bg, derror_bg),
            ("warning", lwarning, dwarning),
            ("warning_bg", lwarning_bg, dwarning_bg),
            ("success", lsuccess, dsuccess),
            ("success_bg", lsuccess_bg, dsuccess_bg),
        ] {
            assert_ne!(l, d, "{label} 浅色与深色不应相同");
        }

        let lum = |c: Color| 0.2126 * c.r + 0.7152 * c.g + 0.0722 * c.b;
        for (label, t) in [("light", light), ("dark", dark)] {
            let pairs = [
                ("正文/面板", t.text, t.surface),
                ("正文/窗口底", t.text, t.bg_window),
                ("次要文字/面板", t.text_muted, t.surface),
                ("主按钮文字/主按钮底", t.on_accent, t.accent),
                ("错误/面板", t.error, t.surface),
                ("警告/警告底", t.warning, t.warning_bg),
                ("成功/成功底", t.success, t.success_bg),
            ];
            for (name, a, b) in pairs {
                assert!(
                    (lum(a) - lum(b)).abs() > 0.4,
                    "{label} {name} 对比度过低: {} vs {}",
                    lum(a),
                    lum(b)
                );
            }
            assert!(t.overlay.a > 0.0 && t.overlay.a < 1.0, "{label} overlay 应为半透明");
        }
    }

    #[test]
    fn cpui_theme_aligns_focus_ring_hover_and_muted_with_tokens() {
        for pref in [ThemePreference::Light, ThemePreference::Dark] {
            let t = Tokens::for_preference(pref);
            let th = cpui_theme(pref);
            assert_eq!(th.accent, t.accent);
            assert_eq!(th.accent_hover, t.accent_hover);
            assert_eq!(th.accent_foreground, t.on_accent);
            assert_eq!(th.muted, t.surface_alt);
            assert_eq!(th.foreground, t.text);
            assert_eq!(th.background, t.bg_window);
            assert_eq!(th.surface, t.surface);
            assert_eq!(th.border, t.border);
            assert_eq!(th.border_strong, t.border);
            assert_eq!(th.muted_foreground, t.text_muted);
            assert_eq!(th.danger, t.error);
            assert_eq!(th.danger_foreground, t.on_accent);
            assert_eq!(th.warning, t.warning);
            assert_eq!(th.scrim, t.overlay);
            assert_eq!(th.selection, t.selected_bg);
            assert_eq!(th.is_dark(), pref == ThemePreference::Dark);
            assert_eq!(th.font_size, TEXT_BODY);
            assert_eq!(th.control_height, CONTROL_HEIGHT);
            assert_eq!(th.row_height, ROW_HEIGHT);
            assert_eq!(th.control_height_sm, ROW_HEIGHT);
            assert_eq!(th.radius_sm, RADIUS_SM);
            assert_eq!(th.radius, RADIUS_SM);
            assert_eq!(th.radius_lg, RADIUS_MD);
            // 焦点环色相对 accent 通道同向（黑白灰），不混进彩色。
            assert!((th.ring.r - th.ring.g).abs() < 0.05);
            assert!((th.ring.g - th.ring.b).abs() < 0.05);
        }
    }

    #[test]
    fn appearance_for_maps_light_and_dark_without_system() {
        assert_eq!(appearance_for(ThemePreference::Light), Appearance::Light);
        assert_eq!(appearance_for(ThemePreference::Dark), Appearance::Dark);
        for pref in [ThemePreference::Light, ThemePreference::Dark] {
            assert_ne!(appearance_for(pref), Appearance::System);
        }
    }

    #[test]
    fn font_stacks_build_with_expected_order_and_kinds() {
        let fonts = app_font_set();
        assert_eq!(
            fonts.ui,
            vec![
                FontSpec::Name("Microsoft YaHei UI".to_owned()),
                FontSpec::Name("Segoe UI".to_owned()),
                FontSpec::Name("Microsoft YaHei".to_owned()),
            ]
        );
        assert_eq!(fonts.stacks.len(), 2);
        assert_eq!(
            fonts.stacks[0].fonts,
            vec![
                FontSpec::Name("Noto Serif SC".to_owned()),
                FontSpec::Name("Source Han Serif SC".to_owned()),
                FontSpec::Name("SimSun".to_owned()),
                FontSpec::Name("Songti SC".to_owned()),
            ]
        );
        assert_eq!(
            fonts.stacks[1].fonts,
            vec![
                FontSpec::Name("Noto Serif SC".to_owned()),
                FontSpec::Name("Source Han Serif SC".to_owned()),
                FontSpec::Name("SimSun".to_owned()),
            ]
        );
        assert_eq!(DISPLAY_FONT_KIND, FontKind::Custom(0));
        assert_eq!(EDITOR_FONT_KIND, FontKind::Custom(1));
        let u = UiFonts::default();
        assert_eq!(u.ui, FontKind::Ui);
        assert_eq!(u.display, DISPLAY_FONT_KIND);
        assert_eq!(u.editor, EDITOR_FONT_KIND);
    }

    #[test]
    fn shared_component_styles_use_theme_tokens() {
        for pref in [ThemePreference::Light, ThemePreference::Dark] {
            let t = Tokens::for_preference(pref);
            let panel = panel_style(&t);
            assert_eq!(panel.background, Some(t.surface));
            assert_eq!(panel.border, Some((BORDER_WIDTH, t.border)));
            assert_eq!(panel.radius.top_left, RADIUS_MD);
            assert!(panel.shadow.is_none(), "C 方向悬浮面板不使用阴影");
            let overlay = overlay_style(&t);
            assert_eq!(overlay.background, Some(t.overlay));
            let normal = input_style(&t, InputState::Normal);
            assert_eq!(normal.border, Some((BORDER_WIDTH, t.border)));
            let focused = input_style(&t, InputState::Focused);
            assert_eq!(focused.border, Some((FOCUS_RING_WIDTH, t.accent)));
            let error = input_style(&t, InputState::Error);
            assert_eq!(error.border, Some((BORDER_WIDTH, t.error)));
            assert_eq!(chip_style(&t).background, Some(t.surface_alt));
            assert_eq!(banner_style(&t).background, Some(t.warning_bg));
            assert_eq!(banner_text_color(&t), t.warning);
            assert_eq!(list_row_style(&t, true).background, Some(t.selected_bg));
            assert_eq!(list_row_style(&t, false).background, Some(t.surface));
            assert_eq!(tab_text_color(&t, true), t.text);
            assert_eq!(tab_text_color(&t, false), t.text_muted);
            assert_eq!(project_row_style(&t).background, Some(t.surface));
        }
    }

    #[test]
    fn legacy_layout_constants_remain_available() {
        assert_eq!(SIDEBAR_WIDTH, 240.0);
        assert_eq!(DRAWER_WIDTH, 360.0);
        assert_eq!(TOPBAR_HEIGHT, 44.0);
        assert_eq!(ROW_HEIGHT, 28.0);
        assert_eq!(LIST_ROW_HEIGHT, 32.0);
        assert_eq!(STATUS_BAR_HEIGHT, 28.0);
        assert_eq!(SPACE_7, 48.0);
        assert_eq!(HOME_TOPNAV_HEIGHT, 56.0);
        assert_eq!(HOME_SEARCH_WIDTH, 280.0);
        assert_eq!(WRITING_ICONBAR_WIDTH, 64.0);
        assert_eq!(WRITING_TOPBAR_HEIGHT, 48.0);
        assert_eq!(HISTORY_SIDEBAR_WIDTH, 300.0);
        assert_eq!(SETTINGS_PANEL_WIDTH, 860.0);
        assert_eq!(SETTINGS_PANEL_HEIGHT, 690.0);
        assert_eq!(SETTINGS_NAV_WIDTH, 190.0);
        assert_eq!(HISTORY_PANEL_WIDTH, 860.0);
        assert_eq!(HISTORY_PANEL_HEIGHT, 600.0);
        assert_eq!(EDITOR_READING_WIDTH, 820.0);
        assert_eq!(PROJECT_ROW_HEIGHT, 64.0);
        assert_eq!(SETTINGS_ROW_HEIGHT, 48.0);
        assert_eq!(TEXT_DISPLAY, 36.0);
        assert_eq!(TEXT_DISPLAY_LINE, 44.0);
        assert_eq!(TEXT_EDITOR, 16.0);
        assert_eq!(TEXT_EDITOR_LINE, 28.0);
    }
}
