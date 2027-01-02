//! S4.2 离屏集成测试：项目空态、打开项目、公文列表与破坏条目、新建公文 / 新建项目、
//! `last_project` 失效回落空态。文字定位用 `Context::accessibility()` 节点矩形并核对像素。

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::SystemTime;

use cpui::{Context, FontSet, Offscreen, Theme};
use dnx_app::project;
use dnx_app::settings::{ThemePreference, load_settings, save_settings};
use dnx_app::library::{self, RegistryLoad};
use dnx_app::ui::home;
use dnx_app::ui::project_page;
use dnx_app::ui::sidebar::ProjectWorkspace;
use dnx_app::ui::{DnxApp, Screen};
use dnx_font::{FontConfig, FontFaceIndices, LoadedFont};

fn new_context_and_target(theme: Theme) -> (Context, Offscreen) {
    let fonts = FontSet::default();
    let target =
        Offscreen::with_fonts(1280.0, 800.0, 1.0, &fonts).expect("离屏渲染器应可创建");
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

/// 精确匹配（用于按钮文字，避免“新建”误配到“新建公文”）。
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

fn find_text_contains_rect(ctx: &Context, needle: &str) -> Option<(f32, f32, f32, f32)> {
    let tree = ctx.accessibility();
    for (_, node) in &tree.nodes {
        let label = node.label().unwrap_or("");
        let value = node.value().unwrap_or("");
        if (label.contains(needle) || value.contains(needle))
            && let Some(r) = node.bounds()
            && r.width() > 0.0
            && r.height() > 0.0
        {
            return Some((r.x0 as f32, r.y0 as f32, r.x1 as f32, r.y1 as f32));
        }
    }
    None
}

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
            lo = lo.min(l);
            hi = hi.max(l);
        }
    }
    hi - lo
}

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let seq = SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("dnx-s4_2-{}-{seq}-{tag}", std::process::id()));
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

/// 字体测试环境契约：扫描系统与用户字体目录，按能力动态挑覆盖常用汉字的可解析字体。
fn pick_system_cjk_font() -> PathBuf {
    let mut dirs = vec![PathBuf::from(r"C:\Windows\Fonts")];
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        dirs.push(PathBuf::from(local).join(r"Microsoft\Windows\Fonts"));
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
        if let Ok(font) = LoadedFont::open(&p)
            && font.covers('公')
            && font.covers('文')
            && font.covers('标')
            && font.covers('题')
        {
            return p;
        }
    }
    panic!("系统字体目录中找不到覆盖基本汉字的 CJK 字体文件（字体测试环境契约要求明确失败）");
}

fn write_valid_fonts(dir: &TempDir) -> PathBuf {
    let font_path = pick_system_cjk_font();
    let config = FontConfig {
        xiao_biao_song: font_path.clone(),
        fang_song: font_path.clone(),
        hei_ti: font_path.clone(),
        kai_ti: font_path.clone(),
        song_ti: font_path.clone(),
        ext_b: None,
        face_indices: FontFaceIndices::default(),
    };
    let fonts_toml = dir.join("fonts.toml");
    dnx_doc::save_font_config(&fonts_toml, &config).expect("写 fonts.toml");
    fonts_toml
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
    let r = find_exact_text_rect(ctx, exact)
        .unwrap_or_else(|| panic!("应能在可访问性树里找到按钮文字 `{exact}`"));
    click_at(
        ctx,
        target,
        app,
        (r.0 + r.2) / 2.0,
        (r.1 + r.3) / 2.0,
    );
}

fn make_project(outer: &TempDir, name: &str) -> (PathBuf, PathBuf) {
    let settings = outer.join("ui.toml");
    let root = outer.join(name);
    project::create_project(&root, name, &settings).expect("建项目");
    (root, settings)
}

