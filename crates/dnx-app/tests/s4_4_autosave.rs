//! S4.4 离屏集成测试：防抖自动保存、保存不丢撤销历史（C-49）、快捷键、查找替换、
//! 关窗落盘与切换公文前落盘。

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime};

use cpui::{App, Color, Context, FontSet, Key, Offscreen, Shortcut, Theme, Window};
use dnx_app::autosave::{DEBOUNCE, SaveState};
use dnx_app::project;
use dnx_app::ui::theme::Tokens;
use dnx_app::ui::{AppStage, DnxApp};
use dnx_core::Span;
use dnx_font::{FontConfig, FontFaceIndices, LoadedFont, registered_names};

fn color_to_argb(color: Color) -> u32 {
    let r = (color.r * 255.0).round().clamp(0.0, 255.0) as u32;
    let g = (color.g * 255.0).round().clamp(0.0, 255.0) as u32;
    let b = (color.b * 255.0).round().clamp(0.0, 255.0) as u32;
    (0xFF << 24) | (r << 16) | (g << 8) | b
}

fn count_pixels_of(target: &Offscreen, argb: u32) -> usize {
    target
        .snapshot()
        .pixels
        .iter()
        .filter(|&&pixel| pixel == argb)
        .count()
}

fn new_context_and_target(theme: Theme) -> (Context, Offscreen) {
    let fonts = FontSet::default();
    let target = Offscreen::with_fonts(1280.0, 800.0, 1.0, &fonts).expect("离屏渲染器应可创建");
    (Context::new(theme), target)
}

fn frame_n(ctx: &mut Context, target: &mut Offscreen, app: &mut DnxApp, n: usize) {
    for _ in 0..n {
        ctx.frame(target, app);
    }
}

fn all_text_contains(ctx: &Context, needle: &str) -> bool {
    let tree = ctx.accessibility();
    tree.nodes.iter().any(|(_, n)| {
        n.label().unwrap_or("").contains(needle) || n.value().unwrap_or("").contains(needle)
    })
}

fn find_exact_text_rect(ctx: &Context, exact: &str) -> Option<(f32, f32, f32, f32)> {
    let tree = ctx.accessibility();
    for (_, node) in &tree.nodes {
        let label = node.label().unwrap_or("");
        let value = node.value().unwrap_or("");
        if (label == exact || value == exact)
            && let Some(r) = node.bounds()
            && r.width() > 0.0
            && r.height() > 0.0
        {
            return Some((r.x0 as f32, r.y0 as f32, r.x1 as f32, r.y1 as f32));
        }
    }
    None
}

fn click_at(ctx: &mut Context, target: &mut Offscreen, app: &mut DnxApp, x: f32, y: f32) {
    ctx.input.pointer = Some((x, y));
    ctx.input.down = true;
    ctx.input.pressed = true;
    ctx.frame(target, app);
    ctx.input.down = false;
    ctx.input.pressed = false;
    ctx.input.released = true;
    ctx.frame(target, app);
    ctx.input.released = false;
    ctx.input.pointer = None;
}

fn click_text(ctx: &mut Context, target: &mut Offscreen, app: &mut DnxApp, exact: &str) {
    let rect = find_exact_text_rect(ctx, exact)
        .unwrap_or_else(|| panic!("可访问性树里应能找到 `{exact}`"));
    click_at(
        ctx,
        target,
        app,
        (rect.0 + rect.2) / 2.0,
        (rect.1 + rect.3) / 2.0,
    );
}

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let seq = SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("dnx-s4_4-{}-{seq}-{tag}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn join(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.0).ok();
    }
}

