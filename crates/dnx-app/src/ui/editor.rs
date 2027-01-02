//! 编辑区（S4.3 §3.2、S4.4 §3.2 §3.4 §3.5）：`TextInput` 绑定、校验色带（C-45）、
//! 查找条、快捷键与到点唤醒调度。
//!
//! - 不做语法着色（C-44）；只画校验色带与查找匹配色带（美术设计规范 §6）。
//! - 用 cpui 的 `Response::changed()` 检测缓冲区变化（键入、`replace_text`、粘贴都触发），
//!   变化后修订号 +1、按需重算并 `mark_dirty` 进入 400 ms 防抖。
//! - 没有输入时框架不一定重绘，所以用 `ui.waker()` 起一次性线程睡到到点时刻后 `wake()`；
//!   同一时刻最多一个等待中的线程（线程只持有 `Waker`、延迟与唤醒代际，不借用界面状态），
//!   `flush()` 或已无待保存目标时取消仍在睡的线程。
//! - 快捷键只在编辑区有焦点时处理；程序改写一律经 `ui.replace_text`（独立撤销步）。

use std::ops::Range;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

use cpui::{Color, Key, Shortcut, Ui, Waker};
use dnx_core::{Level, Span};
use dnx_font::FontSet;

use super::theme::{
    CONTROL_HEIGHT, FIND_BAR_HEIGHT, FIND_QUERY_WIDTH, FIND_REPLACE_WIDTH, SPACE_2, SPACE_3,
    TEXT_CAPTION, Tokens,
};
use crate::draft::EditorSession;
use crate::fonts::FontIssue;

/// 编辑器一帧的结果（测试与后续步骤可观察）。
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct EditorOutcome {
    /// 本帧缓冲区发生内容变化（已 `touch()`、`mark_dirty()` 并重算）。
    pub changed: bool,
    /// 本帧真正执行了重算。
    pub recomputed: bool,
}

// ---------------------------------------------------------------------------
// 查找条状态（S4.4 §3.5）
// ---------------------------------------------------------------------------

/// 查找条状态：查找文本、替换文本、全部匹配字节范围、当前项下标。
///
/// 查找文本或缓冲区修订号变化时才在自己的 `String`（缓冲区的一次克隆）里重新搜索，
/// 不在界面帧里反复搜索。
#[derive(Debug, Default)]
pub struct FindState {
    /// 查找条是否打开。
    pub open: bool,
    /// 是否显示替换输入框与替换按钮（Ctrl+H 打开）。
    pub replace_mode: bool,
    /// 查找文本。
    pub query: String,
    /// 替换文本。
    pub replacement: String,
    /// 全部匹配的字节范围（按出现顺序、不重叠）。
    pub matches: Vec<Range<usize>>,
    /// 当前项下标（无匹配时 `None`）。
    pub current: Option<usize>,
    /// 搜索所依据的缓冲区克隆。
    search_buffer: String,
    /// 上次搜索时的查找文本。
    searched_query: String,
    /// 上次搜索时的缓冲区修订号。
    searched_revision: Option<u64>,
    /// 下一帧把焦点放到查找输入框。
    focus_query: bool,
}

impl FindState {
    /// Ctrl+F：打开查找条并聚焦查找输入框。
    pub fn open_find(&mut self) {
        self.open = true;
        self.replace_mode = false;
        self.focus_query = true;
    }

    /// Ctrl+H：打开替换模式并聚焦查找输入框。
    pub fn open_replace(&mut self) {
        self.open = true;
        self.replace_mode = true;
        self.focus_query = true;
    }

    /// 关闭查找条并清空匹配与搜索缓存。
    pub fn close(&mut self) {
        self.open = false;
        self.replace_mode = false;
        self.matches.clear();
        self.current = None;
        self.search_buffer.clear();
        self.searched_query.clear();
        self.searched_revision = None;
        self.focus_query = false;
    }