#[test]
fn no_project_renders_empty_state_with_two_entry_buttons() {
    let dir = TempDir::new("empty-state");
    let fonts_toml = write_valid_fonts(&dir);
    let mut app = DnxApp::new(dir.join("ui.toml"), fonts_toml, dir.join("templates"));
    assert!(app.font_state.is_available());
    assert_eq!(app.screen, Screen::Home, "启动固定进入首页项目库");
    assert!(app.workspace.is_none(), "无 last_project 时工作区为空");

    let (mut ctx, mut target) = new_context_and_target(app.cpui_theme());
    frame_n(&mut ctx, &mut target, &mut app, 4);

    // 首页品牌、标题、空态与两个入口按钮，且文字真实渲染出来
    for text in ["Docunexus", "项目库", "还没有项目", "打开已有项目", "新建项目"] {
        let rect = find_exact_text_rect(&ctx, text)
            .or_else(|| find_text_contains_rect(&ctx, text))
            .unwrap_or_else(|| panic!("首页空态应渲染文字 `{text}`"));
        assert!(
            max_luminance_spread(&target, rect) > 0.25,
            "首页空态文字 `{text}` 应清晰可见"
        );
    }
    assert!(
        all_text_contains(&ctx, "新建一个项目，或打开磁盘上已有的项目文件夹。"),
        "首页空态应有说明"
    );
}