/// 字体测试环境契约：动态挑覆盖中文且家族名在系统注册显示名里的字体文件。
fn write_valid_fonts(dir: &TempDir) -> PathBuf {
    let windir = std::env::var("WINDIR").unwrap_or_else(|_| r"C:\Windows".to_string());
    let font_dir = PathBuf::from(windir).join("Fonts");
    let registered = registered_names().expect("GDI 字体枚举应可用");
    let mut files: Vec<PathBuf> = std::fs::read_dir(&font_dir)
        .unwrap_or_else(|e| panic!("读不到系统字体目录 {}：{e}", font_dir.display()))
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| {
            matches!(
                p.extension()
                    .and_then(|s| s.to_str())
                    .map(str::to_ascii_lowercase)
                    .as_deref(),
                Some("ttf" | "ttc" | "otf")
            )
        })
        .collect();
    files.sort();
    let font_path = files
        .iter()
        .find(|path| {
            let Ok(font) = LoadedFont::open(path) else {
                return false;
            };
            "公文标题正文".chars().all(|c| font.covers(c))
                && font.family_names().iter().any(|candidate| {
                    registered
                        .iter()
                        .any(|name| name.eq_ignore_ascii_case(candidate))
                })
        })
        .cloned()
        .expect("系统字体目录中找不到覆盖中文且注册名匹配的字体（字体测试环境契约要求明确失败）");
    let config = FontConfig {
        xiao_biao_song: font_path.clone(),
        fang_song: font_path.clone(),
        hei_ti: font_path.clone(),
        kai_ti: font_path.clone(),
        song_ti: font_path,
        ext_b: None,
        face_indices: FontFaceIndices::default(),
    };
    let fonts_toml = dir.join("fonts.toml");
    dnx_doc::save_font_config(&fonts_toml, &config).expect("写 fonts.toml");
    fonts_toml
}

fn body_path(root: &Path, doc_id: &str) -> PathBuf {
    root.join("docs").join(doc_id).join("正文.md")
}

fn read_body(root: &Path, doc_id: &str) -> String {
    std::fs::read_to_string(body_path(root, doc_id)).expect("读 正文.md")
}

struct Fixture {
    _dir: TempDir,
    root: PathBuf,
    doc_id: String,
    app: DnxApp,
    ctx: Context,
    target: Offscreen,
}

fn open_fixture(tag: &str, body: &str) -> Fixture {
    let dir = TempDir::new(tag);
    let fonts_toml = write_valid_fonts(&dir);
    let settings = dir.join("ui.toml");
    let root = dir.join("项目");
    project::create_project(&root, "测试项目", &settings).expect("建项目");
    let doc_id = project::create_document(&root, "测试公文", SystemTime::now()).expect("建公文");
    std::fs::write(body_path(&root, &doc_id), body).unwrap();

    let mut app = DnxApp::new(settings, fonts_toml, dir.join("templates"));
    assert_eq!(app.stage, AppStage::Shell);
    let (mut ctx, mut target) = new_context_and_target(app.cpui_theme());
    app.open_project_from_library(&root).expect("打开项目");
    let first_doc = app
        .workspace
        .as_ref()
        .expect("已打开工作区")
        .documents
        .iter()
        .find_map(|e| e.doc_id().map(str::to_owned))
        .expect("应有一份可读公文");
    app.open_document_in_current_project(&first_doc).expect("打开第一份公文");
    frame_n(&mut ctx, &mut target, &mut app, 6);
    assert!(app.editor.is_some(), "打开项目后应加载公文到编辑会话");
    assert_eq!(app.editor.as_ref().unwrap().doc_id, doc_id);
    Fixture {
        _dir: dir,
        root,
        doc_id,
        app,
        ctx,
        target,
    }
}

impl Fixture {
    fn buffer(&self) -> String {
        self.app.editor.as_ref().expect("编辑会话").draft.buffer.clone()
    }

    fn save_state(&self) -> SaveState {
        self.app.editor.as_ref().expect("编辑会话").save_state().clone()
    }

    fn save_count(&self) -> u64 {
        self.app.editor.as_ref().expect("编辑会话").autosave.save_count()
    }

    fn selection(&self) -> Option<std::ops::Range<usize>> {
        self.app.editor.as_ref().expect("编辑会话").selection.clone()
    }

    fn click_editor(&mut self) {
        // 点在编辑区下方空白处：光标落到正文末尾
        click_at(&mut self.ctx, &mut self.target, &mut self.app, 600.0, 620.0);
        frame_n(&mut self.ctx, &mut self.target, &mut self.app, 2);
    }

    fn type_text(&mut self, text: &str) {
        self.ctx.input.text.push_str(text);
        self.ctx.frame(&mut self.target, &mut self.app);
        self.ctx.input.text.clear();
    }

    fn press_shortcut(&mut self, shortcut: Shortcut) {
        self.ctx.input.shortcuts.push(shortcut);
        self.ctx.frame(&mut self.target, &mut self.app);
        self.ctx.input.shortcuts.clear();
    }