    /// 与当前缓冲区同步：只在查找文本变化或修订号变化时克隆并重搜。
    pub fn sync(&mut self, buffer: &str, revision: u64) {
        if !self.open {
            return;
        }
        if self.searched_revision == Some(revision) && self.searched_query == self.query {
            return;
        }
        if self.searched_query != self.query {
            self.current = None;
        }
        self.search_buffer.clear();
        self.search_buffer.push_str(buffer);
        self.searched_query = self.query.clone();
        self.searched_revision = Some(revision);
        self.refresh_matches();
    }

    fn refresh_matches(&mut self) {
        let old = self.current;
        self.matches.clear();
        if !self.query.is_empty() {
            let mut at = 0;
            while let Some(pos) = self.search_buffer[at..].find(&self.query) {
                let start = at + pos;
                let end = start + self.query.len();
                self.matches.push(start..end);
                at = end;
            }
        }
        self.current = if self.matches.is_empty() {
            None
        } else {
            Some(old.unwrap_or(0).min(self.matches.len() - 1))
        };
    }

    /// 状态文字：`第 i / n 个`；无匹配时“无匹配”；查找为空时不显示。
    pub fn label(&self) -> String {
        if !self.open || self.query.is_empty() {
            return String::new();
        }
        if self.matches.is_empty() {
            return "无匹配".to_owned();
        }
        format!(
            "第 {} / {} 个",
            self.current.unwrap_or(0) + 1,
            self.matches.len()
        )
    }

    /// 当前匹配的字节范围。
    pub fn current_range(&self) -> Option<Range<usize>> {
        self.current.and_then(|index| self.matches.get(index).cloned())
    }

    /// 跳到下一个（`backwards=false`）或上一个（`true`）匹配，返回新当前范围。
    pub fn step(&mut self, backwards: bool) -> Option<Range<usize>> {
        if self.matches.is_empty() {
            self.current = None;
            return None;
        }
        let count = self.matches.len();
        let current = self.current.unwrap_or(0);
        let next = if backwards {
            (current + count - 1) % count
        } else {
            (current + 1) % count
        };
        self.current = Some(next);
        self.matches.get(next).cloned()
    }
}

/// 查找条一帧的界面交互结果。
#[derive(Debug, Default)]
struct FindUi {
    next: bool,
    prev: bool,
    replace: bool,
    replace_all: bool,
    close: bool,
    query_focused: bool,
    replace_focused: bool,
}

/// 编辑器界面侧状态（放在 UI 层：保存调度用到 cpui 的 `Waker`，不能放进编排层）。
#[derive(Debug)]
pub struct EditorUi {
    /// 当前正等待到点唤醒的线程对应的到点时刻（`None` 表示没有等待中的线程）。
    pub wake_due: Option<Instant>,
    /// 已启动的唤醒线程计数（测试用）。
    pub scheduled_count: u64,
    /// 查找条状态。
    pub find: FindState,
    /// Ctrl+S 请求本帧之后统一落盘正文、文档属性与项目属性（由顶层 `DnxApp` 消费）。
    pub flush_requested: bool,
    /// 唤醒代际：每次排程或取消都加一；睡醒的线程发现代际已变就不再唤醒（被取消）。
    wake_generation: Arc<AtomicU64>,
}

impl Default for EditorUi {
    fn default() -> Self {
        Self {
            wake_due: None,
            scheduled_count: 0,
            find: FindState::default(),
            flush_requested: false,
            wake_generation: Arc::new(AtomicU64::new(0)),
        }
    }
}

impl EditorUi {
    /// 取消仍在睡的到点唤醒线程并清掉排程标记（S4.4 §3.2：`flush()` 之后或已无待保存目标时）。
    ///
    /// 代际加一后旧线程睡醒也不会再调用 `Waker::wake()`，因此取消之后可以立刻为新的到点
    /// 时刻重新排程，仍满足“同一时刻最多一个等待中的线程”。
    pub fn cancel_wake(&mut self) {
        self.wake_generation.fetch_add(1, Ordering::SeqCst);
        self.wake_due = None;
    }
}