#[test]
fn opening_project_with_three_docs_shows_two_titles_and_broken_entry_with_reason() {
    let outer = TempDir::new("open-three-docs");
    let fonts_toml = write_valid_fonts(&outer);
    let (root, _settings_used_by_make) = make_project(&outer, "年度项目");
    // 用应用自己的 settings 路径，避免 make_project 写的 ui.toml 干扰
    let settings = outer.join("app-ui.toml");

    let now = SystemTime::now();
    let id1 = project::create_document(&root, "关于甲事项的通知", now).unwrap();
    let id2 = project::create_document(&root, "关于乙事项的通知", now).unwrap();
    let id3 = project::create_document(&root, "被改坏的那份", now).unwrap();
    // 破坏第三份的属性.toml
    let bad_attr = root.join("docs").join(&id3).join("属性.toml");
    std::fs::write(&bad_attr, "doc-id = \n").unwrap();

    let mut app = DnxApp::new(settings.clone(), fonts_toml, outer.join("templates"));
    assert!(app.font_state.is_available());
    assert_eq!(app.screen, Screen::Home, "启动固定进入首页");
    assert!(app.workspace.is_none());

    let (mut ctx, mut target) = new_context_and_target(app.cpui_theme());
    frame_n(&mut ctx, &mut target, &mut app, 4);

    // 点“打开已有项目”按钮 → 产生 OpenFolder 文件对话框请求
    let r = find_exact_text_rect(&ctx, "打开已有项目").expect("应有打开已有项目入口");
    ctx.input.pointer = Some(((r.0 + r.2) / 2.0, (r.1 + r.3) / 2.0));
    ctx.input.down = true;
    ctx.input.pressed = true;
    ctx.frame(&mut target, &mut app);
    ctx.input.down = false;
    ctx.input.pressed = false;
    ctx.input.released = true;
    let out = ctx.frame(&mut target, &mut app);
    ctx.input.released = false;
    ctx.input.pointer = None;
    assert!(
        out.file_dialog.is_some(),
        "点击打开已有项目应请求目录选择对话框"
    );
    assert_eq!(
        out.file_dialog.as_ref().unwrap().1.kind,
        cpui::FileDialogKind::OpenFolder
    );

    // 模拟目录对话框选中项目根 → 登记到项目库并进入项目页骨架
    app.handle_folder_dialog_result(home::OPEN_EXISTING_DIALOG_KEY, &root);
    frame_n(&mut ctx, &mut target, &mut app, 6);
    assert_eq!(app.screen, Screen::Project, "打开成功应进入项目页");

    let ws = app.workspace.as_ref().expect("打开后应有工作区");
    assert_eq!(ws.name, "年度项目");
    assert_eq!(ws.documents.len(), 3, "两份正常 + 一份破坏");
    assert!(root.join(".dnx").is_dir(), "打开项目时幂等初始化 .dnx");
    assert_eq!(
        load_settings(&settings).unwrap().last_project.as_deref(),
        Some(root.to_string_lossy().as_ref())
    );
    match library::load_registry(&library::registry_path(&settings)) {
        RegistryLoad::Loaded(registry) => assert!(
            registry.paths.iter().any(|p| library::paths_match(p, &root)),
            "打开已有项目应登记: {:?}",
            registry.paths
        ),
        other => panic!("登记表应合法: {other:?}"),
    }

    // 项目页：返回入口、两个标题、成文日期、破坏条目带原因；有新建公文/项目设置，无历史等
    assert!(all_text_contains(&ctx, "返回项目库"), "项目页应有返回项目库入口");
    for title in ["关于甲事项的通知", "关于乙事项的通知"] {
        let rect = find_text_contains_rect(&ctx, title)
            .unwrap_or_else(|| panic!("项目页应显示标题 {title}"));
        assert!(max_luminance_spread(&target, rect) > 0.25, "{title} 应可见");
    }
    assert!(all_text_contains(&ctx, "成文日期："), "项目页应显示成文日期");
    let broken_rect = find_text_contains_rect(&ctx, &id3)
        .unwrap_or_else(|| panic!("项目页应显示破坏条目的目录名 {id3}"));
    assert!(
        max_luminance_spread(&target, broken_rect) > 0.2,
        "破坏条目文字应渲染出来（错误色）"
    );
    let broken_reason_present = all_text_contains(&ctx, "属性") || all_text_contains(&ctx, "TOML");
    assert!(broken_reason_present, "破坏条目应带原因说明");
    for forbidden in ["历史", "提交记录", "版本数", "字体", "导出", "公文标签"] {
        assert!(
            !all_text_contains(&ctx, forbidden),
            "项目页不应出现 `{forbidden}`"
        );
    }
    assert!(all_text_contains(&ctx, "新建公文"), "项目页应有新建公文入口");
    assert!(all_text_contains(&ctx, "项目设置"), "项目页应有项目设置入口");
    assert!(app.editor.is_none(), "进入项目页不自动打开公文");
    assert!(app.sidebar_state.selected_doc.is_none());

    // 点击可读公文进入现有写作页（旧外壳）
    click_at(
        &mut ctx,
        &mut target,
        &mut app,
        (broken_rect.0 + broken_rect.2) / 2.0,
        (broken_rect.1 + broken_rect.3) / 2.0,
    );
    frame_n(&mut ctx, &mut target, &mut app, 4);
    assert_eq!(app.screen, Screen::Project, "点击损坏条目不应打开公文");
    assert!(app.editor.is_none(), "损坏条目不可打开");

    let doc_rect = find_text_contains_rect(&ctx, "关于甲事项的通知").expect("应显示可读公文标题");
    click_at(
        &mut ctx,
        &mut target,
        &mut app,
        (doc_rect.0 + doc_rect.2) / 2.0,
        (doc_rect.1 + doc_rect.3) / 2.0,
    );
    frame_n(&mut ctx, &mut target, &mut app, 6);
    assert_eq!(app.screen, Screen::Writing, "点击可读公文应进入现有写作页");
    assert_eq!(
        app.sidebar_state.selected_doc.as_deref(),
        Some(id1.as_str()),
        "点击的公文应被选中"
    );
    assert!(app.editor.is_some(), "应加载编辑会话");
    let _ = id2;

    // 写作页公文滑出面板：点窄栏“公文”打开，点击破坏条目不可改变选中态，只在状态栏显示完整原因
    click_text(&mut ctx, &mut target, &mut app, "打开公文列表");
    frame_n(&mut ctx, &mut target, &mut app, 4);
    let selected_before = app.sidebar_state.selected_doc.clone();
    let broken_in_shell = find_text_contains_rect(&ctx, &id3)
        .expect("公文滑出面板应显示破坏条目");
    click_at(
        &mut ctx,
        &mut target,
        &mut app,
        (broken_in_shell.0 + broken_in_shell.2) / 2.0,
        (broken_in_shell.1 + broken_in_shell.3) / 2.0,
    );
    frame_n(&mut ctx, &mut target, &mut app, 4);
    assert_eq!(
        app.sidebar_state.selected_doc, selected_before,
        "点击破坏条目不得改变当前选中公文"
    );
    assert!(
        app.sidebar_state.status_bar.contains(&id3),
        "状态栏应显示破坏条目完整原因: {}",
        app.sidebar_state.status_bar
    );
}