    fn press_key(&mut self, key: Key) {
        self.ctx.input.keys.push(key);
        self.ctx.frame(&mut self.target, &mut self.app);
        self.ctx.input.keys.clear();
    }
}

#[test]
fn autosave_preserves_undo_history_c49() {
    let mut fx = open_fixture("c49", "");
    fx.click_editor();

    // 第一段文字
    fx.type_text("第一段");
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 2);
    assert_eq!(fx.buffer(), "第一段");

    // 间隔 >1 秒（cpui 连续键入 <1s 合并为一步）让第二段成为独立撤销步；
    // 等待期间第一段的 400ms 防抖会先自然落盘（这也是自动保存应有的行为）。
    std::thread::sleep(Duration::from_millis(1050));
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 2);
    assert_eq!(
        read_body(&fx.root, &fx.doc_id),
        "第一段",
        "第一段到点后应先落盘"
    );
    assert_eq!(fx.save_state(), SaveState::Clean);
    assert!(all_text_contains(&fx.ctx, "已保存"), "顶栏应显示已保存");

    fx.type_text("第二段");
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 2);
    let before_save = fx.buffer();
    assert_eq!(before_save, "第一段第二段");
    assert_eq!(
        read_body(&fx.root, &fx.doc_id),
        "第一段",
        "第二段未到点前磁盘不应变化"
    );

    // 到点唤醒后渲染一帧：磁盘等于缓冲区
    std::thread::sleep(Duration::from_millis(450));
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 3);
    assert_eq!(
        read_body(&fx.root, &fx.doc_id),
        before_save,
        "到点落盘后 正文.md 应等于缓冲区"
    );
    assert_eq!(fx.save_state(), SaveState::Clean);
    assert_eq!(fx.save_count(), 2, "两段各触发一次落盘");
    assert!(all_text_contains(&fx.ctx, "已保存"), "顶栏应显示已保存");

    // 注入 Undo：保存不改写缓冲区、不清空撤销历史（C-49）
    fx.press_key(Key::Undo);
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 3);
    assert_eq!(fx.buffer(), "第一段", "第一次 Undo 应只回退第二段");

    // 连续 Undo 仍能逐步回退
    fx.press_key(Key::Undo);
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 3);
    assert_eq!(fx.buffer(), "", "第二次 Undo 应回退第一段");
}

#[test]
fn continuous_typing_within_debounce_writes_once_with_final_text() {
    let mut fx = open_fixture("debounce-once", "初始内容");
    fx.click_editor();

    let started = Instant::now();
    for i in 0..10 {
        fx.type_text(&format!("第{i}段"));
        if i == 0 {
            assert_eq!(
                fx.app.editor_ui.scheduled_count, 1,
                "首次改动应排程一个唤醒线程"
            );
        }
    }
    let elapsed = started.elapsed();
    assert!(
        elapsed < DEBOUNCE,
        "十次注入应在 400ms 防抖窗口内完成（实际 {elapsed:?}）"
    );
    assert_eq!(
        fx.app.editor_ui.scheduled_count, 1,
        "连续改动期间同一时刻最多一个等待中的唤醒线程"
    );
    assert_eq!(read_body(&fx.root, &fx.doc_id), "初始内容", "未到点磁盘不应变化");
    assert_eq!(fx.save_count(), 0, "未到点不应写盘");
    assert!(matches!(fx.save_state(), SaveState::Pending { .. }));
    assert!(all_text_contains(&fx.ctx, "保存中…"), "待保存期间顶栏显示保存中…");

    std::thread::sleep(Duration::from_millis(450));
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 3);

    let final_text = fx.buffer();
    assert!(final_text.starts_with("初始内容第0段"), "{final_text}");
    assert!(final_text.contains("第9段"));
    assert_eq!(read_body(&fx.root, &fx.doc_id), final_text, "到点后写入最终文本");
    assert_eq!(fx.save_count(), 1, "到点后只写一次盘");
    assert_eq!(fx.save_state(), SaveState::Clean);
    assert!(all_text_contains(&fx.ctx, "已保存"));
}

