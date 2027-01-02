//! 首次字体引导横幅（S5.9 §3.4）：首页 / 项目页 / 写作页共用。
//!
//! - 出现条件：`font_issue.is_some()` 且 `font_guide_dismissed == false`；字体可用时不显示。
//! - 位置：各屏顶栏下方（写作页在主编辑区上方，不遮编辑区）；不是模态、不拦截编辑；
//!   设置悬浮面板 / 历史悬浮面板内不重复渲染（被覆盖层遮住）。
//! - 动作：`去配置字体` 只打开设置 → 字体子页，不置关闭标记；`稍后` 把关闭标记置 true 并
//!   持久化到 `ui.toml`，常驻顶栏提示保留。
//! - S5.8 的 `font_issue_badge` 常驻提示是加法项：横幅隐藏或关闭后常驻提示仍在。

use cpui::{Style, Ui};

use crate::fonts::FontIssue;

use super::theme::{
    BORDER_WIDTH, SPACE_1, SPACE_2, SPACE_3, SPACE_4, TEXT_BODY, TEXT_CAPTION, Tokens, UiFonts,
};

/// 横幅一帧的交互结果（顶层转交打开设置 / 写入关闭标记）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FontGuideAction {
    /// 无操作。
    #[default]
    None,
    /// 点了“去配置字体”（打开设置 → 字体，不置关闭标记）。
    OpenFontSettings,
    /// 点了“稍后”（关闭横幅并持久化）。
    Dismiss,
}

/// 渲染引导横幅所需状态。
pub struct FontGuideArgs<'a> {
    /// 当前字体问题；`None` 时字体可用，不显示横幅。
    pub issue: Option<&'a FontIssue>,
    /// `ui.toml` 的 `font_guide_dismissed`（是否已关闭一次性引导）。
    pub dismissed: bool,
    /// 关闭标记写盘失败时的非阻断提示（写失败也显示）。
    pub warning: Option<&'a str>,
}

/// 渲染首次引导横幅；返回本帧的动作。
///
/// 文案按问题类型：未配置为“公文字体尚未配置”；配置异常为“公文字体配置异常”并补充原因。
pub fn show_font_guide_banner(
    ui: &mut Ui<'_>,
    args: FontGuideArgs<'_>,
    tokens: &Tokens,
    ui_fonts: UiFonts,
) -> FontGuideAction {
    let mut action = FontGuideAction::None;
    if let Some(issue) = args.issue.filter(|_| !args.dismissed) {
        let base = "缺字检查与已安装字体检查暂不可用；编辑、保存、提交与回滚不受影响。配置好字体后才能导出 Word。";
        let (title, description) = match issue {
            FontIssue::NotConfigured => ("公文字体尚未配置".to_owned(), base.to_owned()),
            FontIssue::Invalid(reason) => {
                let reason = reason.trim_end_matches(['。', '；', ';', '.']);
                (
                    "公文字体配置异常".to_owned(),
                    format!("{reason}。{base}"),
                )
            }
        };
        let style = Style::row()
            .w_fill()
            .items_center()
            .gap(SPACE_4)
            .px(SPACE_4)
            .py(SPACE_3)
            .bg(tokens.warning_bg)
            .border(BORDER_WIDTH, tokens.warning);
        ui.container(style).children(|ui| {
            ui.column()
                .w_fill()
                .gap(SPACE_1)
                .children(|ui| {
                    ui.text(title.as_str())
                        .text_size(TEXT_BODY)
                        .text_color(tokens.text)
                        .font(ui_fonts.display);
                    ui.text(description.as_str())
                        .w_fill()
                        .text_size(TEXT_CAPTION)
                        .text_color(tokens.text_muted);
                });
            if ui.button("去配置字体").primary().clicked() {
                action = FontGuideAction::OpenFontSettings;
            }
            if ui.button("稍后").clicked() {
                action = FontGuideAction::Dismiss;
            }
        });
    }
    if let Some(warning) = args.warning {
        let style = Style::row()
            .w_fill()
            .px(SPACE_4)
            .py(SPACE_2)
            .bg(tokens.surface_alt);
        ui.container(style).children(|ui| {
            ui.text(warning)
                .w_fill()
                .text_size(TEXT_CAPTION)
                .text_color(tokens.warning);
        });
    }
    action
}
