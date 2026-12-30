//! 设计令牌（《美术设计规范》§3 ~ §5）。
//!
//! **全 crate 唯一允许写十六进制色值、`rgb(`、`Color::hex(` 的文件**（同文件单测机械检查）。
//! 界面代码从 [`Tokens`] 取颜色、从本模块常量取尺寸，不自行构造颜色或写布局数字。

use cpui::{Color, Theme};

use crate::settings::ThemePreference;

// ---------------------------------------------------------------------------
// 字号与行高（§4）：caption 12/18、meta 13/20、body 14/22、section 16/24、title 20/28
// ---------------------------------------------------------------------------

/// 辅助说明、状态栏字号。
pub const TEXT_CAPTION: f32 = 12.0;
/// 辅助说明行高。
pub const TEXT_CAPTION_LINE: f32 = 18.0;
/// 次要信息、按钮、标签字号。
pub const TEXT_META: f32 = 13.0;
/// 次要信息行高。
pub const TEXT_META_LINE: f32 = 20.0;
/// 正文、编辑区字号（14px）。
pub const TEXT_BODY: f32 = 14.0;
/// 正文行高。
pub const TEXT_BODY_LINE: f32 = 22.0;
/// 区块标题字号。
pub const TEXT_SECTION: f32 = 16.0;
/// 区块标题行高。
pub const TEXT_SECTION_LINE: f32 = 24.0;
/// 页面 / 对话框标题字号。
pub const TEXT_TITLE: f32 = 20.0;
/// 页面标题行高。
pub const TEXT_TITLE_LINE: f32 = 28.0;

// ---------------------------------------------------------------------------
// 间距阶梯与布局常量（§5）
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

/// 左侧栏宽度 240。
pub const SIDEBAR_WIDTH: f32 = 240.0;
/// 右侧抽屉宽度 360。
pub const DRAWER_WIDTH: f32 = 360.0;
/// 顶栏高度 44。
pub const TOPBAR_HEIGHT: f32 = 44.0;
/// 按钮与输入框高度 32。
pub const CONTROL_HEIGHT: f32 = 32.0;
/// 查找条高度 36。
pub const FIND_BAR_HEIGHT: f32 = 36.0;
/// 列表行高度 28。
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
/// 窗口最小宽度 960（侧栏 240 + 抽屉 360 + 最小编辑区 360）。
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

/// 16 个颜色角色（《美术设计规范》§3），浅色与深色两套用同一组字段名。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Tokens {
    /// 窗口底色。
    pub bg_window: Color,
    /// 面板、编辑区底色。
    pub surface: Color,
    /// 侧栏、禁用控件底。
    pub surface_alt: Color,
    /// 分隔线、输入框边框。
    pub border: Color,
    /// 正文文字。
    pub text: Color,
    /// 次要文字、占位符。
    pub text_muted: Color,
    /// 主按钮底、焦点环、活动态。
    pub accent: Color,
    /// 主按钮悬停。
    pub accent_hover: Color,
    /// 主按钮文字。
    pub on_accent: Color,
    /// 列表 / 大纲选中底。
    pub selected_bg: Color,
    /// 错误文字、危险按钮底。
    pub error: Color,
    /// 校验错误色带、错误提示底。
    pub error_bg: Color,
    /// 警告文字 / 图标。
    pub warning: Color,
    /// 警告提示底。
    pub warning_bg: Color,
    /// 成功文字 / 图标。
    pub success: Color,
    /// 成功提示底。
    pub success_bg: Color,
}

impl Tokens {
    /// 浅色令牌（§3 浅色列）。
    pub fn light() -> Self {
        Self {
            bg_window: Color::hex(0xf6f7f9),
            surface: Color::hex(0xffffff),
            surface_alt: Color::hex(0xf1f3f6),
            border: Color::hex(0xd8dde5),
            text: Color::hex(0x1c232b),
            text_muted: Color::hex(0x5f6b7a),
            accent: Color::hex(0x1c232b),
            accent_hover: Color::hex(0x000000),
            on_accent: Color::hex(0xffffff),
            selected_bg: Color::hex(0xe3e7ec),
            error: Color::hex(0xc62828),
            error_bg: Color::hex(0xfdecea),
            warning: Color::hex(0x8a5a00),
            warning_bg: Color::hex(0xfff4d6),
            success: Color::hex(0x1b6e3a),
            success_bg: Color::hex(0xe4f4ea),
        }
    }

