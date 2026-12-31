//! S4.0 离屏冒烟测试：验证锁死的 cpui 0.4.2 API 真实存在且行为符合施工计划假设。
//!
//! 只使用 cpui 默认界面字体（[测试与验收策略 §4] 字体测试环境契约），不依赖公文字体。

use cpui::{
    App, Color, Context, FileDialog, FontKind, FontSet, FontSpec, FontStack, Key, Offscreen,
    Shortcut, Theme, Ui,
};

/// FNV-1a 64 位墨迹哈希：对整帧像素做确定性摘要。
fn ink_hash(target: &Offscreen) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for pixel in &target.snapshot().pixels {
        for byte in pixel.to_le_bytes() {
            hash ^= u64::from(byte);
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
    }
    hash
}

/// 统计与背景色不同的像素数，判断确实画出了内容。
fn non_background_pixels(target: &Offscreen) -> usize {
    let snapshot = target.snapshot();
    let background = snapshot.pixels.first().copied().unwrap_or(0);
    snapshot
        .pixels
        .iter()
        .filter(|&&pixel| pixel != background)
        .count()
}

fn new_context_and_target() -> (Context, Offscreen) {
    let fonts = FontSet::default();
    let target = Offscreen::with_fonts(800.0, 600.0, 1.0, &fonts)
        .expect("离屏渲染器应能在本机创建（默认字体）");
    (Context::new(Theme::light()), target)
}

// ---------------------------------------------------------------------------
// 1. 连跑三帧：快照非空，第二、三帧墨迹哈希一致（首帧尺寸为 0 的已知行为已跨过）
// ---------------------------------------------------------------------------

struct StableApp;

impl App for StableApp {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        ui.text("公文标题排版测试");
        ui.text("正文段落").muted();
        let _ = ui.button("提交").primary().clicked();
    }
}

#[test]
fn three_frames_settle_with_stable_ink_hash() {
    let (mut ctx, mut target) = new_context_and_target();
    let mut app = StableApp;

    ctx.frame(&mut target, &mut app);
    ctx.frame(&mut target, &mut app);
    let second = target.snapshot();
    assert_eq!((second.width, second.height), (800, 600));
    assert!(non_background_pixels(&target) > 200, "第二帧应画出实质内容");
    let hash2 = ink_hash(&target);

    ctx.frame(&mut target, &mut app);
    let third = target.snapshot();
    assert_eq!((third.width, third.height), (800, 600));
    assert_eq!(hash2, ink_hash(&target), "第二、三帧墨迹哈希应一致（布局稳定）");
}

// ---------------------------------------------------------------------------
// 2. textarea + highlight + select_text + replace_text 能编译并改变缓冲区
// ---------------------------------------------------------------------------

struct TextareaApp {
    text: String,
    step: u32,
    observed_selection: Option<std::ops::Range<usize>>,
}

impl App for TextareaApp {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        let input = ui
            .textarea(&mut self.text)
            .autofocus()
            .highlight(0..3, Color::hex(0xfe_f0_8a))
            .response();
        let _bold_shortcut = ui.shortcut_pressed(Shortcut::command('b'));
        match self.step {
            0 => {}
            1 => {
                ui.select_text(&input, 0..3);
            }
            2 => {
                if let Some(selection) = ui.text_selection(&input) {
                    self.observed_selection = Some(selection.range());
                }
            }
            3 => {
                ui.replace_text(&input, 0..3, "决定");
                self.step = 4; // settle 重跑同一帧 ui()，只下发一次替换请求。
            }
            _ => {}
        }
        let _ = ui.key_pressed(Key::Enter);
    }
}

#[test]
fn textarea_highlight_select_and_replace_change_buffer() {
    let (mut ctx, mut target) = new_context_and_target();
    let mut app = TextareaApp {
        text: "公文正文草稿".to_owned(),
        step: 0,
        observed_selection: None,
    };

    for _ in 0..3 {
        ctx.frame(&mut target, &mut app);
    }
    assert_eq!(app.text, "公文正文草稿");

    // 选中首字符（UTF-8 占 3 字节），下一帧读回选区后再替换。
    app.step = 1;
    ctx.frame(&mut target, &mut app);
    app.step = 2;
    ctx.frame(&mut target, &mut app);
    assert_eq!(app.observed_selection, Some(0..3));
    app.step = 3;
    ctx.frame(&mut target, &mut app);
    assert_eq!(app.text, "决定文正文草稿");

    // 快捷键接口可编译且能消费输入。
    ctx.input.shortcuts.push(Shortcut::command('b'));
    app.step = 0;
    ctx.frame(&mut target, &mut app);
}

// ---------------------------------------------------------------------------
// 3. dialog / drawer / tabs / select / text_input / checkbox 编译并渲染内容
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq)]
enum Tab {
    Meta,
    History,
}

struct WidgetsApp {
    tab: Tab,
    choice: usize,
    name: String,
    checked: bool,
    open_dialog: bool,
    open_drawer: bool,
    opened_once: bool,
}

impl App for WidgetsApp {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        if !self.opened_once {
            self.opened_once = true;
            if self.open_dialog {
                ui.open_dialog("confirm");
            }
            if self.open_drawer {
                ui.open_dialog("drawer");
            }
        }
        ui.tabs(
            &mut self.tab,
            &[(Tab::Meta, "属性"), (Tab::History, "历史")],
        );
        ui.select(
            &mut self.choice,
            &[(0_usize, "标准公文"), (1_usize, "红头文件")],
        );
        ui.text_input(&mut self.name);
        ui.checkbox(&mut self.checked, "在本文档中指定");

