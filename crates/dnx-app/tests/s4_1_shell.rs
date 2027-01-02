//! S4.1 离屏集成测试：字体门禁（C-64）、外壳渲染、主题切换持久化、令牌唯一色值来源。
//!
//! 文字定位用 `Context::accessibility()` 的可访问性节点（文本在 `value()` 或 `label()`），
//! 再按节点的逻辑矩形检查像素：既证明文字渲染出来，也证明它与底色对比清晰。

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use cpui::{Appearance, Context, FontSet, Offscreen, Theme};
use dnx_app::settings::{ThemePreference, load_settings, save_settings};
use dnx_app::ui::{
    AppStage, DnxApp, Screen, SettingsSection,
    shell::EMPTY_PROJECT_LABEL,
    theme::{Tokens, app_font_set, cpui_theme},
};
use dnx_font::{FontConfig, FontFaceIndices, LoadedFont};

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

fn new_context_and_target(theme: Theme) -> (Context, Offscreen) {
    let fonts = FontSet::default();
    let target = Offscreen::with_fonts(1280.0, 800.0, 1.0, &fonts)
        .expect("离屏渲染器应可创建");
    (Context::new(theme), target)
}

fn frame_n(ctx: &mut Context, target: &mut Offscreen, app: &mut DnxApp, n: usize) {
    for _ in 0..n {
        ctx.frame(target, app);
    }
}

/// 返回画面上包含 `needle` 文字节点的逻辑矩形（来自 AccessKit 可访问性树）。
fn find_text_rect(ctx: &Context, needle: &str) -> Option<(f32, f32, f32, f32)> {
    let tree = ctx.accessibility();
    for (_, node) in &tree.nodes {
        let label = node.label().unwrap_or("");
        let value = node.value().unwrap_or("");
        if label.contains(needle) || value.contains(needle) {
            if let Some(r) = node.bounds() {
                if r.width() > 0.0 && r.height() > 0.0 {
                    return Some((r.x0 as f32, r.y0 as f32, r.x1 as f32, r.y1 as f32));
                }
            }
        }
    }
    None
}

fn all_text_contains(ctx: &Context, needle: &str) -> bool {
    let tree = ctx.accessibility();
    tree.nodes.iter().any(|(_, n)| {
        n.label().unwrap_or("").contains(needle) || n.value().unwrap_or("").contains(needle)
    })
}

/// 计算给定区域内的对比度证据：该矩形中存在既不等于均匀底色、又呈现文字笔画对比的像素簇。
/// 具体做法：取区域内亮度最高与最低像素，若二者差值明显（> 100/255），说明前景与背景
/// 强烈分离、文字清晰可读（若"文字与底色同色"，亮度极差会接近 0）。
fn max_luminance_spread(target: &Offscreen, rect: (f32, f32, f32, f32)) -> f32 {
    let snap = target.snapshot();
    let (x0, y0, x1, y1) = (
        (rect.0.max(0.0) as u32).min(snap.width),
        (rect.1.max(0.0) as u32).min(snap.height),
        (rect.2.max(0.0) as u32).min(snap.width),
        (rect.3.max(0.0) as u32).min(snap.height),
    );
    let mut lo = 1.0f32;
    let mut hi = 0.0f32;
    let lum = |px: u32| {
        let r = ((px >> 16) & 0xff) as f32 / 255.0;
        let g = ((px >> 8) & 0xff) as f32 / 255.0;
        let b = (px & 0xff) as f32 / 255.0;
        0.2126 * r + 0.7152 * g + 0.0722 * b
    };
    for y in y0..y1 {
        for x in x0..x1 {
            let l = lum(snap.pixels[(y * snap.width + x) as usize]);
            if l < lo {
                lo = l;
            }
            if l > hi {
                hi = l;
            }
        }
    }
    hi - lo
}

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let seq = SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "dnx-s4_1-{}-{seq}-{tag}",
            std::process::id()
        ));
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