#[test]
fn last_project_pointing_to_missing_dir_shows_empty_state_without_crash() {
    let dir = TempDir::new("stale-last-project");
    let fonts_toml = write_valid_fonts(&dir);
    let settings_path = dir.join("ui.toml");
    let missing = dir.join("早已不存在的项目目录");
    let settings = dnx_app::settings::AppSettings {
        theme: ThemePreference::Dark,
        font_guide_dismissed: false,
        default_template: Some("内部稿".to_owned()),
        last_project: Some(missing.to_string_lossy().into_owned()),
    };
    save_settings(&settings_path, &settings).unwrap();

    let mut app = DnxApp::new(settings_path.clone(), fonts_toml, dir.join("templates"));
    assert!(app.font_state.is_available());
    assert_eq!(app.screen, Screen::Home, "失效 last_project 也应进入首页");
    assert!(app.workspace.is_none(), "启动不再自动打开项目");
    assert!(
        app.config_notice.is_none(),
        "last_project 失效不得弹配置损坏对话框"
    );

    let (mut ctx, mut target) = new_context_and_target(app.cpui_theme());
    frame_n(&mut ctx, &mut target, &mut app, 6);

    for text in ["Docunexus", "项目库", "还没有项目", "打开已有项目", "新建项目"] {
        assert!(
            all_text_contains(&ctx, text),
            "失效 last_project 后应显示首页空态文字 `{text}`"
        );
    }
    assert_eq!(app.theme_preference(), ThemePreference::Dark, "主题偏好应保留");

    let cleaned = load_settings(&settings_path).unwrap();
    assert_eq!(cleaned.last_project, None, "last_project 应被清掉");
    assert_eq!(cleaned.theme, ThemePreference::Dark, "清理时不得改坏主题");
    assert_eq!(
        cleaned.default_template.as_deref(),
        Some("内部稿"),
        "清理时不得改坏其他配置"
    );
    assert!(
        matches!(
            library::load_registry(&library::registry_path(&settings_path)),
            RegistryLoad::Missing
        ),
        "无效 last_project 不创建登记表"
    );
}

#[test]
fn new_doc_dialog_rejects_blank_and_creates_selected_document() {
    let outer = TempDir::new("new-doc-dialog");
    let fonts_toml = write_valid_fonts(&outer);
    let (root, _) = make_project(&outer, "对话框项目");
    let settings = outer.join("app-ui.toml");

    let mut app = DnxApp::new(settings, fonts_toml, outer.join("templates"));
    let (mut ctx, mut target) = new_context_and_target(app.cpui_theme());
    frame_n(&mut ctx, &mut target, &mut app, 4);
    app.open_project_from_library(&root).expect("打开项目");
    // S5.5：新建公文入口已迁到项目页（写作页不再保留左侧常驻栏与“新建公文”）。
    frame_n(&mut ctx, &mut target, &mut app, 4);
    assert_eq!(app.screen, Screen::Project, "打开项目后先停在项目页");

    // 无公文空态：说明与“新建公文”入口
    assert!(all_text_contains(&ctx, "这个项目还没有公文"), "无公文空态应说明");
    // 打开新建公文对话框
    click_text(&mut ctx, &mut target, &mut app, "新建公文");
    frame_n(&mut ctx, &mut target, &mut app, 4);
    assert!(
        all_text_contains(&ctx, "公文标题（必填）"),
        "应弹出新建公文对话框"
    );

    // 空标题（纯空白）拒绝并提示，不关闭、不创建
    app.project_page.new_doc_title = "   ".to_owned();
    frame_n(&mut ctx, &mut target, &mut app, 2);
    click_text(&mut ctx, &mut target, &mut app, "新建");
    frame_n(&mut ctx, &mut target, &mut app, 4);
    assert!(
        all_text_contains(&ctx, "标题不能为空或纯空白"),
        "空标题应在对话框内提示"
    );
    assert_eq!(app.workspace.as_ref().unwrap().documents.len(), 0);
    assert!(
        app.project_page.new_doc_error.is_some(),
        "错误状态保留在对话框内"
    );

    // 输入合法标题并创建；成功后自动进入写作页
    app.project_page.new_doc_title = "关于做好年度总结的通知".to_owned();
    frame_n(&mut ctx, &mut target, &mut app, 2);
    click_text(&mut ctx, &mut target, &mut app, "新建");
    frame_n(&mut ctx, &mut target, &mut app, 6);
    assert_eq!(app.screen, Screen::Writing, "新建成功后进入写作页");

    let ws = app.workspace.as_ref().unwrap();
    assert_eq!(ws.documents.len(), 1, "列表应刷新出新建公文");
    let new_id = match &ws.documents[0] {
        project::DocumentEntry::Normal { doc_id, title } => {
            assert_eq!(title, "关于做好年度总结的通知");
            doc_id.clone()
        }
        other => panic!("新建的应是正常条目: {other:?}"),
    };
    assert_eq!(
        app.sidebar_state.selected_doc.as_deref(),
        Some(new_id.as_str()),
        "新建后应选中新公文"
    );
    assert!(all_text_contains(&ctx, "关于做好年度总结的通知"));
    // 磁盘核对：目录、空正文、属性与 .dnx
    let doc_dir = root.join("docs").join(&new_id);
    assert!(doc_dir.join("资源").is_dir());
    assert_eq!(std::fs::read(doc_dir.join("正文.md")).unwrap(), b"");
    let attr = std::fs::read_to_string(doc_dir.join("属性.toml")).unwrap();
    assert!(attr.contains(&new_id), "{attr}");
    assert!(root.join(".dnx").is_dir());
    let _ = (ProjectWorkspace::refresh, project_page::NEW_DOC_DIALOG_KEY);
}

