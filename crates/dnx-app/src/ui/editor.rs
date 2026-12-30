//! 编辑区（S4.3 §3.2）：`TextInput` 绑定、校验色带（C-45）与底部校验状态栏。
//!
//! - 不做语法着色（C-44）；只画校验色带：error 用 `error_bg`、warning 用 `warning_bg`，
//!   文字颜色不变（美术设计规范 §6）。
//! - 用 cpui 元素的 `Response::changed()` 信号检测缓冲区变化（键入、`replace_text`、
//!   粘贴都触发），变化后修订号 +1 并按需重算。
//! - 跨度超出缓冲区长度或不在字符边界上时跳过色带（S4.3 测试 11：所有 `highlight`
//!   范围都落在字符边界上，不 panic）。

use std::ops::Range;

use cpui::{Color, Ui};
use dnx_core::{Level, Span};
use dnx_font::FontSet;

use super::theme::{SPACE_2, SPACE_3, TEXT_CAPTION, Tokens};
use crate::draft::EditorSession;

/// 编辑区一帧的结果（测试与后续步骤可观察）。
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct EditorOutcome {
    /// 本帧缓冲区发生内容变化（已 `touch()` 并重算）。
    pub changed: bool,
    /// 本帧真正执行了重算。
    pub recomputed: bool,
}

/// 把诊断跨度收敛成当前缓冲区内、两端都落在字符边界上的范围；不满足时返回 `None` 跳过色带。
pub fn safe_band_range(span: Span, buffer: &str) -> Option<Range<usize>> {
    if span.start >= span.end || span.end > buffer.len() {
        return None;
    }
    if !buffer.is_char_boundary(span.start) || !buffer.is_char_boundary(span.end) {
        return None;
    }
    Some(span.start..span.end)
}

/// 本帧的色带清单：warning 在前、error 在后（cpui `highlight` 按调用顺序绘制，后画的在上层，
/// 因此重叠时 error 盖住 warning）。
pub fn band_plan(session: &EditorSession, tokens: &Tokens) -> Vec<(Range<usize>, Color)> {
    let buffer = session.draft.buffer.as_str();
    let mut warnings = Vec::new();
    let mut errors = Vec::new();
    for diagnostic in &session.draft.diagnostics {
        let Some(span) = diagnostic.span else {
            continue;
        };
        let Some(range) = safe_band_range(span, buffer) else {
            continue;
        };
        match diagnostic.level {
            Level::Warning => warnings.push((range, tokens.warning_bg)),
            Level::Error => errors.push((range, tokens.error_bg)),
        }
    }
    warnings.extend(errors);
    warnings
}

/// 渲染编辑区（textarea 占满剩余高度，下方是校验状态栏）。
pub fn show_editor(
    ui: &mut Ui<'_>,
    session: &mut EditorSession,
    fonts: &FontSet,
    tokens: &Tokens,
) -> EditorOutcome {
    let mut outcome = EditorOutcome::default();

    // 每帧先按修订号缓存检查：首帧或变化后的首帧才真正计算，其余帧 O(1) 跳过。
    if session.recompute(fonts) {
        outcome.recomputed = true;
    }

    let bands = band_plan(session, tokens);

    let mut input = ui
        .textarea(&mut session.draft.buffer)
        .w_fill()
        .h_fill()
        .autofocus();
    for (range, color) in bands {
        input = input.highlight(range, color);
    }
    let response = input.response();

    // 编程式替换 / 跳转（大纲点击设置跳转；S4.4 快捷键与查找替换也走同一条通道）。
    // 在 textarea 构建后下发：cpui 会重建并在同一帧内生效。
    if let Some(span) = session.pending_jump.take()
        && let Some(range) = safe_band_range(span, session.draft.buffer.as_str())
    {
        // 大纲行是容器（不可聚焦），点击后焦点会离开编辑区；跳转时把焦点交还 textarea，
        // 这样选区可见、作者可以接着输入或继续用键盘（C-46）。
        ui.focus(&response);
        ui.select_text(&response, range);
    }
    if let Some((range, text)) = session.pending_replace.take() {
        let len = session.draft.buffer.len();
        let end = range.end.min(len);
        let start = range.start.min(end);
        ui.replace_text(&response, start..end, &text);
    }

    if response.changed() {
        session.draft.touch();
        outcome.changed = true;
        // 变化后立即按新修订号重算：本帧状态栏与下一帧侧栏大纲 / 色带都用新结果。
        if session.recompute(fonts) {
            outcome.recomputed = true;
        }
    }

    if let Some(selection) = ui.text_selection(&response) {
        session.caret = Some(selection.caret);
        session.selection = Some(selection.range());
    }

    // 底部校验状态栏（text_caption）：错误 N · 警告 M · 首条诊断消息；无诊断时“无校验问题”。
    let status_color = if session.draft.error_count() > 0 {
        tokens.error
    } else if session.draft.warning_count() > 0 {
        tokens.warning
    } else {
        tokens.text_muted
    };
    ui.row()
        .w_fill()
        .pt(SPACE_2)
        .px(SPACE_3)
        .children(|ui| {
            ui.text(session.draft.status_text())
                .text_size(TEXT_CAPTION)
                .text_color(status_color);
        });

    outcome
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn safe_band_range_skips_out_of_bounds_empty_and_non_boundary_ranges() {
        let buffer = "甲" .repeat(3); // 9 字节，每字符 3 字节
        assert_eq!(safe_band_range(Span { start: 0, end: 3 }, &buffer), Some(0..3));
        assert_eq!(safe_band_range(Span { start: 3, end: 6 }, &buffer), Some(3..6));
        // 超出缓冲区长度 → 跳过
        assert_eq!(safe_band_range(Span { start: 0, end: 12 }, &buffer), None);
        assert_eq!(safe_band_range(Span { start: 10, end: 12 }, &buffer), None);
        // 不在字符边界（切在汉字中间）→ 跳过
        assert_eq!(safe_band_range(Span { start: 1, end: 3 }, &buffer), None);
        assert_eq!(safe_band_range(Span { start: 0, end: 2 }, &buffer), None);
        // 空跨度 / 反向跨度 → 跳过
        assert_eq!(safe_band_range(Span { start: 3, end: 3 }, &buffer), None);
        assert_eq!(safe_band_range(Span { start: 6, end: 3 }, &buffer), None);
    }
}