#[test]
fn ctrl_b_wraps_and_unwraps_selection_and_inserts_on_empty_selection() {
    let mut fx = open_fixture("ctrl-b", "甲乙丙丁");
    // 选中前两个字“甲乙”（6 字节）
    fx.app.editor.as_mut().unwrap().pending_jump = Some(Span { start: 0, end: 6 });
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 4);
    assert_eq!(fx.selection(), Some(0..6));

    fx.press_shortcut(Shortcut::command('b'));
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 4);
    assert_eq!(fx.buffer(), "**甲乙**丙丁", "Ctrl+B 应包住选区");
    assert_eq!(fx.selection(), Some(2..8), "选区保持在内层文字");

    fx.press_shortcut(Shortcut::command('b'));
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 4);
    assert_eq!(fx.buffer(), "甲乙丙丁", "再次 Ctrl+B 应去掉外层 **");
    assert_eq!(fx.selection(), Some(0..6));

    // 无选区：End 收拢到行尾，Ctrl+B 插入 **** 并把光标放在中间
    fx.press_key(Key::End);
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 3);
    assert_eq!(fx.selection(), Some(12..12));
    fx.press_shortcut(Shortcut::command('b'));
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 4);
    assert_eq!(fx.buffer(), "甲乙丙丁****");
    assert_eq!(fx.selection(), Some(14..14), "光标应在 **** 中间");
}

#[test]
fn ctrl_number_and_list_shortcuts_rewrite_current_line() {
    let mut fx = open_fixture("shortcuts-heading", "# 标题\n\n正文");
    // 光标放到首行标题文字中（选中 "# 标"，caret 落在第 5 字节）
    fx.app.editor.as_mut().unwrap().pending_jump = Some(Span { start: 0, end: 5 });
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 4);
    assert_eq!(fx.selection(), Some(0..5));

    fx.press_shortcut(Shortcut::command('2'));
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 4);
    assert_eq!(fx.buffer(), "## 标题\n\n正文", "Ctrl+2 应把行首设为 ## 标题");

    fx.press_shortcut(Shortcut::command('l').shift());
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 4);
    assert_eq!(fx.buffer(), "- ## 标题\n\n正文", "Ctrl+Shift+L 应加 - 前缀");

    fx.press_shortcut(Shortcut::command('l').shift());
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 4);
    assert_eq!(fx.buffer(), "## 标题\n\n正文", "再次 Ctrl+Shift+L 应去掉 - 前缀");
}

#[test]
fn find_bar_shows_matches_navigates_with_enter_and_replaces() {
    let mut fx = open_fixture("find-replace", "目标 一 目标 二 目标");
    fx.click_editor();
    let tokens = Tokens::light();
    let warning_bg = color_to_argb(tokens.warning_bg);
    assert_eq!(
        count_pixels_of(&fx.target, warning_bg),
        0,
        "打开查找前不应有 warning_bg 像素"
    );

    // Ctrl+H 打开替换模式查找条
    fx.press_shortcut(Shortcut::command('h'));
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 5);
    assert!(fx.app.editor_ui.find.open && fx.app.editor_ui.find.replace_mode);
    for label in ["查找：", "替换为：", "上一个", "下一个", "替换", "全部替换", "关闭"] {
        assert!(
            find_exact_text_rect(&fx.ctx, label).is_some(),
            "查找条应显示 `{label}`"
        );
    }

    // 查找输入框应已聚焦，直接键入查找词
    fx.type_text("目标");
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 4);
    assert_eq!(fx.app.editor_ui.find.query, "目标");
    assert_eq!(fx.app.editor_ui.find.matches.len(), 3);
    assert_eq!(
        fx.app.editor_ui.find.matches,
        vec![0..6, 11..17, 22..28],
        "三处匹配的字节范围"
    );
    assert!(all_text_contains(&fx.ctx, "第 1 / 3 个"));
    assert!(
        count_pixels_of(&fx.target, warning_bg) > 0,
        "当前匹配应画 warning_bg 色带"
    );

    // 回车两次到第 3 个，选区等于第三处范围
    fx.press_key(Key::Enter);
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 3);
    fx.press_key(Key::Enter);
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 3);
    assert_eq!(fx.app.editor_ui.find.current, Some(2));
    assert_eq!(fx.selection(), Some(22..28), "选区应等于第三处匹配范围");
    assert!(all_text_contains(&fx.ctx, "第 3 / 3 个"));

    // 设置替换文本并点击“替换”：第三处被替换，匹配数减一
    fx.app.editor_ui.find.replacement = "完成".to_owned();
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 2);
    click_text(&mut fx.ctx, &mut fx.target, &mut fx.app, "替换");
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 5);
    assert_eq!(fx.buffer(), "目标 一 目标 二 完成", "替换处文本应已更新");
    assert_eq!(fx.app.editor_ui.find.matches.len(), 2, "替换后匹配数应减一");
    assert!(all_text_contains(&fx.ctx, "第 2 / 2 个"));

    // “全部替换”：从后向前替换剩余两处，无匹配
    click_text(&mut fx.ctx, &mut fx.target, &mut fx.app, "全部替换");
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 6);
    assert_eq!(fx.buffer(), "完成 一 完成 二 完成");
    assert!(fx.app.editor_ui.find.matches.is_empty(), "全部替换后应无匹配");
    assert!(all_text_contains(&fx.ctx, "无匹配"));
    assert_eq!(
        count_pixels_of(&fx.target, warning_bg),
        0,
        "无匹配时不再画当前匹配色带"
    );

    click_text(&mut fx.ctx, &mut fx.target, &mut fx.app, "关闭");
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 3);
    assert!(!fx.app.editor_ui.find.open, "点关闭按钮应关闭查找条");
}