#[test]
fn new_project_dialog_creates_project_under_chosen_parent() {
    let outer = TempDir::new("new-project-dialog");
    let fonts_toml = write_valid_fonts(&outer);
    let parent = outer.join("父目录");
    std::fs::create_dir_all(&parent).unwrap();
    let settings = outer.join("app-ui.toml");

    let mut app = DnxApp::new(settings.clone(), fonts_toml, outer.join("templates"));
    let (mut ctx, mut target) = new_context_and_target(app.cpui_theme());
    frame_n(&mut ctx, &mut target, &mut app, 4);

    // 点“新建项目” → 请求目录对话框（选择父目录）
    let r = find_exact_text_rect(&ctx, "新建项目").expect("应有新建项目入口");
    ctx.input.pointer = Some(((r.0 + r.2) / 2.0, (r.1 + r.3) / 2.0));
    ctx.input.down = true;
    ctx.input.pressed = true;
    ctx.frame(&mut target, &mut app);
    ctx.input.down = false;
    ctx.input.pressed = false;
    ctx.input.released = true;
    let out = ctx.frame(&mut target, &mut app);
    ctx.input.released = false;
    ctx.input.pointer = None;
    assert!(out.file_dialog.is_some(), "新建项目应打开父目录选择对话框");

    app.handle_folder_dialog_result(home::NEW_PROJECT_PARENT_DIALOG_KEY, &parent);
    frame_n(&mut ctx, &mut target, &mut app, 6);
    assert!(
        all_text_contains(&ctx, "项目将新建在该父目录下"),
        "选完父目录后应弹出新建项目名称对话框"
    );
    assert!(
        all_text_contains(&ctx, &parent.to_string_lossy()),
        "新建项目对话框应显示所选父目录"
    );

    app.library.new_project_name = "二〇二六年度项目".to_owned();
    frame_n(&mut ctx, &mut target, &mut app, 2);
    click_text(&mut ctx, &mut target, &mut app, "创建项目");
    frame_n(&mut ctx, &mut target, &mut app, 6);

    assert_eq!(app.screen, Screen::Project, "创建成功后应进入项目页");
    let ws = app.workspace.as_ref().expect("创建成功后应打开新项目");
    let root = parent.join("二〇二六年度项目");
    assert_eq!(ws.root, root);
    assert_eq!(ws.name, "二〇二六年度项目");
    assert!(root.join("project.toml").is_file());
    assert!(root.join("docs").is_dir());
    assert!(root.join(".dnx").is_dir(), "新建项目应初始化 .dnx");
    assert_eq!(
        load_settings(&settings).unwrap().last_project.as_deref(),
        Some(root.to_string_lossy().as_ref())
    );
    match library::load_registry(&library::registry_path(&settings)) {
        RegistryLoad::Loaded(registry) => {
            assert_eq!(registry.paths, vec![root.clone()], "新项目应登记到项目库")
        }
        other => panic!("登记表应合法: {other:?}"),
    }
    assert!(
        all_text_contains(&ctx, "这个项目还没有公文"),
        "项目页应显示无公文空态"
    );
    let _ = (ProjectWorkspace::refresh, project_page::NEW_DOC_DIALOG_KEY);
}