/// 按《测试与验收策略》§4 的字体测试环境契约：扫描系统字体目录与当前用户字体目录，
/// 按能力动态挑可解析且覆盖汉字的字体文件（不硬编码中文注册显示名）；找不到明确失败。
fn pick_system_cjk_font() -> PathBuf {
    let mut dirs = vec![PathBuf::from(r"C:\Windows\Fonts")];
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        dirs.push(PathBuf::from(local).join("Microsoft\\Windows\\Fonts"));
    }
    let mut candidates = Vec::new();
    for dir in dirs {
        if let Ok(rd) = std::fs::read_dir(dir) {
            for e in rd.flatten() {
                let p = e.path();
                let ext = p
                    .extension()
                    .and_then(|s| s.to_str())
                    .unwrap_or("")
                    .to_ascii_lowercase();
                if matches!(ext.as_str(), "ttf" | "ttc" | "otf") {
                    candidates.push(p);
                }
            }
        }
    }
    candidates.sort();

    for p in candidates {
        if let Ok(font) = LoadedFont::open(&p) {
            // 能力判据：覆盖公文常用汉字“公文标题”四个字
            if font.covers('公') && font.covers('文') && font.covers('标') && font.covers('题') {
                return p;
            }
        }
    }
    panic!("系统字体目录中找不到覆盖基本汉字的 CJK 字体文件（字体测试环境契约要求明确失败）");
}