// ---------------------------------------------------------------------------
// 色带范围校验
// ---------------------------------------------------------------------------

/// 把任意字节范围收敛成当前缓冲区内、两端都落在字符边界上的范围；不满足返回 `None`。
pub fn safe_range(range: Range<usize>, buffer: &str) -> Option<Range<usize>> {
    if range.start >= range.end || range.end > buffer.len() {
        return None;
    }
    if !buffer.is_char_boundary(range.start) || !buffer.is_char_boundary(range.end) {
        return None;
    }
    Some(range)
}

/// 把诊断跨度收敛成当前缓冲区内、两端都落在字符边界上的范围；不满足时返回 `None` 跳过色带。
pub fn safe_band_range(span: Span, buffer: &str) -> Option<Range<usize>> {
    safe_range(span.start..span.end, buffer)
}

/// 本帧的校验色带清单：warning 在前、error 在后（cpui `highlight` 按调用顺序绘制，后画的在上层，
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

// ---------------------------------------------------------------------------
// 快捷键改写（纯函数，便于单测）
// ---------------------------------------------------------------------------

fn clamp_char_boundary(buffer: &str, position: usize) -> usize {
    let mut position = position.min(buffer.len());
    while position > 0 && !buffer.is_char_boundary(position) {
        position -= 1;
    }
    position
}

/// 光标所在行的行首字节偏移。
pub fn line_start(buffer: &str, caret: usize) -> usize {
    let caret = caret.min(buffer.len());
    match buffer[..caret].rfind('\n') {
        Some(position) => position + 1,
        None => 0,
    }
}

/// 行首原有标题前缀范围：`#` 序列及紧随其后的一个空格；没有 `#` 时为空范围（插入点）。
fn heading_prefix(buffer: &str, start: usize) -> Range<usize> {
    let bytes = buffer.as_bytes();
    let mut end = start;
    while end < bytes.len() && bytes[end] == b'#' {
        end += 1;
    }
    if end > start && end < bytes.len() && bytes[end] == b' ' {
        end += 1;
    }
    start..end
}

/// Ctrl+1~4：把光标所在行设为 `level` 级标题。
/// 返回 `(替换范围, 替换文本, 新光标位置)`。
pub fn heading_edit(buffer: &str, caret: usize, level: usize) -> (Range<usize>, String, usize) {
    let caret = clamp_char_boundary(buffer, caret);
    let start = line_start(buffer, caret);
    let prefix = heading_prefix(buffer, start);
    let replacement = format!("{} ", "#".repeat(level.clamp(1, 4)));
    let new_prefix_len = replacement.len();
    let new_caret = if caret >= prefix.end {
        start + new_prefix_len + (caret - prefix.end)
    } else {
        start + new_prefix_len
    };
    (prefix, replacement, new_caret)
}

/// Ctrl+Shift+L：把光标所在行设为无序列表项（行首有 `- ` 则去掉，否则插入）。
/// 返回 `(替换范围, 替换文本, 新光标位置)`。
pub fn list_toggle_edit(buffer: &str, caret: usize) -> (Range<usize>, String, usize) {
    let caret = clamp_char_boundary(buffer, caret);
    let start = line_start(buffer, caret);
    if buffer[start..].starts_with("- ") {
        let new_caret = caret.saturating_sub(2).max(start);
        (start..start + 2, String::new(), new_caret)
    } else {
        let new_caret = caret + 2;
        (start..start, "- ".to_owned(), new_caret)
    }
}