#[test]
fn close_requested_flushes_pending_changes_and_refuses_when_write_fails() {
    let mut fx = open_fixture("close", "初始");
    fx.click_editor();
    fx.type_text("改动");
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 2);
    assert!(matches!(fx.save_state(), SaveState::Pending { .. }));

    // 有待保存改动时触发关闭请求 → 落盘且返回 true
    assert!(fx.app.close_requested(Window::MAIN), "应先落盘并允许关窗");
    assert_eq!(read_body(&fx.root, &fx.doc_id), "初始改动");
    assert_eq!(fx.save_state(), SaveState::Clean);
    // Clean 状态再请求关闭：不写盘、返回 true
    let saves_after = fx.save_count();
    assert!(fx.app.close_requested(Window::MAIN));
    assert_eq!(fx.save_count(), saves_after);

    // 再产生待保存改动，然后让公文目录无法写（删除目录）→ 关闭被拒绝并显示原因
    fx.type_text("再改");
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 2);
    assert!(matches!(fx.save_state(), SaveState::Pending { .. }));
    std::fs::remove_dir_all(fx.root.join("docs").join(&fx.doc_id)).unwrap();
    assert!(
        !fx.app.close_requested(Window::MAIN),
        "落盘失败时应返回 false 不关窗"
    );
    assert!(matches!(fx.save_state(), SaveState::Failed { .. }));

    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 4);
    assert!(all_text_contains(&fx.ctx, "保存失败"), "顶栏应显示保存失败");
    assert!(
        all_text_contains(&fx.ctx, "正文.md"),
        "状态栏应显示带路径的失败原因"
    );
}

#[test]
fn ctrl_s_flushes_immediately_before_debounce_due() {
    let mut fx = open_fixture("ctrl-s", "初始");
    fx.click_editor();
    fx.type_text("保存");
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 2);
    assert!(matches!(fx.save_state(), SaveState::Pending { .. }));
    assert_eq!(read_body(&fx.root, &fx.doc_id), "初始", "尚未到点");

    fx.press_shortcut(Shortcut::command('s'));
    // Ctrl+S 当帧同步落盘
    assert_eq!(read_body(&fx.root, &fx.doc_id), "初始保存");
    assert_eq!(fx.save_state(), SaveState::Clean);
    assert_eq!(fx.save_count(), 1);
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 3);
    assert!(all_text_contains(&fx.ctx, "已保存"), "顶栏应显示已保存");
}