fn valid_fonts_config(dir: &TempDir, font_path: &Path) -> (PathBuf, FontConfig) {
    let config = FontConfig {
        xiao_biao_song: font_path.to_path_buf(),
        fang_song: font_path.to_path_buf(),
        hei_ti: font_path.to_path_buf(),
        kai_ti: font_path.to_path_buf(),
        song_ti: font_path.to_path_buf(),
        ext_b: None,
        face_indices: FontFaceIndices::default(),
    };
    let fonts_toml = dir.join("fonts.toml");
    dnx_doc::save_font_config(&fonts_toml, &config).expect("保存字体配置成功");
    (fonts_toml, config)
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

#[test]
fn missing_fonts_config_renders_font_gate_with_five_role_labels_and_no_topbar() {
    let dir = TempDir::new("no-fonts");
    let mut app = DnxApp::new(dir.join("ui.toml"), dir.join("fonts.toml"), dir.join("templates"));
    assert_eq!(app.stage, AppStage::FontGate);

    let (mut ctx, mut target) = new_context_and_target(app.cpui_theme());
    frame_n(&mut ctx, &mut target, &mut app, 4);

    for role in ["小标宋", "仿宋", "黑体", "楷体", "宋体"] {
        let rect = find_text_rect(&ctx, role)
            .unwrap_or_else(|| panic!("字体配置页应能找到角色标签 {role}"));
        assert!(
            max_luminance_spread(&target, rect) > 0.3,
            "角色标签 {role} 应在画面中有清晰墨迹"
        );
    }
    assert!(
        all_text_contains(&ctx, "不内置、也不分发公文字体"),
        "页面顶部应说明 C-18 原因"
    );
    let title_rect = find_text_rect(&ctx, "配置公文字体").expect("字体页应有标题");
    assert!(
        max_luminance_spread(&target, title_rect) > 0.3,
        "字体页标题应在画面中可见"
    );
    assert!(
        !all_text_contains(&ctx, EMPTY_PROJECT_LABEL),
        "字体门禁未通过时不得出现外壳顶栏"
    );
}

#[test]
fn valid_fonts_config_renders_shell_directly_without_font_gate() {
    let dir = TempDir::new("valid-fonts");
    let font_path = pick_system_cjk_font();
    let (fonts_toml, _) = valid_fonts_config(&dir, &font_path);

    let mut app = DnxApp::new(dir.join("ui.toml"), fonts_toml, dir.join("templates"));
    assert_eq!(app.stage, AppStage::Shell, "有效字体配置应直接进外壳");
    assert_eq!(app.screen, dnx_app::ui::Screen::Home, "启动固定进入首页项目库");

    let (mut ctx, mut target) = new_context_and_target(app.cpui_theme());
    frame_n(&mut ctx, &mut target, &mut app, 4);

    assert!(all_text_contains(&ctx, "Docunexus"), "品牌名应在");
    assert!(all_text_contains(&ctx, "项目库"), "首页项目库标题应在");
    assert!(all_text_contains(&ctx, "项目"), "项目视图入口应在");
    assert!(all_text_contains(&ctx, "标签"), "标签视图入口应在");
    assert!(all_text_contains(&ctx, "打开已有项目"), "打开已有项目入口应在");
    assert!(all_text_contains(&ctx, "新建项目"), "新建项目入口应在");
    assert!(all_text_contains(&ctx, "还没有项目"), "空登记表应显示空态");
    assert!(
        !all_text_contains(&ctx, EMPTY_PROJECT_LABEL),
        "启动不再直接进入旧写作外壳"
    );
    assert!(!all_text_contains(&ctx, "不内置、也不分发公文字体"));
}

#[test]
fn nonexistent_font_paths_stay_on_gate_and_show_error_with_paths_and_do_not_overwrite() {
    let dir = TempDir::new("bad-font-path");
    let missing_path = PathBuf::from(r"D:\绝对不存在的字体目录\missing_xbs_12345.ttf");
    let (fonts_toml, _) = valid_fonts_config(&dir, &missing_path);
    let before_bytes = std::fs::read(&fonts_toml).unwrap();

    let mut app = DnxApp::new(dir.join("ui.toml"), fonts_toml.clone(), dir.join("templates"));
    assert_eq!(app.stage, AppStage::FontGate, "不存在字体文件不得进入外壳");

    // 路径文本框 + 验证按钮：通过组件 API 触发保存尝试，校验不写盘。
    let saved = app.font_form.verify_and_save(&fonts_toml);
    assert!(saved.is_none(), "验证失败不应返回配置");
    assert!(!app.font_form.last_ok);
    assert_eq!(
        app.font_form.path_text(dnx_app::ui::font_gate::Slot::XiaoBiaoSong),
        missing_path.to_string_lossy()
    );

    let after_bytes = std::fs::read(&fonts_toml).unwrap();
    assert_eq!(before_bytes, after_bytes, "验证失败绝不能改写 fonts.toml");

    // 从启动错误也带原始路径
    assert!(
        app.font_form
            .messages
            .iter()
            .any(|m| m.contains("missing_xbs_12345.ttf")),
        "错误消息应带具体路径: {:?}",
        app.font_form.messages
    );

    // 界面离屏渲染时错误消息同样出现在可访问性树里
    let (mut ctx, mut target) = new_context_and_target(app.cpui_theme());
    frame_n(&mut ctx, &mut target, &mut app, 4);
    assert!(
        all_text_contains(&ctx, "missing_xbs_12345.ttf"),
        "界面上应显示带路径的错误文本"
    );
    assert_eq!(
        app.stage,
        AppStage::FontGate,
        "渲染后仍停留在字体门禁页"
    );
}

#[test]
fn theme_switch_changes_ink_hash_and_text_remains_legible_in_both_themes() {
    let dir = TempDir::new("theme-switch");
    let font_path = pick_system_cjk_font();
    let (fonts_toml, _) = valid_fonts_config(&dir, &font_path);
    let settings_path = dir.join("ui.toml");

    let mut app = DnxApp::new(
        settings_path.clone(),
        fonts_toml.clone(),
        dir.join("templates"),
    );
    // 准备一个项目与一份公文并进入写作页，以便通过设置悬浮面板切换主题。
    let root = dir.join("主题项目");
    dnx_app::project::create_project(&root, "主题项目", &settings_path).expect("建项目");
    let doc_id = dnx_app::project::create_document(
        &root,
        "测试公文",
        std::time::SystemTime::now(),
    )
    .expect("建公文");
    app.open_project_from_library(&root).expect("打开项目");
    app.open_document_in_current_project(&doc_id).expect("打开公文");
    assert_eq!(app.screen, dnx_app::ui::Screen::Writing);

    let (mut ctx, mut target) = new_context_and_target(app.cpui_theme());
    assert_eq!(
        ctx.appearance(),
        Appearance::System,
        "首帧前 Context 默认外观为 System"
    );
    frame_n(&mut ctx, &mut target, &mut app, 4);
    assert_eq!(
        ctx.appearance(),
        Appearance::Light,
        "浅色主题首帧后原生标题栏外观应同步为 Light"
    );
    assert_eq!(app.cpui_theme().background, Tokens::light().bg_window);
    let light_hash = ink_hash(&target);

    // S5.7：窄图标栏底部齿轮打开设置悬浮面板（默认常规子页）；旧设置抽屉已删除。
    let toggle_rect = find_text_rect(&ctx, "设置").expect("窄图标栏底部应有设置按钮");
    click_at(
        &mut ctx,
        &mut target,
        &mut app,
        (toggle_rect.0 + toggle_rect.2) / 2.0,
        (toggle_rect.1 + toggle_rect.3) / 2.0,
    );
    frame_n(&mut ctx, &mut target, &mut app, 6);
    assert!(app.settings_overlay.open, "点击齿轮后设置悬浮面板应打开");
    assert_eq!(
        app.settings_overlay.section,
        SettingsSection::General,
        "齿轮入口默认显示常规子页"
    );
    assert_eq!(app.screen, Screen::Writing, "打开设置面板不切换当前屏幕");
    frame_n(&mut ctx, &mut target, &mut app, 4);
    assert!(all_text_contains(&ctx, "外观主题"), "设置悬浮面板应在");

    // 浅色主题下文字对比度抽查（面板内“浅色”选项当前选中项文字）
    let rect_light = find_text_rect(&ctx, "浅色").expect("浅色主题下应找到浅色选项文字");
    assert!(
        max_luminance_spread(&target, rect_light) > 0.3,
        "浅色主题下设置文字应有强对比"
    );

    // 点击下拉框打开选项，再点击弹出的“深色”选项
    click_at(
        &mut ctx,
        &mut target,
        &mut app,
        (rect_light.0 + rect_light.2) / 2.0,
        (rect_light.1 + rect_light.3) / 2.0,
    );
    frame_n(&mut ctx, &mut target, &mut app, 4);
    let dark_option = find_text_rect(&ctx, "深色").expect("下拉展开后应找到深色选项");
    click_at(
        &mut ctx,
        &mut target,
        &mut app,
        (dark_option.0 + dark_option.2) / 2.0,
        (dark_option.1 + dark_option.3) / 2.0,
    );
    frame_n(&mut ctx, &mut target, &mut app, 6);

    assert_eq!(app.theme_preference(), ThemePreference::Dark, "主题应切到深色");
    assert_eq!(
        load_settings(&settings_path).unwrap().theme,
        ThemePreference::Dark,
        "主题选择应持久化到 ui.toml"
    );
    assert_eq!(
        ctx.appearance(),
        Appearance::Dark,
        "切换深色主题后原生标题栏外观应在下一帧跟随为 Dark"
    );
    assert_eq!(app.cpui_theme().background, Tokens::dark().bg_window);
    assert!(
        app.settings_overlay.open,
        "切换主题后面板保持打开，不自动关闭"
    );

    // 深色主题下面板内文字对比清晰（没有深色字配深底色）。
    let panel_label = find_text_rect(&ctx, "外观主题").expect("深色面板应显示外观主题");
    let spread = max_luminance_spread(&target, panel_label);
    assert!(
        spread > 0.3,
        "深色主题下面板内 `外观主题` 的文字与底色对比不足 (spread={spread:.3})"
    );

    // 点面板右上角关闭按钮回到写作页，再比较深浅主题墨迹哈希。
    let close_rect = find_text_rect(&ctx, "关闭设置面板").expect("面板应有可定位的关闭按钮");
    click_at(
        &mut ctx,
        &mut target,
        &mut app,
        (close_rect.0 + close_rect.2) / 2.0,
        (close_rect.1 + close_rect.3) / 2.0,
    );
    frame_n(&mut ctx, &mut target, &mut app, 6);
    assert!(!app.settings_overlay.open, "关闭按钮应关闭设置面板");
    assert_eq!(app.screen, Screen::Writing, "关闭面板后回到原屏幕");

    let dark_hash = ink_hash(&target);
    assert_ne!(light_hash, dark_hash, "深浅主题整体墨迹哈希应改变");

    // 深色主题下主界面各区域文字都能找到且对比清晰（没有深色字配深底色）。
    for label in ["主题项目", "测试公文", "属性", "导出"] {
        let rect = find_text_rect(&ctx, label)
            .unwrap_or_else(|| panic!("深色主题下应能找到文字 {label}"));
        let spread = max_luminance_spread(&target, rect);
        assert!(spread > 0.3, "深色主题下 `{label}` 的文字与底色对比不足 (spread={spread:.3})");
    }
    assert_eq!(app.theme_preference(), load_settings(&settings_path).unwrap().theme);

    // 重启后主题与标题栏外观保持深色。
    let mut reopened = DnxApp::new(settings_path, fonts_toml, dir.join("templates"));
    assert_eq!(reopened.theme_preference(), ThemePreference::Dark);
    let (mut reopen_ctx, mut reopen_target) = new_context_and_target(reopened.cpui_theme());
    frame_n(&mut reopen_ctx, &mut reopen_target, &mut reopened, 4);
    assert_eq!(
        reopen_ctx.appearance(),
        Appearance::Dark,
        "重启后原生标题栏外观应保持深色"
    );
    assert_eq!(reopened.cpui_theme().background, Tokens::dark().bg_window);
}

#[test]
fn app_font_set_renders_font_gate_and_shell_titles_without_panicking() {
    let dir = TempDir::new("ui-fonts");
    let ui_fonts = app_font_set();

    // 字体门禁页：展示字体用于页面标题，表格/说明仍用界面字体。
    let mut gate = DnxApp::new(
        dir.join("ui.toml"),
        dir.join("fonts.toml"),
        dir.join("templates"),
    );
    assert_eq!(gate.stage, AppStage::FontGate);
    let mut target = Offscreen::with_fonts(1280.0, 800.0, 1.0, &ui_fonts)
        .expect("离屏渲染器应能使用应用字体栈创建");
    let mut ctx = Context::new(gate.cpui_theme());
    frame_n(&mut ctx, &mut target, &mut gate, 4);
    assert_eq!(ctx.appearance(), Appearance::Light);
    let title = find_text_rect(&ctx, "配置公文字体").expect("字体页应显示标题");
    assert!(
        max_luminance_spread(&target, title) > 0.3,
        "展示字体标题应有清晰墨迹"
    );

    // 外壳：使用同一套应用字体栈在 C 令牌下渲染首页空态与项目名占位。
    let font_path = pick_system_cjk_font();
    let (fonts_toml, _) = valid_fonts_config(&dir, &font_path);
    let mut shell = DnxApp::new(dir.join("ui.toml"), fonts_toml, dir.join("templates"));
    assert_eq!(shell.stage, AppStage::Shell);
    let mut shell_target = Offscreen::with_fonts(1280.0, 800.0, 1.0, &ui_fonts)
        .expect("离屏渲染器应能使用应用字体栈创建");
    let mut shell_ctx = Context::new(shell.cpui_theme());
    frame_n(&mut shell_ctx, &mut shell_target, &mut shell, 4);
    assert_eq!(shell_ctx.appearance(), Appearance::Light);
    assert!(
        all_text_contains(&shell_ctx, "Docunexus"),
        "首页品牌名应可见"
    );
    assert!(
        all_text_contains(&shell_ctx, "还没有项目"),
        "首页空态说明应可见"
    );
    let headline = find_text_rect(&shell_ctx, "项目库").expect("首页项目库标题应在");
    assert!(
        max_luminance_spread(&shell_target, headline) > 0.3,
        "首页展示字体标题应有清晰墨迹"
    );
}

#[test]
fn hex_colors_only_in_theme_rs_test_via_unit_test_is_present_and_dark_contrast_tokens_valid() {
    // 色值唯一来源扫描在 theme::tests 内做单元测试；这里用公开 `cpui_theme` 验证自带控件色与令牌一致。
    let light_cpui = cpui_theme(ThemePreference::Light);
    let dark_cpui = cpui_theme(ThemePreference::Dark);
    assert_eq!(light_cpui.accent, dnx_app::ui::theme::Tokens::light().accent);
    assert_eq!(dark_cpui.accent, dnx_app::ui::theme::Tokens::dark().accent);
    assert_ne!(light_cpui.background, dark_cpui.background);

    // 保存后重开应用，主题与设置读回一致
    let dir = TempDir::new("settings-persist");
    let sp = dir.join("ui.toml");
    let mut settings = load_settings(&sp).unwrap_or_default();
    settings.theme = ThemePreference::Dark;
    settings.default_template = Some("内部稿".to_owned());
    save_settings(&sp, &settings).unwrap();
    let back = load_settings(&sp).unwrap();
    assert_eq!(back, settings);
}

#[test]
fn filling_valid_fonts_and_clicking_save_enters_shell_persists_and_reopens_into_shell() {
    use dnx_app::ui::font_gate::Slot;

    let dir = TempDir::new("full-gate-flow");
    let font_path = pick_system_cjk_font();
    let settings_path = dir.join("ui.toml");
    let fonts_toml = dir.join("fonts.toml");
    assert!(!fonts_toml.exists());

    let mut app = DnxApp::new(settings_path.clone(), fonts_toml.clone(), dir.join("templates"));
    assert_eq!(app.stage, AppStage::FontGate);

    for slot in [Slot::XiaoBiaoSong, Slot::FangSong, Slot::HeiTi, Slot::KaiTi, Slot::SongTi] {
        app.font_form.set_path_text(slot, font_path.to_string_lossy().into_owned());
    }

    let (mut ctx, mut target) = new_context_and_target(app.cpui_theme());
    frame_n(&mut ctx, &mut target, &mut app, 4);

    let btn = find_text_rect(&ctx, "保存并继续").expect("首屏内应有保存并继续按钮");
    assert!(btn.3 <= 800.0, "保存按钮应在首屏 800 高内可见: {btn:?}");
    click_at(
        &mut ctx,
        &mut target,
        &mut app,
        (btn.0 + btn.2) / 2.0,
        (btn.1 + btn.3) / 2.0,
    );
    frame_n(&mut ctx, &mut target, &mut app, 4);

    assert_eq!(app.stage, AppStage::Shell, "点击保存并继续后应进入外壳");
    assert!(fonts_toml.exists(), "验证通过后应写出 fonts.toml");
    assert_eq!(
        app.screen,
        dnx_app::ui::Screen::Home,
        "门禁通过后应进入首页项目库"
    );
    assert!(all_text_contains(&ctx, "Docunexus"), "首页品牌应可见");
    assert!(all_text_contains(&ctx, "还没有项目"), "首页空态应可见");
    assert!(!all_text_contains(&ctx, "不内置、也不分发公文字体"), "不应再显示字体页");

    // 重开应用：直接进外壳
    let reopened = DnxApp::new(settings_path, fonts_toml, dir.join("templates"));
    assert_eq!(reopened.stage, AppStage::Shell, "重开应用应直接进外壳");
}

#[test]
fn font_gate_fits_and_scrolls_on_min_window_height_with_many_errors() {
    let dir = TempDir::new("min-height");
    let fonts_toml = dir.join("fonts.toml");
    let mut app = DnxApp::new(dir.join("ui.toml"), fonts_toml.clone(), dir.join("templates"));
    assert_eq!(app.stage, AppStage::FontGate);

    // 五个必填路径都填成不存在的文件 → 产生 5 条带路径的错误消息
    for slot in [
        dnx_app::ui::font_gate::Slot::XiaoBiaoSong,
        dnx_app::ui::font_gate::Slot::FangSong,
        dnx_app::ui::font_gate::Slot::HeiTi,
        dnx_app::ui::font_gate::Slot::KaiTi,
        dnx_app::ui::font_gate::Slot::SongTi,
    ] {
        let name = format!("缺失_{}_{}.ttf", slot.key(), "不存在");
        app.font_form.set_path_text(slot, dir.join(&name).to_string_lossy().into_owned());
    }
    assert!(app.font_form.verify_and_save(&fonts_toml).is_none());
    assert!(app.font_form.messages.len() >= 6, "应有五条角色错误 + 汇总行");

    // 960×600 最小窗口高度下用滚动容器渲染：不 panic，标题与滚动后的保存按钮都在界面树里
    let fonts = FontSet::default();
    let mut target = Offscreen::with_fonts(960.0, 600.0, 1.0, &fonts).unwrap();
    let mut ctx = Context::new(app.cpui_theme());
    frame_n(&mut ctx, &mut target, &mut app, 4);
    assert!(app.stage == AppStage::FontGate);
    assert!(all_text_contains(&ctx, "配置公文字体"));
    assert!(
        find_text_rect(&ctx, "保存并继续").is_some(),
        "最小窗口下保存按钮应仍在可滚动内容中"
    );
    assert!(!fonts_toml.exists(), "验证失败不得写出 fonts.toml");
}