/// Ctrl+B：有选区时用 `**` 包住（已包住则去掉外层），无选区时在光标处插入 `****`
/// 并把光标放到中间。返回 `(替换范围, 替换文本, 新选区范围)`。
pub fn bold_edit(buffer: &str, selection: Range<usize>) -> (Range<usize>, String, Range<usize>) {
    let start = clamp_char_boundary(buffer, selection.start);
    let end = clamp_char_boundary(buffer, selection.end.max(start));
    if start == end {
        return (start..start, "****".to_owned(), start + 2..start + 2);
    }
    let inner = &buffer[start..end];
    let wrapped = start >= 2
        && end + 2 <= buffer.len()
        && &buffer[start - 2..start] == "**"
        && &buffer[end..end + 2] == "**";
    if wrapped {
        let replacement = inner.to_owned();
        let new_start = start - 2;
        let new_end = new_start + replacement.len();
        (new_start..end + 2, replacement, new_start..new_end)
    } else {
        let replacement = format!("**{inner}**");
        let new_start = start + 2;
        let new_end = new_start + inner.len();
        (start..end, replacement, new_start..new_end)
    }
}

// ---------------------------------------------------------------------------
// 到点唤醒调度（S4.4 §3.2）
// ---------------------------------------------------------------------------

/// 起一个一次性线程：睡到 `due` 后调用 `waker.wake()`；期间代际已变（被取消或已重新排程）
/// 则什么都不做。线程只持有 `Waker`（Send + Sync）、延迟与代际计数。
fn spawn_wake_thread(waker: Waker, due: Instant, generation: Arc<AtomicU64>, token: u64) {
    let delay = due.saturating_duration_since(Instant::now());
    let _ = std::thread::Builder::new()
        .name("dnx-autosave-wake".to_owned())
        .spawn(move || {
            std::thread::sleep(delay);
            if generation.load(Ordering::SeqCst) == token {
                waker.wake();
            }
        });
}

/// 若存在待保存目标（正文 / 文档属性 / 项目属性中最早的到点时刻）且当前没有等待中的
/// 唤醒线程，则取 `ui.waker()` 排程一次到点唤醒（S4.4 §3.2、S4.5 §3.2 §3.3）。
///
/// 同一时刻最多一个等待中的线程：已有线程在睡时不再起第二个；等旧线程到点唤醒的下一帧
/// 清掉排程标记，如仍待保存（被再次改动推迟了到点时刻）再为新的到点时刻排程。已无待保存
/// 目标（`flush()` 或到点落盘之后）时取消仍在睡的线程并清掉排程标记。
pub fn schedule_wake_if_needed(ui: &mut Ui<'_>, editor_ui: &mut EditorUi, due: Option<Instant>) {
    let Some(due) = due else {
        if editor_ui.wake_due.is_some() {
            editor_ui.cancel_wake();
        }
        return;
    };
    let now = Instant::now();
    if let Some(scheduled) = editor_ui.wake_due {
        if now < scheduled {
            return;
        }
        editor_ui.wake_due = None;
    }
    let waker = ui.waker();
    let token = editor_ui.wake_generation.fetch_add(1, Ordering::SeqCst) + 1;
    editor_ui.wake_due = Some(due);
    editor_ui.scheduled_count = editor_ui.scheduled_count.wrapping_add(1);
    spawn_wake_thread(waker, due, editor_ui.wake_generation.clone(), token);
}

// ---------------------------------------------------------------------------
// 界面渲染
// ---------------------------------------------------------------------------