#[test]
fn switching_document_flushes_pending_body_and_blocks_on_failure() {
    let dir = TempDir::new("switch-flush");
    let fonts_toml = write_valid_fonts(&dir);
    let settings = dir.join("ui.toml");
    let root = dir.join("项目");
    project::create_project(&root, "切换项目", &settings).unwrap();
    let id_alpha = project::create_document(&root, "Alpha文档", SystemTime::now()).unwrap();
    let id_beta = project::create_document(&root, "Beta文档", SystemTime::now()).unwrap();
    std::fs::write(body_path(&root, &id_alpha), "初始A").unwrap();
    std::fs::write(body_path(&root, &id_beta), "初始B").unwrap();

    let mut app = DnxApp::new(settings, fonts_toml, dir.join("templates"));
    let (mut ctx, mut target) = new_context_and_target(app.cpui_theme());
    app.open_project_from_library(&root).expect("打开项目");
    let first_doc = app
        .workspace
        .as_ref()
        .expect("已打开工作区")
        .documents
        .iter()
        .find_map(|e| e.doc_id().map(str::to_owned))
        .expect("应有一份可读公文");
    app.open_document_in_current_project(&first_doc).expect("打开第一份公文");
    frame_n(&mut ctx, &mut target, &mut app, 6);
    // Alpha文档 按标题排序在前，打开项目时默认选中
    assert_eq!(app.editor.as_ref().unwrap().doc_id, id_alpha);

    // 在 Alpha 上改动（未到点）
    click_at(&mut ctx, &mut target, &mut app, 600.0, 620.0);
    ctx.input.text.push_str("A改");
    ctx.frame(&mut target, &mut app);
    ctx.input.text.clear();
    frame_n(&mut ctx, &mut target, &mut app, 2);
    assert_eq!(read_body(&root, &id_alpha), "初始A", "尚未落盘");

    // 点击公文滑出面板 Beta文档：切换前先 flush Alpha → 磁盘落盘并切到 Beta
    click_text(&mut ctx, &mut target, &mut app, "打开公文列表");
    frame_n(&mut ctx, &mut target, &mut app, 4);
    click_text(&mut ctx, &mut target, &mut app, "Beta文档");
    frame_n(&mut ctx, &mut target, &mut app, 6);
    assert_eq!(read_body(&root, &id_alpha), "初始AA改", "切换前应先落盘旧公文");
    assert_eq!(app.editor.as_ref().unwrap().doc_id, id_beta);
    assert_eq!(app.editor.as_ref().unwrap().draft.buffer, "初始B");
    assert!(
        app.writing_ui.left_panel.is_none(),
        "切换成功后滑出面板应关闭"
    );

    // 切回 Alpha（从磁盘载入已落盘内容），再改动，然后把其目录删掉 → 切换到 Beta 被阻止
    click_text(&mut ctx, &mut target, &mut app, "打开公文列表");
    frame_n(&mut ctx, &mut target, &mut app, 4);
    click_text(&mut ctx, &mut target, &mut app, "Alpha文档");
    frame_n(&mut ctx, &mut target, &mut app, 6);
    assert_eq!(app.editor.as_ref().unwrap().draft.buffer, "初始AA改");
    click_at(&mut ctx, &mut target, &mut app, 600.0, 620.0);
    ctx.input.text.push_str("再改");
    ctx.frame(&mut target, &mut app);
    ctx.input.text.clear();
    frame_n(&mut ctx, &mut target, &mut app, 2);
    std::fs::remove_dir_all(root.join("docs").join(&id_alpha)).unwrap();

    click_text(&mut ctx, &mut target, &mut app, "打开公文列表");
    frame_n(&mut ctx, &mut target, &mut app, 4);
    click_text(&mut ctx, &mut target, &mut app, "Beta文档");
    frame_n(&mut ctx, &mut target, &mut app, 4);
    assert_eq!(
        app.editor.as_ref().unwrap().doc_id, id_alpha,
        "落盘失败时不应切换公文"
    );
    assert_eq!(
        app.writing_ui.left_panel,
        Some(dnx_app::ui::editor_screen::LeftPanel::Docs),
        "切换失败时滑出面板应保持打开，草稿与当前公文不丢"
    );
    assert_eq!(app.sidebar_state.selected_doc.as_deref(), Some(id_alpha.as_str()));
    assert!(
        app.sidebar_state.status_bar.contains("保存失败"),
        "状态栏应显示失败原因: {}",
        app.sidebar_state.status_bar
    );
    assert!(matches!(app.editor.as_ref().unwrap().save_state(), SaveState::Failed { .. }));
    let _ = DEBOUNCE;
}