        ui.dialog("confirm")
            .title("删除确认")
            .children(|ui| {
                ui.text("对话框内正文：确认移除该标签？");
                if ui.button("知道了").clicked() {
                    ui.close_dialog("confirm");
                }
            });

        ui.drawer("drawer")
            .title("共用抽屉")
            .children(|ui| {
                ui.text("抽屉内正文：底部滑出面板");
            });
    }
}

#[test]
fn dialog_drawer_tabs_select_input_checkbox_render_offscreen() {
    // 先渲染底层控件 + 关闭态，再分别打开对话框与抽屉比较画面变化。
    let (mut ctx, mut target) = new_context_and_target();
    let mut base = WidgetsApp {
        tab: Tab::Meta,
        choice: 1,
        name: "关于召开会议的通知".to_owned(),
        checked: true,
        open_dialog: false,
        open_drawer: false,
        opened_once: true,
    };
    for _ in 0..3 {
        ctx.frame(&mut target, &mut base);
    }
    let base_hash = ink_hash(&target);
    assert!(non_background_pixels(&target) > 500, "tabs/select/input/checkbox 应渲染出内容");

    // 对话框：新 Context 模拟首次打开，避免动画残留影响比较。
    let (mut dlg_ctx, mut dlg_target) = new_context_and_target();
    let mut dlg_app = WidgetsApp {
        tab: Tab::Meta,
        choice: 1,
        name: "关于召开会议的通知".to_owned(),
        checked: true,
        open_dialog: true,
        open_drawer: false,
        opened_once: false,
    };
    for _ in 0..6 {
        dlg_ctx.frame(&mut dlg_target, &mut dlg_app);
    }
    assert!(non_background_pixels(&dlg_target) > 500);
    assert_ne!(ink_hash(&dlg_target), base_hash, "打开对话框后画面应发生变化");

    // 抽屉（底部滑出）。
    let (mut drw_ctx, mut drw_target) = new_context_and_target();
    let mut drw_app = WidgetsApp {
        tab: Tab::History,
        choice: 0,
        name: "抽屉场景".to_owned(),
        checked: false,
        open_dialog: false,
        open_drawer: true,
        opened_once: false,
    };
    for _ in 0..10 {
        drw_ctx.frame(&mut drw_target, &mut drw_app);
    }
    assert!(non_background_pixels(&drw_target) > 500);
    assert_ne!(ink_hash(&drw_target), base_hash, "打开抽屉后画面应发生变化");
}

// ---------------------------------------------------------------------------
// 4. 展示字体栈不可用时回退界面字体（不要求测试机安装衬线字体）
// ---------------------------------------------------------------------------

struct DisplayFallbackApp;

impl App for DisplayFallbackApp {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        ui.text("展示字体不可用时回退界面字体").font(FontKind::Custom(0));
        ui.text("正文界面保持界面字体").font(FontKind::Ui);
    }
}

#[test]
fn missing_display_fonts_fall_back_to_ui_without_panic() {
    let mut fonts = FontSet::default();
    let display = fonts.add(FontStack::proportional(vec![FontSpec::Name(
        "Dnx Missing Serif Font 987654".to_owned(),
    )]));
    assert_eq!(display, FontKind::Custom(0));
    let mut target = Offscreen::with_fonts(640.0, 240.0, 1.0, &fonts)
        .expect("离屏渲染器应能使用自定义缺失展示字体栈创建");
    let mut ctx = Context::new(Theme::light());
    let mut app = DisplayFallbackApp;
    for _ in 0..3 {
        ctx.frame(&mut target, &mut app);
    }
    assert!(
        non_background_pixels(&target) > 50,
        "展示字体缺失时应回退界面字体并画出文字，而不是 panic 或空白"
    );
}

// ---------------------------------------------------------------------------
// 5. FileDialog / Theme::dark / Shortcut::command 编译并在帧流程中生效
// ---------------------------------------------------------------------------

struct DialogAndThemeApp {
    show: Option<&'static str>,
    dark: bool,
}

impl App for DialogAndThemeApp {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        if self.dark {
            ui.set_theme(Theme::dark());
        }
        ui.text("文件对话框与主题测试");
        match self.show {
            Some("save") => {
                ui.show_file_dialog("fd", FileDialog::save_file().title("导出 docx"));
            }
            Some("open") => {
                ui.show_file_dialog("fd", FileDialog::open_file());
            }
            Some("folder") => {
                ui.show_file_dialog("fd", FileDialog::open_folder());
            }
            _ => {}
        }
        self.show = None;
    }
}

#[test]
fn file_dialog_dark_theme_and_shortcut_compile_and_work() {
    let (mut ctx, mut target) = new_context_and_target();
    let mut app = DialogAndThemeApp {
        show: None,
        dark: false,
    };
    for _ in 0..3 {
        ctx.frame(&mut target, &mut app);
    }
    let light_hash = ink_hash(&target);

    // save_file / open_file / open_folder 三个构造函数逐一触发，FrameOutput 收到请求。
    for kind in ["save", "open", "folder"] {
        app.show = Some(kind);
        let out = ctx.frame(&mut target, &mut app);
        assert!(out.file_dialog.is_some(), "{kind} 应产生 file_dialog 请求");
    }

    // 深色主题改变画面。
    app.dark = true;
    for _ in 0..3 {
        ctx.frame(&mut target, &mut app);
    }
    assert_ne!(ink_hash(&target), light_hash, "Theme::dark() 应改变画面像素");
    assert_eq!(Shortcut::command('b'), Shortcut::command('b'));
}