/// 渲染查找条（编辑区顶部，高 36）。Ctrl+F / Ctrl+H 打开，状态在 [`FindState`]。
fn show_find_bar(ui: &mut Ui<'_>, find: &mut FindState, tokens: &Tokens) -> FindUi {
    let mut result = FindUi::default();
    ui.row()
        .w_fill()
        .h(FIND_BAR_HEIGHT)
        .px(SPACE_3)
        .gap(SPACE_2)
        .items_center()
        .bg(tokens.surface_alt)
        .children(|ui| {
            ui.text("查找：")
                .text_size(TEXT_CAPTION)
                .text_color(tokens.text_muted);
            let query = ui
                .text_input(&mut find.query)
                .w(FIND_QUERY_WIDTH)
                .h(CONTROL_HEIGHT)
                .response();
            result.query_focused = query.focused();
            if find.focus_query {
                find.focus_query = false;
                ui.focus(&query);
            }
            if find.replace_mode {
                ui.text("替换为：")
                    .text_size(TEXT_CAPTION)
                    .text_color(tokens.text_muted);
                let replacement = ui
                    .text_input(&mut find.replacement)
                    .w(FIND_REPLACE_WIDTH)
                    .h(CONTROL_HEIGHT)
                    .response();
                result.replace_focused = replacement.focused();
            }
            if ui.button("上一个").small().clicked() {
                result.prev = true;
            }
            if ui.button("下一个").small().clicked() {
                result.next = true;
            }
            if find.replace_mode {
                if ui.button("替换").small().clicked() {
                    result.replace = true;
                }
                if ui.button("全部替换").small().clicked() {
                    result.replace_all = true;
                }
            }
            let label = find.label();
            if !label.is_empty() {
                ui.text(label)
                    .text_size(TEXT_CAPTION)
                    .text_color(tokens.text_muted);
            }
            if ui.button("关闭").small().clicked() {
                result.close = true;
            }
        });
    result
}