    /// 深色令牌（§3 深色列）。
    pub fn dark() -> Self {
        Self {
            bg_window: Color::hex(0x101318),
            surface: Color::hex(0x171c23),
            surface_alt: Color::hex(0x1c222b),
            border: Color::hex(0x2c3440),
            text: Color::hex(0xe6eaf0),
            text_muted: Color::hex(0x9aa6b5),
            accent: Color::hex(0xe6eaf0),
            accent_hover: Color::hex(0xffffff),
            on_accent: Color::hex(0x101318),
            selected_bg: Color::hex(0x2a3340),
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

/// cpui 自带控件使用的 `Theme`：以 `Theme::light()` / `Theme::dark()` 为底，用 `with_accent`
/// 对齐 `accent` 令牌，并把窗口底 / 面板底 / 文字 / 边框 / 字号 / 控件尺寸对齐到设计令牌。
///
/// 核对（深色主题）：`Theme::dark()` 默认焦点环 / 悬停 / 禁用态都是围绕它的 `accent` 计算的，
/// 本函数在 `with_accent` 基础上再把 `ring` 设为 `accent`（深 `E6EAF0` / 浅 `1C232B`，均为黑白灰），
/// `muted` 取 `surface_alt`，所以焦点环、悬停、禁用态都不与"主色黑白灰"冲突。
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
        border_strong: tokens.accent_hover,
        accent_hover: tokens.accent_hover,
        accent_active: tokens.accent_hover,
        accent_foreground: tokens.on_accent,
        secondary: tokens.surface_alt,
        secondary_foreground: tokens.text,
        danger: tokens.error,
        danger_foreground: tokens.surface,
        success: tokens.success,
        warning: tokens.warning,
        ring: Color {
            a: 0.45,
            ..tokens.accent
        },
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
                if path == Path::new(env!("CARGO_MANIFEST_DIR")).join("src").join("ui").join("theme.rs") {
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
    fn light_and_dark_tokens_match_the_16_design_roles_and_contrast() {
        let light = Tokens::light();
        let dark = Tokens::dark();
        assert_eq!(light.text, Color::hex(0x1c232b));
        assert_eq!(dark.text, Color::hex(0xe6eaf0));
        assert_eq!(light.bg_window, Color::hex(0xf6f7f9));
        assert_eq!(dark.bg_window, Color::hex(0x101318));

        for (label, t) in [("light", light), ("dark", dark)] {
            let bg = t.surface;
            let fg = t.text;
            let lum = |c: Color| 0.2126 * c.r + 0.7152 * c.g + 0.0722 * c.b;
            let diff = (lum(bg) - lum(fg)).abs();
            assert!(diff > 0.5, "{label} 正文与面板底色对比度过低");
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
            assert_eq!(th.muted_foreground, t.text_muted);
            assert_eq!(th.danger, t.error);
            assert_eq!(th.selection, t.selected_bg);
            assert_eq!(th.is_dark(), pref == ThemePreference::Dark);
            assert_eq!(th.font_size, TEXT_BODY);
            assert_eq!(th.control_height, CONTROL_HEIGHT);
            assert_eq!(th.row_height, ROW_HEIGHT);
            assert_eq!(th.control_height_sm, ROW_HEIGHT);
            assert_eq!(th.radius_lg, RADIUS_MD);
            // 焦点环色相对 accent 通道同向（黑白灰），不混进彩色。
            assert!((th.ring.r - th.ring.g).abs() < 0.05);
            assert!((th.ring.g - th.ring.b).abs() < 0.05);
        }
    }
}