/// 渲染编辑区（查找条 + textarea + 校验状态栏），并处理快捷键、到点落盘与唤醒排程。
pub fn show_editor(
    ui: &mut Ui<'_>,
    session: &mut EditorSession,
    fonts: Option<&FontSet>,
    font_issue: Option<&FontIssue>,
    editor_ui: &mut EditorUi,
    tokens: &Tokens,
) -> EditorOutcome {
    let mut outcome = EditorOutcome::default();
    let now = Instant::now();
    if let Some(due) = editor_ui.wake_due
        && now >= due
    {
        editor_ui.wake_due = None;
    }

    // 1. 修订号缓存重算（首帧或变化后的首帧才真正计算）。
    if session.recompute(fonts) {
        outcome.recomputed = true;
    }

    // 2. 查找条搜索状态同步（只在查找文本或缓冲区修订号变化时重搜）。
    editor_ui.find.sync(&session.draft.buffer, session.draft.revision);

    // 3. 查找条界面（编辑区顶部，位于 textarea 之前）。
    let find_ui = if editor_ui.find.open {
        show_find_bar(ui, &mut editor_ui.find, tokens)
    } else {
        FindUi::default()
    };

    // 4. 色带：校验色带（warning 后 error）+ 查找匹配（全部 selected_bg、当前项 warning_bg 最上层）。
    let mut bands = band_plan(session, tokens);
    if editor_ui.find.open && !editor_ui.find.matches.is_empty() {
        let buffer = session.draft.buffer.as_str();
        let current = editor_ui.find.current;
        for (index, range) in editor_ui.find.matches.iter().enumerate() {
            if Some(index) == current {
                continue;
            }
            if let Some(range) = safe_range(range.clone(), buffer) {
                bands.push((range, tokens.selected_bg));
            }
        }
        if let Some(range) = editor_ui.find.current_range()
            && let Some(range) = safe_range(range, buffer)
        {
            bands.push((range, tokens.warning_bg));
        }
    }

    let mut input = ui
        .textarea(&mut session.draft.buffer)
        .w_fill()
        .h_fill()
        .autofocus();
    for (range, color) in bands {
        input = input.highlight(range, color);
    }
    let response = input.response();
    let focused = response.focused();

    // 5. 先前挂起的跳转 / 编程式替换（S4.3）。
    if let Some(span) = session.pending_jump.take()
        && let Some(range) = safe_band_range(span, session.draft.buffer.as_str())
    {
        // 大纲行是容器（不可聚焦），点击后焦点会离开编辑区；跳转时把焦点交还 textarea。
        ui.focus(&response);
        ui.select_text(&response, range);
    }
    if let Some((range, text)) = session.pending_replace.take() {
        let len = session.draft.buffer.len();
        let end = range.end.min(len);
        let start = range.start.min(end);
        ui.replace_text(&response, start..end, &text);
    }

    // 6. 查找条动作：回车下一个、Shift+回车上一个、Esc 关闭、替换 / 全部替换。
    if editor_ui.find.open {
        let mut enter_pressed = false;
        let mut escape_pressed = false;
        if find_ui.query_focused || find_ui.replace_focused {
            enter_pressed = ui.take_key(Key::Enter);
            escape_pressed = ui.take_key(Key::Escape);
        }
        let shift = ui.input().shift;
        if escape_pressed || find_ui.close {
            editor_ui.find.close();
        } else {
            let backwards = find_ui.prev || (enter_pressed && shift);
            let forwards = find_ui.next || (enter_pressed && !shift);
            if backwards && !forwards {
                if let Some(range) = editor_ui.find.step(true) {
                    ui.select_text(&response, range);
                }
            } else if forwards && !backwards {
                if let Some(range) = editor_ui.find.step(false) {
                    ui.select_text(&response, range);
                }
            }
            if find_ui.replace
                && let Some(range) = editor_ui.find.current_range()
                && let Some(range) = safe_range(range, session.draft.buffer.as_str())
            {
                let replacement = editor_ui.find.replacement.clone();
                ui.replace_text(&response, range, &replacement);
            }
            if find_ui.replace_all {
                let replacement = editor_ui.find.replacement.clone();
                let matches: Vec<Range<usize>> = editor_ui
                    .find
                    .matches
                    .iter()
                    .rev()
                    .cloned()
                    .collect();
                // 从后向前逐个替换，前面的范围不会因后面的替换而失效。
                for range in matches {
                    if let Some(range) = safe_range(range, session.draft.buffer.as_str()) {
                        ui.replace_text(&response, range, &replacement);
                    }
                }
            }
        }
    }

    // 7. 快捷键（只在编辑区有焦点时处理；每次改写经 ui.replace_text，独立撤销步）。
    if focused {
        if ui.shortcut_pressed(Shortcut::command('s')) {
            editor_ui.flush_requested = true;
            ui.request_repaint();
        }
        if ui.shortcut_pressed(Shortcut::command('f')) {
            editor_ui.find.open_find();
            ui.request_repaint();
        }
        if ui.shortcut_pressed(Shortcut::command('h')) {
            editor_ui.find.open_replace();
            ui.request_repaint();
        }
        if ui.shortcut_pressed(Shortcut::command('b'))
            && let Some(selection) = ui.text_selection(&response)
        {
            let (range, replacement, new_selection) =
                bold_edit(&session.draft.buffer, selection.range());
            ui.replace_text(&response, range, &replacement);
            ui.select_text(&response, new_selection);
        }
        for (level, key) in [(1usize, '1'), (2, '2'), (3, '3'), (4, '4')] {
            if ui.shortcut_pressed(Shortcut::command(key)) {
                let caret = ui.text_selection(&response)
                    .map(|selection| selection.caret)
                    .unwrap_or(0);
                let (range, replacement, new_caret) =
                    heading_edit(&session.draft.buffer, caret, level);
                ui.replace_text(&response, range, &replacement);
                ui.select_text(&response, new_caret..new_caret);
            }
        }
        if ui.shortcut_pressed(Shortcut::command('l').shift()) {
            let caret = ui.text_selection(&response)
                .map(|selection| selection.caret)
                .unwrap_or(0);
            let (range, replacement, new_caret) =
                list_toggle_edit(&session.draft.buffer, caret);
            ui.replace_text(&response, range, &replacement);
            ui.select_text(&response, new_caret..new_caret);
        }
    }

    // 8. 缓冲区变化：修订号 +1、进入 400 ms 防抖、立即按新修订号重算。
    if response.changed() {
        session.draft.touch();
        outcome.changed = true;
        session.mark_dirty(Instant::now());
        if session.recompute(fonts) {
            outcome.recomputed = true;
        }
    }

    // 9. 到点唤醒由顶层 `DnxApp` 在本帧外壳渲染后按三类保存目标统一排程（S4.5）。

    // 10. 回写光标/选区，供大纲高亮与后续步骤使用。
    if let Some(selection) = ui.text_selection(&response) {
        session.caret = Some(selection.caret);
        session.selection = Some(selection.range());
    }

    // 11. 底部校验状态栏（text_caption）：字体可用时显示错误/警告计数与首条诊断；
    //     字体不可用时以“字体未配置/字体配置异常：缺字检查未启用”开头（S5.8 §3.2）。
    let status_text = session.draft.status_text_with_font(font_issue);
    let status_color = if session.draft.error_count() > 0 {
        tokens.error
    } else if session.draft.warning_count() > 0 || font_issue.is_some() {
        tokens.warning
    } else {
        tokens.text_muted
    };
    ui.row()
        .w_fill()
        .pt(SPACE_2)
        .px(SPACE_3)
        .children(|ui| {
            ui.text(status_text)
                .text_size(TEXT_CAPTION)
                .text_color(status_color);
        });

    outcome
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::time::Duration;
    use std::sync::atomic::{AtomicBool, Ordering};

    #[test]
    fn safe_band_range_skips_out_of_bounds_empty_and_non_boundary_ranges() {
        let buffer = "甲".repeat(3); // 9 字节，每字符 3 字节
        assert_eq!(safe_band_range(Span { start: 0, end: 3 }, &buffer), Some(0..3));
        assert_eq!(safe_band_range(Span { start: 3, end: 6 }, &buffer), Some(3..6));
        assert_eq!(safe_band_range(Span { start: 0, end: 12 }, &buffer), None);
        assert_eq!(safe_band_range(Span { start: 10, end: 12 }, &buffer), None);
        assert_eq!(safe_band_range(Span { start: 1, end: 3 }, &buffer), None);
        assert_eq!(safe_band_range(Span { start: 0, end: 2 }, &buffer), None);
        assert_eq!(safe_band_range(Span { start: 3, end: 3 }, &buffer), None);
        assert_eq!(safe_band_range(Span { start: 6, end: 3 }, &buffer), None);
    }

    #[test]
    fn find_state_searches_on_query_change_and_steps_cyclically() {
        let buffer = "目标 一 目标 二 目标";
        let mut find = FindState::default();
        find.open_find();
        find.query = "目标".to_owned();
        find.sync(buffer, 1);
        assert_eq!(find.matches.len(), 3);
        assert_eq!(find.current, Some(0));
        assert_eq!(find.label(), "第 1 / 3 个");

        assert_eq!(find.step(false), Some(find.matches[1].clone()));
        assert_eq!(find.step(false), Some(find.matches[2].clone()));
        assert_eq!(find.step(false), Some(find.matches[0].clone()), "循环回第一处");
        assert_eq!(find.step(true), Some(find.matches[2].clone()), "上一处循环到末尾");
        assert_eq!(find.label(), "第 3 / 3 个");

        find.query = "不存在".to_owned();
        find.sync(buffer, 1);
        assert!(find.matches.is_empty());
        assert_eq!(find.current, None);
        assert_eq!(find.label(), "无匹配");

        find.close();
        assert!(!find.open);
        assert!(find.matches.is_empty());
    }

    #[test]
    fn bold_edit_wraps_unwraps_and_handles_collapsed_caret() {
        // 选中 "甲乙" → 包住
        let (range, replacement, selection) = bold_edit("甲乙丙丁", 0..6);
        assert_eq!(range, 0..6);
        assert_eq!(replacement, "**甲乙**");
        assert_eq!(selection, 2..8);

        // 已包住 → 去掉外层 **
        let (range, replacement, selection) = bold_edit("**甲乙**丙丁", 2..8);
        assert_eq!(range, 0..10);
        assert_eq!(replacement, "甲乙");
        assert_eq!(selection, 0..6);

        // 无选区 → 插入 **** 并把光标放到中间
        let (range, replacement, selection) = bold_edit("正文", 3..3);
        assert_eq!(range, 3..3);
        assert_eq!(replacement, "****");
        assert_eq!(selection, 5..5);
    }

    #[test]
    fn heading_and_list_edits_rewrite_line_prefix_and_restore_caret() {
        // # 标题 → ## 标题（光标在标题文字中、字符边界上）
        let (range, replacement, new_caret) = heading_edit("# 标题", 5, 2);
        assert_eq!(range, 0..2);
        assert_eq!(replacement, "## ");
        assert_eq!(&format!("{}{}", replacement, &"# 标题"[range.end..]), "## 标题");
        assert_eq!(new_caret, 6, "光标保持在标题文字内相对位置");

        // 无前缀行 → 插入 ### 前缀
        let (range, replacement, new_caret) = heading_edit("正文", 3, 3);
        assert_eq!(range, 0..0);
        assert_eq!(replacement, "### ");
        assert_eq!(new_caret, 7);

        // 多行文档：只改光标所在行
        let buffer = "# 一\n正文二\n";
        let caret = buffer.find("正文二").unwrap() + 3;
        let (range, replacement, _) = heading_edit(buffer, caret, 2);
        assert_eq!(range, 6..6, "只替换第二行行首（“一”占 3 字节）");
        assert_eq!(replacement, "## ");

        // Ctrl+Shift+L：插入 - 再触发移除
        let (range, replacement, new_caret) = list_toggle_edit("条目", 3);
        assert_eq!(range, 0..0);
        assert_eq!(replacement, "- ");
        assert_eq!(new_caret, 5);
        let (range, replacement, new_caret) = list_toggle_edit("- 条目", 5);
        assert_eq!(range, 0..2);
        assert_eq!(replacement, "");
        assert_eq!(new_caret, 3);
    }

    #[test]
    fn spawn_wake_thread_sleeps_then_wakes_waker() {
        let woken = Arc::new(AtomicBool::new(false));
        let flag = woken.clone();
        let waker = Waker::new(move || flag.store(true, Ordering::SeqCst));
        let generation = Arc::new(AtomicU64::new(1));
        let started = Instant::now();
        spawn_wake_thread(
            waker,
            Instant::now() + Duration::from_millis(60),
            generation.clone(),
            1,
        );
        assert!(!woken.load(Ordering::SeqCst), "到点前不应提前唤醒");
        let deadline = started + Duration::from_secs(2);
        while !woken.load(Ordering::SeqCst) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(woken.load(Ordering::SeqCst), "一次性线程到点后应调用 Waker::wake");
        assert!(
            started.elapsed() >= Duration::from_millis(55),
            "唤醒应在到点之后发生"
        );
    }

    #[test]
    fn cancelled_wake_thread_does_not_wake_waker() {
        let woken = Arc::new(AtomicBool::new(false));
        let flag = woken.clone();
        let waker = Waker::new(move || flag.store(true, Ordering::SeqCst));
        let generation = Arc::new(AtomicU64::new(1));
        let due = Instant::now() + Duration::from_millis(60);
        spawn_wake_thread(waker, due, generation.clone(), 1);
        // 排程之后被取消（flush 或重新排程）：代际加一，旧线程睡醒后不再唤醒。
        generation.fetch_add(1, Ordering::SeqCst);
        std::thread::sleep(Duration::from_millis(200));
        assert!(
            !woken.load(Ordering::SeqCst),
            "被取消的唤醒线程不应再调用 Waker::wake"
        );
    }

    #[test]
    fn cancel_wake_clears_schedule_and_bumps_generation() {
        let mut editor_ui = EditorUi {
            wake_due: Some(Instant::now() + Duration::from_millis(400)),
            ..EditorUi::default()
        };
        let before = editor_ui.wake_generation.load(Ordering::SeqCst);
        editor_ui.cancel_wake();
        assert_eq!(editor_ui.wake_due, None, "取消后不应再有排程标记");
        assert_eq!(
            editor_ui.wake_generation.load(Ordering::SeqCst),
            before + 1,
            "取消应推进代际，使仍在睡的线程失效"
        );
    }
}
