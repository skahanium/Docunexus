//! S5.3 离屏集成测试：启动固定首页、首页项目库（项目/标签视图、搜索/筛选/排序、新建/打开/移除登记）、
//! 项目页骨架、失效条目、登记表损坏与写失败、last_project 迁移与不自动补回。
//!
//! 文字定位用 `Context::accessibility()` 的节点矩形并核对像素；点击坐标取节点矩形中心。

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime};

use cpui::{Context, FontSet, Offscreen, Theme};
use dnx_app::library::{self, ProjectRegistry, RegistryLoad};
use dnx_app::project;
use dnx_app::settings::{AppSettings, ThemePreference, load_settings, save_settings};
use dnx_app::ui::home;
use dnx_app::ui::{DnxApp, HomeView, ProjectSort, Screen};
use dnx_doc::{DocMeta, ProjectMeta, save_doc_meta, save_project_meta};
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

fn count_text_contains(ctx: &Context, needle: &str) -> usize {
    let tree = ctx.accessibility();
    tree.nodes
        .iter()
        .filter(|(_, n)| {
            n.label().unwrap_or("").contains(needle) || n.value().unwrap_or("").contains(needle)
        })
        .count()
}

/// 精确匹配文字节点，返回最上方（y 最小）的矩形；用于点击工具栏 chip / 按钮等。
fn find_exact_text_rect(ctx: &Context, exact: &str) -> Option<(f32, f32, f32, f32)> {
    let tree = ctx.accessibility();
    let mut best: Option<(f32, f32, f32, f32)> = None;
    for (_, node) in &tree.nodes {
        let label = node.label().unwrap_or("");
        let value = node.value().unwrap_or("");
        if (label == exact || value == exact)
            && let Some(r) = node.bounds()
            && r.width() > 0.0
            && r.height() > 0.0
        {
            let rect = (r.x0 as f32, r.y0 as f32, r.x1 as f32, r.y1 as f32);
            if best.is_none_or(|b| rect.1 < b.1) {
                best = Some(rect);
            }
        }
    }
    best
}

/// 包含匹配文字节点，返回最上方（y 最小）的矩形。
fn find_text_rect(ctx: &Context, needle: &str) -> Option<(f32, f32, f32, f32)> {
    let tree = ctx.accessibility();
    let mut best: Option<(f32, f32, f32, f32)> = None;
    for (_, node) in &tree.nodes {
        let label = node.label().unwrap_or("");
        let value = node.value().unwrap_or("");
        if (label.contains(needle) || value.contains(needle))
            && let Some(r) = node.bounds()
            && r.width() > 0.0
            && r.height() > 0.0
        {
            let rect = (r.x0 as f32, r.y0 as f32, r.x1 as f32, r.y1 as f32);
            if best.is_none_or(|b| rect.1 < b.1) {
                best = Some(rect);
            }
        }
    }
    best
}

fn find_label_rect(ctx: &Context, exact_label: &str) -> Option<(f32, f32, f32, f32)> {
    let tree = ctx.accessibility();
    for (_, node) in &tree.nodes {
        if node.label() == Some(exact_label)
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

fn rect_center(rect: (f32, f32, f32, f32)) -> (f32, f32) {
    ((rect.0 + rect.2) / 2.0, (rect.1 + rect.3) / 2.0)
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

fn click_text_top(ctx: &mut Context, target: &mut Offscreen, app: &mut DnxApp, exact: &str) {
    let r = find_exact_text_rect(ctx, exact)
        .unwrap_or_else(|| panic!("应能在可访问性树里找到文字 `{exact}`"));
    let (x, y) = rect_center(r);
    click_at(ctx, target, app, x, y);
}

/// 点按钮并断言它触发了系统文件夹选择对话框（OpenFolder）。
fn click_expect_folder_dialog(
    ctx: &mut Context,
    target: &mut Offscreen,
    app: &mut DnxApp,
    rect: (f32, f32, f32, f32),
) {
    let (x, y) = rect_center(rect);
    ctx.input.pointer = Some((x, y));
    ctx.input.down = true;
    ctx.input.pressed = true;
    ctx.frame(target, app);
    ctx.input.down = false;
    ctx.input.pressed = false;
    ctx.input.released = true;
    let out = ctx.frame(target, app);
    ctx.input.released = false;
    ctx.input.pointer = None;
    let (_, dialog) = out
        .file_dialog
        .as_ref()
        .expect("点击后应请求系统文件夹选择对话框");
    assert_eq!(dialog.kind, cpui::FileDialogKind::OpenFolder);
}

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let seq = SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("dnx-s5_3-{}-{seq}-{tag}", std::process::id()));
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
        song_ti: font_path,
        ext_b: None,
        face_indices: FontFaceIndices::default(),
    };
    let fonts_toml = dir.join("fonts.toml");
    dnx_doc::save_font_config(&fonts_toml, &config).expect("写 fonts.toml");
    fonts_toml
}

fn make_project(root: &Path, name: &str, settings: &Path) {
    project::create_project(root, name, settings).expect("建项目");
}

fn set_project_meta(root: &Path, name: &str, description: Option<&str>, tags: &[&str]) {
    save_project_meta(
        &root.join("project.toml"),
        &ProjectMeta {
            name: Some(name.to_owned()),
            description: description.map(str::to_owned),
            tags: tags.iter().map(|t| (*t).to_owned()).collect(),
            ..ProjectMeta::default()
        },
    )
    .expect("写 project.toml");
}

fn set_doc_date(root: &Path, doc_id: &str, title: &str, date: Option<&str>) {
    let path = root.join("docs").join(doc_id).join("属性.toml");
    save_doc_meta(
        &path,
        &DocMeta {
            doc_id: doc_id.to_owned(),
            title: Some(title.to_owned()),
            signature: None,
            date: date.map(str::to_owned),
        },
    )
    .expect("写 属性.toml");
}

fn write_settings(
    settings: &Path,
    last_project: Option<&Path>,
    theme: ThemePreference,
    default_template: Option<&str>,
) {
    let value = AppSettings {
        theme,
        font_guide_dismissed: false,
        default_template: default_template.map(str::to_owned),
        last_project: last_project.map(|p| p.to_string_lossy().into_owned()),
    };
    save_settings(settings, &value).expect("写 ui.toml");
}

fn write_registry(settings: &Path, roots: &[PathBuf]) {
    let mut registry = ProjectRegistry::default();
    for root in roots {
        library::register(&mut registry, root);
    }
    library::save_registry(&library::registry_path(settings), &registry).expect("写登记表");
}

fn set_readonly(path: &Path, readonly: bool) {
    let mut perms = std::fs::metadata(path).expect("metadata").permissions();
    perms.set_readonly(readonly);
    std::fs::set_permissions(path, perms).expect("set_permissions");
}

fn start_home_app(dir: &TempDir) -> (DnxApp, Context, Offscreen) {
    if !dir.join("fonts.toml").exists() {
        write_valid_fonts(dir);
    }
    let settings = dir.join("ui.toml");
    let fonts_toml = dir.join("fonts.toml");
    let mut app = DnxApp::new(settings, fonts_toml, dir.join("templates"));
    assert!(app.font_state.is_available(), "有效字体配置应可用");
    assert_eq!(app.screen, Screen::Home, "启动固定进入首页项目库");
    let (mut ctx, mut target) = new_context_and_target(app.cpui_theme());
    frame_n(&mut ctx, &mut target, &mut app, 4);
    (app, ctx, target)
}

fn row_y(ctx: &Context, name: &str) -> f32 {
    find_exact_text_rect(ctx, name)
        .unwrap_or_else(|| panic!("首页应显示项目行 `{name}`"))
        .1
}

fn more_button_rect(ctx: &Context, name: &str) -> Option<(f32, f32, f32, f32)> {
    let aria = format!("更多操作：{name}");
    if let Some(rect) = find_label_rect(ctx, &aria) {
        return Some(rect);
    }
    let row = find_exact_text_rect(ctx, name)?;
    let tree = ctx.accessibility();
    let mut best: Option<(f32, f32, f32, f32)> = None;
    for (_, node) in &tree.nodes {
        let label = node.label().unwrap_or("");
        let value = node.value().unwrap_or("");
        if (label == "⋯" || value == "⋯")
            && let Some(r) = node.bounds()
            && r.width() > 0.0
            && r.height() > 0.0
        {
            let rect = (r.x0 as f32, r.y0 as f32, r.x1 as f32, r.y1 as f32);
            if rect.1 >= row.1 - 16.0 && rect.1 <= row.1 + 80.0 {
                best = Some(rect);
            }
        }
    }
    best
}

/// 打开某项目行的行尾菜单并点击“从项目库移除”，停在确认对话框。
fn open_remove_dialog(ctx: &mut Context, target: &mut Offscreen, app: &mut DnxApp, name: &str) {
    let more = more_button_rect(ctx, name)
        .unwrap_or_else(|| panic!("找不到项目 `{name}` 的行尾菜单按钮"));
    let (x, y) = rect_center(more);
    click_at(ctx, target, app, x, y);
    frame_n(ctx, target, app, 4);
    assert!(all_text_contains(ctx, "从项目库移除"), "行尾菜单应显示“从项目库移除”");
    click_text_top(ctx, target, app, "从项目库移除");
    frame_n(ctx, target, app, 4);
}

/// 首页不得出现历史、字体引导、新建公文、项目设置等后续步骤入口
/// （S5.7 起唯一允许的设置入口是左下角悬浮齿轮，其可访问性标签为“设置”）。
fn assert_home_forbidden(ctx: &Context, where_: &str) {
    for word in [
        "历史",
        "提交",
        "提交记录",
        "版本数",
        "字体",
        "新建公文",
        "项目设置",
        "导出",
    ] {
        assert!(
            !all_text_contains(ctx, word),
            "{where_} 不应出现 `{word}`"
        );
    }
}

/// 项目页（S5.4）允许“新建公文”“项目设置”、项目标签与 S5.7 接入的全局设置齿轮，
/// 但仍不得出现历史、提交、字体引导、导出或公文标签。
fn assert_project_forbidden(ctx: &Context, where_: &str) {
    for word in [
        "历史",
        "提交",
        "提交记录",
        "版本数",
        "字体",
        "导出",
        "公文标签",
    ] {
        assert!(
            !all_text_contains(ctx, word),
            "{where_} 不应出现 `{word}`"
        );
    }
}

// ---------------------------------------------------------------------------
// 启动、迁移与登记表
// ---------------------------------------------------------------------------

#[test]
fn startup_is_home_with_valid_last_project_migrated_not_auto_opened() {
    let dir = TempDir::new("startup-home");
    let settings = dir.join("ui.toml");
    let root = dir.join("老项目");
    std::fs::create_dir_all(&root).unwrap();
    save_project_meta(
        &root.join("project.toml"),
        &ProjectMeta {
            name: Some("老项目名".to_owned()),
            description: Some("迁移登记的老项目".to_owned()),
            tags: vec!["归档".to_owned()],
            ..ProjectMeta::default()
        },
    )
    .unwrap();
    write_settings(
        &settings,
        Some(&root),
        ThemePreference::Dark,
        Some("内部稿"),
    );
    assert!(matches!(
        library::load_registry(&library::registry_path(&settings)),
        RegistryLoad::Missing
    ));

    let (app, ctx, _target) = start_home_app(&dir);
    assert!(app.font_state.is_available());
    assert_eq!(app.screen, Screen::Home, "启动固定进入首页项目库");
    assert!(app.workspace.is_none(), "启动不得自动打开 last_project 指向的项目");
    assert!(app.editor.is_none());

    // 登记表缺失时按 S5.1 做一次迁移；不初始化 .dnx、不改其他设置键。
    match library::load_registry(&library::registry_path(&settings)) {
        RegistryLoad::Loaded(registry) => assert_eq!(registry.paths, vec![root.clone()]),
        other => panic!("登记表应已迁移: {other:?}"),
    }
    assert!(!root.join(".dnx").exists(), "迁移不创建 .dnx");
    let loaded = load_settings(&settings).unwrap();
    assert_eq!(
        loaded.last_project.as_deref(),
        Some(root.to_string_lossy().as_ref()),
        "有效迁移不改 last_project"
    );
    assert_eq!(loaded.theme, ThemePreference::Dark);
    assert_eq!(loaded.default_template.as_deref(), Some("内部稿"));

    assert!(all_text_contains(&ctx, "Docunexus"));
    assert!(all_text_contains(&ctx, "项目库"));
    assert!(all_text_contains(&ctx, "老项目名"), "首页应列出迁移来的项目");
    assert!(all_text_contains(&ctx, "迁移登记的老项目"));
    assert!(all_text_contains(&ctx, "文档数：0"));
    assert!(all_text_contains(&ctx, "上次打开"));

    let name_y = row_y(&ctx, "老项目名");
    let last_rect = find_exact_text_rect(&ctx, "上次打开").expect("应有上次打开标记");
    assert!(
        (last_rect.1 - name_y).abs() < 64.0,
        "上次打开标记应位于对应项目行内"
    );
    assert_home_forbidden(&ctx, "首页");
}

#[test]
fn existing_registry_is_not_auto_filled_from_last_project() {
    let dir = TempDir::new("no-auto-fill");
    let settings = dir.join("ui.toml");
    let root = dir.join("已移出列表的项目");
    make_project(&root, "已移出列表的项目", &settings);
    set_project_meta(&root, "已移出列表的项目", None, &[]);
    write_registry(&settings, &[]);
    write_settings(&settings, Some(&root), ThemePreference::Light, None);

    let (app, ctx, _target) = start_home_app(&dir);
    assert!(app.library.summaries.is_empty(), "登记表已存在时不自动补回 last_project");
    assert!(all_text_contains(&ctx, "还没有项目"));
    assert!(!all_text_contains(&ctx, "已移出列表的项目"));
    assert!(!all_text_contains(&ctx, "上次打开"));
    match library::load_registry(&library::registry_path(&settings)) {
        RegistryLoad::Loaded(registry) => assert!(registry.paths.is_empty()),
        other => panic!("登记表应保持合法空表: {other:?}"),
    }
    assert!(
        load_settings(&settings).unwrap().last_project.is_some(),
        "不自动补回也不改 last_project"
    );
}

#[test]
fn corrupt_registry_shows_banner_keeps_backup_and_allows_new_project() {
    let dir = TempDir::new("corrupt-registry");
    let settings = dir.join("ui.toml");
    write_settings(&settings, None, ThemePreference::Light, None);
    let registry_path = library::registry_path(&settings);
    let corrupt_text = "projects = [坏掉了\n";
    std::fs::write(&registry_path, corrupt_text).unwrap();
    let parent = dir.join("父目录");
    std::fs::create_dir_all(&parent).unwrap();

    let (mut app, mut ctx, mut target) = start_home_app(&dir);
    assert!(app.library.registry_corrupt.is_some());
    assert!(all_text_contains(
        &ctx,
        "项目登记表损坏，原文件已保留，列表暂按空处理"
    ));
    assert!(all_text_contains(&ctx, "projects.toml"));
    assert!(all_text_contains(&ctx, "还没有项目"));
    assert_eq!(
        std::fs::read_to_string(&registry_path).unwrap(),
        corrupt_text,
        "损坏原文件不得被启动改写"
    );

    // 仍允许打开已有项目（发出目录选择请求，原文件不动）。
    let open_rect = find_exact_text_rect(&ctx, "打开已有项目").expect("损坏提示不应阻断打开入口");
    click_expect_folder_dialog(&mut ctx, &mut target, &mut app, open_rect);
    frame_n(&mut ctx, &mut target, &mut app, 2);
    assert_eq!(
        std::fs::read_to_string(&registry_path).unwrap(),
        corrupt_text,
        "打开入口不得改写损坏登记表"
    );

    // 仍允许新建：成功后登记表重建，原损坏文件留成 .bak。
    let new_rect = find_exact_text_rect(&ctx, "新建项目").expect("损坏提示不应阻断新建入口");
    click_expect_folder_dialog(&mut ctx, &mut target, &mut app, new_rect);
    app.handle_folder_dialog_result(home::NEW_PROJECT_PARENT_DIALOG_KEY, &parent);
    frame_n(&mut ctx, &mut target, &mut app, 4);
    app.library.new_project_name = "坏表后新项目".to_owned();
    frame_n(&mut ctx, &mut target, &mut app, 2);
    click_text_top(&mut ctx, &mut target, &mut app, "创建项目");
    frame_n(&mut ctx, &mut target, &mut app, 6);
    assert_eq!(app.screen, Screen::Project);
    let root = parent.join("坏表后新项目");
    assert_eq!(app.workspace.as_ref().expect("项目应创建并打开").root, root);
    assert!(root.join("project.toml").is_file());
    match library::load_registry(&registry_path) {
        RegistryLoad::Loaded(registry) => assert_eq!(registry.paths, vec![root.clone()]),
        other => panic!("新登记表应合法: {other:?}"),
    }
    let bak = registry_path.with_file_name("projects.toml.bak");
    assert_eq!(
        std::fs::read_to_string(&bak).unwrap(),
        corrupt_text,
        "原损坏文件应留成 .bak"
    );

    app.back_to_home().expect("回首页");
    frame_n(&mut ctx, &mut target, &mut app, 6);
    assert!(app.library.registry_corrupt.is_none());
    assert!(!all_text_contains(&ctx, "项目登记表损坏"));
    assert!(find_exact_text_rect(&ctx, "坏表后新项目").is_some());
}

// ---------------------------------------------------------------------------
// 首页项目视图：行字段、搜索、筛选、排序、空态
// ---------------------------------------------------------------------------

#[test]
fn home_rows_show_project_metadata_and_search_filter_sort_work() {
    let dir = TempDir::new("home-rows");
    let settings = dir.join("ui.toml");
    let alpha = dir.join("Alpha项目");
    make_project(&alpha, "Alpha项目", &settings);
    set_project_meta(&alpha, "Alpha项目", Some("关于年度总结的说明"), &["工作", "综合"]);
    let doc_a1 = project::create_document(&alpha, "Alpha公文一", SystemTime::now()).unwrap();
    set_doc_date(&alpha, &doc_a1, "Alpha公文一", None);
    let doc_a2 = project::create_document(&alpha, "Alpha公文二", SystemTime::now()).unwrap();
    set_doc_date(&alpha, &doc_a2, "Alpha公文二", None);
    std::thread::sleep(Duration::from_millis(40));
    let beta = dir.join("Beta项目");
    make_project(&beta, "Beta项目", &settings);
    set_project_meta(&beta, "Beta项目", Some("生活记录"), &["个人"]);
    let doc_b = project::create_document(&beta, "Beta内部公文", SystemTime::now()).unwrap();
    set_doc_date(&beta, &doc_b, "Beta内部公文", None);
    write_registry(&settings, &[alpha.clone(), beta.clone()]);
    write_settings(&settings, Some(&beta), ThemePreference::Light, None);

    let (mut app, mut ctx, mut target) = start_home_app(&dir);
    assert_eq!(app.library.summaries.len(), 2);
    let alpha_rect = find_exact_text_rect(&ctx, "Alpha项目").expect("首页应显示 Alpha 行");
    assert!(
        max_luminance_spread(&target, alpha_rect) > 0.25,
        "项目名应清晰可见"
    );

    // 每行字段：名称、说明、项目标签、文档数、最近修改、上次打开。
    for text in [
        "Alpha项目",
        "Beta项目",
        "关于年度总结的说明",
        "生活记录",
        "工作",
        "综合",
        "个人",
        "文档数：2",
        "文档数：1",
        "上次打开",
    ] {
        assert!(all_text_contains(&ctx, text), "首页行应显示 `{text}`");
    }
    assert!(
        count_text_contains(&ctx, "最近修改：20") >= 2,
        "有效项目应显示最近修改时间"
    );
    assert!(
        !all_text_contains(&ctx, "最近修改：—"),
        "有效项目的最近修改不应是占位横线"
    );
    // 项目行不显示公文标题（不混入单篇/公文信息）。
    assert!(!all_text_contains(&ctx, "Alpha公文一"));
    assert!(!all_text_contains(&ctx, "Beta内部公文"));
    assert_home_forbidden(&ctx, "首页");

    let beta_y = row_y(&ctx, "Beta项目");
    let alpha_y = row_y(&ctx, "Alpha项目");
    let last_rect = find_exact_text_rect(&ctx, "上次打开").expect("应有上次打开标记");
    assert!(
        (last_rect.1 - beta_y).abs() < 64.0,
        "上次打开标记应位于 Beta 行"
    );
    assert!(beta_y < alpha_y, "默认最近修改倒序：Beta 应在 Alpha 上方");

    // 按说明搜索。
    app.library.search = "年度总结".to_owned();
    frame_n(&mut ctx, &mut target, &mut app, 2);
    assert!(find_exact_text_rect(&ctx, "Alpha项目").is_some());
    assert!(find_exact_text_rect(&ctx, "Beta项目").is_none());

    // 按标签搜索。
    app.library.search = "个人".to_owned();
    frame_n(&mut ctx, &mut target, &mut app, 2);
    assert!(find_exact_text_rect(&ctx, "Beta项目").is_some());
    assert!(find_exact_text_rect(&ctx, "Alpha项目").is_none());

    // 按名称搜索（不区分大小写）。
    app.library.search = "alpha".to_owned();
    frame_n(&mut ctx, &mut target, &mut app, 2);
    assert!(find_exact_text_rect(&ctx, "Alpha项目").is_some());
    assert!(find_exact_text_rect(&ctx, "Beta项目").is_none());

    // 不搜索公文正文：搜公文标题无结果 → 无匹配空态 + 清除入口。
    app.library.search = "Alpha公文一".to_owned();
    frame_n(&mut ctx, &mut target, &mut app, 2);
    assert!(all_text_contains(&ctx, "没有匹配的项目"));
    assert!(all_text_contains(&ctx, "没有符合当前搜索或标签筛选的项目。"));
    assert!(all_text_contains(&ctx, "清除搜索和筛选"));
    click_text_top(&mut ctx, &mut target, &mut app, "清除搜索和筛选");
    frame_n(&mut ctx, &mut target, &mut app, 2);
    assert!(app.library.search.is_empty());
    assert!(app.library.tag_filter.is_none());
    assert!(find_exact_text_rect(&ctx, "Alpha项目").is_some());
    assert!(find_exact_text_rect(&ctx, "Beta项目").is_some());

    // 标签筛选（点工具栏 chip“工作”）。
    click_text_top(&mut ctx, &mut target, &mut app, "工作");
    frame_n(&mut ctx, &mut target, &mut app, 2);
    assert_eq!(app.library.tag_filter.as_deref(), Some("工作"));
    assert!(find_exact_text_rect(&ctx, "Alpha项目").is_some());
    assert!(find_exact_text_rect(&ctx, "Beta项目").is_none());

    // 标签筛选与搜索叠加无结果 → 清除。
    app.library.search = "生活记录".to_owned();
    frame_n(&mut ctx, &mut target, &mut app, 2);
    assert!(all_text_contains(&ctx, "没有匹配的项目"));
    click_text_top(&mut ctx, &mut target, &mut app, "清除搜索和筛选");
    frame_n(&mut ctx, &mut target, &mut app, 2);
    assert!(app.library.tag_filter.is_none());
    assert!(app.library.search.is_empty());

    // 排序：默认最近修改，切到名称后 Alpha 在上，再切回最近修改。
    assert_eq!(app.library.sort, ProjectSort::Recent);
    click_text_top(&mut ctx, &mut target, &mut app, "名称");
    frame_n(&mut ctx, &mut target, &mut app, 2);
    assert_eq!(app.library.sort, ProjectSort::Name);
    assert!(
        row_y(&ctx, "Alpha项目") < row_y(&ctx, "Beta项目"),
        "按名称升序 Alpha 在前"
    );
    click_text_top(&mut ctx, &mut target, &mut app, "最近修改");
    frame_n(&mut ctx, &mut target, &mut app, 2);
    assert_eq!(app.library.sort, ProjectSort::Recent);
    assert!(
        row_y(&ctx, "Beta项目") < row_y(&ctx, "Alpha项目"),
        "切回最近修改倒序"
    );
}

#[test]
fn tags_view_lists_counts_click_filters_and_empty_state() {
    let dir = TempDir::new("tags-view");
    let settings = dir.join("ui.toml");
    let p1 = dir.join("项目甲");
    make_project(&p1, "项目甲", &settings);
    set_project_meta(&p1, "项目甲", None, &["工作", "年度"]);
    let p2 = dir.join("项目乙");
    make_project(&p2, "项目乙", &settings);
    set_project_meta(&p2, "项目乙", None, &["工作"]);
    let p3 = dir.join("项目丙");
    make_project(&p3, "项目丙", &settings);
    set_project_meta(&p3, "项目丙", None, &[]);
    write_registry(&settings, &[p1.clone(), p2.clone(), p3.clone()]);
    write_settings(&settings, None, ThemePreference::Light, None);

    let (mut app, mut ctx, mut target) = start_home_app(&dir);
    click_text_top(&mut ctx, &mut target, &mut app, "标签");
    frame_n(&mut ctx, &mut target, &mut app, 2);
    assert_eq!(app.library.view, HomeView::Tags);
    assert!(all_text_contains(&ctx, "工作"));
    assert!(all_text_contains(&ctx, "2 个项目"));
    assert!(all_text_contains(&ctx, "年度"));
    assert!(all_text_contains(&ctx, "1 个项目"));
    assert!(
        !all_text_contains(&ctx, "项目丙"),
        "无标签项目不出现在标签视图"
    );

    // 点击标签回到项目视图并筛选。
    click_text_top(&mut ctx, &mut target, &mut app, "年度");
    frame_n(&mut ctx, &mut target, &mut app, 2);
    assert_eq!(app.library.view, HomeView::Projects);
    assert_eq!(app.library.tag_filter.as_deref(), Some("年度"));
    assert!(find_exact_text_rect(&ctx, "项目甲").is_some());
    assert!(find_exact_text_rect(&ctx, "项目乙").is_none());
    assert!(find_exact_text_rect(&ctx, "项目丙").is_none());
}

#[test]
fn tags_view_without_tags_shows_empty_state() {
    let dir = TempDir::new("tags-empty");
    let settings = dir.join("ui.toml");
    let p = dir.join("无标签项目");
    make_project(&p, "无标签项目", &settings);
    set_project_meta(&p, "无标签项目", None, &[]);
    write_registry(&settings, std::slice::from_ref(&p));
    write_settings(&settings, None, ThemePreference::Light, None);

    let (mut app, mut ctx, mut target) = start_home_app(&dir);
    click_text_top(&mut ctx, &mut target, &mut app, "标签");
    frame_n(&mut ctx, &mut target, &mut app, 3);
    assert_eq!(app.library.view, HomeView::Tags);
    assert!(all_text_contains(&ctx, "还没有项目标签"));
    assert!(all_text_contains(
        &ctx,
        "为项目添加标签后，这里会列出每个标签和对应的项目数。"
    ));
    assert!(!all_text_contains(&ctx, "无标签项目"), "标签视图不列出无标签项目");
}

// ---------------------------------------------------------------------------
// 新建 / 打开已有项目 / 移除登记
// ---------------------------------------------------------------------------

#[test]
fn new_project_from_home_creates_registers_and_opens_empty_project_page() {
    let dir = TempDir::new("new-project-ok");
    let settings = dir.join("ui.toml");
    write_registry(&settings, &[]);
    write_settings(&settings, None, ThemePreference::Light, None);
    let parent = dir.join("父目录");
    std::fs::create_dir_all(&parent).unwrap();

    let (mut app, mut ctx, mut target) = start_home_app(&dir);
    assert!(all_text_contains(&ctx, "还没有项目"));
    assert!(all_text_contains(&ctx, "打开已有项目"));
    assert!(all_text_contains(&ctx, "新建项目"));

    let new_rect = find_exact_text_rect(&ctx, "新建项目").expect("应有新建项目入口");
    click_expect_folder_dialog(&mut ctx, &mut target, &mut app, new_rect);
    app.handle_folder_dialog_result(home::NEW_PROJECT_PARENT_DIALOG_KEY, &parent);
    frame_n(&mut ctx, &mut target, &mut app, 4);
    assert!(all_text_contains(&ctx, "项目将新建在该父目录下"));
    assert!(all_text_contains(&ctx, "父目录："));
    assert!(all_text_contains(
        &ctx,
        &parent.to_string_lossy()
    ));

    // 名称非法：留在对话框内提示、不创建目录。
    app.library.new_project_name = "   ".to_owned();
    frame_n(&mut ctx, &mut target, &mut app, 2);
    click_text_top(&mut ctx, &mut target, &mut app, "创建项目");
    frame_n(&mut ctx, &mut target, &mut app, 4);
    assert!(
        all_text_contains(&ctx, "名称不能为空或纯空白"),
        "名称校验失败应在对话框内提示"
    );
    assert_eq!(app.screen, Screen::Home, "校验失败应留在首页对话框");
    assert!(app.workspace.is_none());

    // 目标目录已存在且非空：显示原因、不覆盖任何已有文件。
    let existing = parent.join("已存在项目");
    std::fs::create_dir_all(&existing).unwrap();
    std::fs::write(existing.join("保留.txt"), "不要覆盖").unwrap();
    app.library.new_project_name = "已存在项目".to_owned();
    frame_n(&mut ctx, &mut target, &mut app, 2);
    click_text_top(&mut ctx, &mut target, &mut app, "创建项目");
    frame_n(&mut ctx, &mut target, &mut app, 4);
    assert!(all_text_contains(&ctx, "不可用"), "目标非空应在对话框内提示原因");
    assert_eq!(app.screen, Screen::Home);
    assert!(app.workspace.is_none());
    assert_eq!(
        std::fs::read_to_string(existing.join("保留.txt")).unwrap(),
        "不要覆盖",
        "已有文件不得被覆盖"
    );
    assert!(!existing.join("project.toml").exists());

    // 合法名称：创建成功 → 登记 → 进入项目页空态。
    app.library.new_project_name = "新项目乙".to_owned();
    frame_n(&mut ctx, &mut target, &mut app, 2);
    click_text_top(&mut ctx, &mut target, &mut app, "创建项目");
    frame_n(&mut ctx, &mut target, &mut app, 6);

    assert_eq!(app.screen, Screen::Project);
    let root = parent.join("新项目乙");
    let ws = app.workspace.as_ref().expect("创建成功后应打开新项目");
    assert_eq!(ws.root, root);
    assert_eq!(ws.name, "新项目乙");
    assert!(root.join("project.toml").is_file());
    assert!(root.join("docs").is_dir());
    assert!(root.join(".dnx").is_dir(), "新建项目应初始化 .dnx");
    assert_eq!(
        load_settings(&settings).unwrap().last_project.as_deref(),
        Some(root.to_string_lossy().as_ref())
    );
    match library::load_registry(&library::registry_path(&settings)) {
        RegistryLoad::Loaded(registry) => assert_eq!(registry.paths, vec![root.clone()]),
        other => panic!("登记表应合法: {other:?}"),
    }
    assert!(all_text_contains(&ctx, "返回项目库"));
    assert!(all_text_contains(&ctx, "新项目乙"));
    assert!(all_text_contains(&ctx, "这个项目还没有公文"));
    assert!(all_text_contains(
        &ctx,
        "创建公文后，这里会列出每份公文的标题与成文日期。"
    ));
    assert_project_forbidden(&ctx, "项目页");

    // 返回项目库：首页列出新项目并带“上次打开”。
    click_text_top(&mut ctx, &mut target, &mut app, "返回项目库");
    frame_n(&mut ctx, &mut target, &mut app, 6);
    assert_eq!(app.screen, Screen::Home);
    assert!(app.workspace.is_none());
    assert!(find_exact_text_rect(&ctx, "新项目乙").is_some());
    assert!(all_text_contains(&ctx, "文档数：0"));
    assert!(all_text_contains(&ctx, "上次打开"));
}

#[test]
fn new_project_with_registry_write_failure_reports_and_keeps_directory() {
    let dir = TempDir::new("new-project-registry-fail");
    let settings = dir.join("ui.toml");
    write_registry(&settings, &[]);
    write_settings(&settings, None, ThemePreference::Light, None);
    let registry_path = library::registry_path(&settings);
    let before = std::fs::read_to_string(&registry_path).unwrap();
    set_readonly(&registry_path, true);
    let parent = dir.join("父目录");
    std::fs::create_dir_all(&parent).unwrap();

    let (mut app, mut ctx, mut target) = start_home_app(&dir);
    let new_rect = find_exact_text_rect(&ctx, "新建项目").expect("应有新建项目入口");
    click_expect_folder_dialog(&mut ctx, &mut target, &mut app, new_rect);
    app.handle_folder_dialog_result(home::NEW_PROJECT_PARENT_DIALOG_KEY, &parent);
    frame_n(&mut ctx, &mut target, &mut app, 4);
    app.library.new_project_name = "登记失败项目".to_owned();
    frame_n(&mut ctx, &mut target, &mut app, 2);
    click_text_top(&mut ctx, &mut target, &mut app, "创建项目");
    frame_n(&mut ctx, &mut target, &mut app, 6);
    set_readonly(&registry_path, false);

    assert_eq!(app.screen, Screen::Project, "项目仍按创建结果打开");
    let root = parent.join("登记失败项目");
    assert_eq!(app.workspace.as_ref().expect("项目已打开").root, root);
    assert!(root.join("project.toml").is_file(), "项目目录不得被删除");
    assert!(root.join("docs").is_dir());
    assert!(root.join(".dnx").is_dir());
    assert_eq!(
        std::fs::read_to_string(&registry_path).unwrap(),
        before,
        "登记表写失败时不改动原文件"
    );
    assert!(matches!(
        library::load_registry(&registry_path),
        RegistryLoad::Loaded(r) if r.paths.is_empty()
    ));
    let error = app.library.error.as_deref().expect("应提示未能登记");
    assert!(error.contains("项目已创建，但未能登记到项目库"), "{error}");
    assert!(
        all_text_contains(&ctx, "项目已创建，但未能登记到项目库"),
        "界面应明确提示未登记"
    );
    assert_eq!(
        load_settings(&settings).unwrap().last_project.as_deref(),
        Some(root.to_string_lossy().as_ref())
    );

    // 之后可通过“打开已有项目”重新登记。
    app.back_to_home().expect("回首页");
    frame_n(&mut ctx, &mut target, &mut app, 4);
    assert!(app.library.error.is_none());
    app.handle_folder_dialog_result(home::OPEN_EXISTING_DIALOG_KEY, &root);
    frame_n(&mut ctx, &mut target, &mut app, 4);
    assert_eq!(app.screen, Screen::Project);
    assert!(
        app.library.error.is_none(),
        "重新登记成功不应有错误: {:?}",
        app.library.error
    );
    match library::load_registry(&registry_path) {
        RegistryLoad::Loaded(registry) => assert_eq!(registry.paths, vec![root.clone()]),
        other => panic!("登记表应合法: {other:?}"),
    }
}

#[test]
fn open_existing_project_success_dedups_rejects_non_project_and_reports_registry_failure() {
    let dir = TempDir::new("open-existing");
    let settings = dir.join("ui.toml");
    let root = dir.join("已有项目");
    make_project(&root, "已有项目", &settings);
    let doc_id = project::create_document(&root, "已有公文", SystemTime::now()).unwrap();
    write_settings(&settings, None, ThemePreference::Light, None);
    write_registry(&settings, &[]);
    let registry_path = library::registry_path(&settings);

    let plain = dir.join("普通目录");
    std::fs::create_dir_all(&plain).unwrap();
    let bad_meta = dir.join("非法项目");
    std::fs::create_dir_all(&bad_meta).unwrap();
    std::fs::write(bad_meta.join("project.toml"), "tags = '不是数组'\n").unwrap();

    let (mut app, mut ctx, mut target) = start_home_app(&dir);
    assert!(all_text_contains(&ctx, "还没有项目"));

    // 非项目目录：留在首页显示带路径/原因的错误，不登记。
    app.handle_folder_dialog_result(home::OPEN_EXISTING_DIALOG_KEY, &plain);
    frame_n(&mut ctx, &mut target, &mut app, 4);
    assert_eq!(app.screen, Screen::Home);
    assert!(app.workspace.is_none());
    let error = app.library.error.as_deref().expect("非项目目录应报错");
    assert!(error.contains("目录不是 Docunexus 项目"), "{error}");
    assert!(error.contains("project.toml"), "{error}");
    assert!(
        all_text_contains(&ctx, "目录不是 Docunexus 项目"),
        "首页应显示错误条"
    );
    assert!(matches!(
        library::load_registry(&registry_path),
        RegistryLoad::Loaded(r) if r.paths.is_empty()
    ));

    // project.toml 不合法：失败且不登记。
    app.handle_folder_dialog_result(home::OPEN_EXISTING_DIALOG_KEY, &bad_meta);
    frame_n(&mut ctx, &mut target, &mut app, 4);
    assert_eq!(app.screen, Screen::Home);
    let error = app.library.error.as_deref().expect("坏 project.toml 应报错");
    assert!(error.contains("不合法"), "{error}");
    assert!(matches!(
        library::load_registry(&registry_path),
        RegistryLoad::Loaded(r) if r.paths.is_empty()
    ));

    // 打开合法项目：登记并进入项目页，错误清空。
    app.handle_folder_dialog_result(home::OPEN_EXISTING_DIALOG_KEY, &root);
    frame_n(&mut ctx, &mut target, &mut app, 6);
    assert_eq!(app.screen, Screen::Project);
    assert!(app.library.error.is_none(), "{:?}", app.library.error);
    match library::load_registry(&registry_path) {
        RegistryLoad::Loaded(registry) => assert_eq!(registry.paths, vec![root.clone()]),
        other => panic!("{other:?}"),
    }
    assert_eq!(
        load_settings(&settings).unwrap().last_project.as_deref(),
        Some(root.to_string_lossy().as_ref())
    );
    let _ = doc_id;

    // 重复打开去重。
    app.back_to_home().expect("回首页");
    frame_n(&mut ctx, &mut target, &mut app, 4);
    app.handle_folder_dialog_result(home::OPEN_EXISTING_DIALOG_KEY, &root);
    frame_n(&mut ctx, &mut target, &mut app, 6);
    match library::load_registry(&registry_path) {
        RegistryLoad::Loaded(registry) => {
            assert_eq!(registry.paths, vec![root.clone()], "重复打开不产生重复条目")
        }
        other => panic!("{other:?}"),
    }

    // 登记表写入失败：项目仍可打开，提示“项目已打开，但未能登记到项目库”。
    app.back_to_home().expect("回首页");
    frame_n(&mut ctx, &mut target, &mut app, 4);
    let before = std::fs::read_to_string(&registry_path).unwrap();
    set_readonly(&registry_path, true);
    app.handle_folder_dialog_result(home::OPEN_EXISTING_DIALOG_KEY, &root);
    frame_n(&mut ctx, &mut target, &mut app, 6);
    set_readonly(&registry_path, false);
    assert_eq!(app.screen, Screen::Project, "登记写失败仍应打开项目");
    assert_eq!(app.workspace.as_ref().expect("项目已打开").root, root);
    let error = app.library.error.as_deref().expect("应提示未能登记");
    assert!(error.contains("项目已打开，但未能登记到项目库"), "{error}");
    assert!(all_text_contains(&ctx, "项目已打开，但未能登记到项目库"));
    assert_eq!(std::fs::read_to_string(&registry_path).unwrap(), before);
}

#[test]
fn invalid_entries_are_listed_last_with_reason_and_remove_keeps_files() {
    let dir = TempDir::new("invalid-remove");
    let settings = dir.join("ui.toml");
    let good = dir.join("正常项目");
    make_project(&good, "正常项目", &settings);
    set_project_meta(&good, "正常项目", None, &["保留"]);
    std::fs::write(good.join("docs").join("保留.txt"), "保留内容").unwrap();

    let missing = dir.join("不存在项目");
    let bad_meta = dir.join("坏属性项目");
    std::fs::create_dir_all(&bad_meta).unwrap();
    std::fs::write(bad_meta.join("project.toml"), "tags = '不是数组'\n").unwrap();
    let not_project = dir.join("普通目录");
    std::fs::create_dir_all(&not_project).unwrap();

    write_registry(&settings, &[missing.clone(), good.clone(), bad_meta.clone()]);
    write_settings(&settings, None, ThemePreference::Light, None);
    let _ = not_project;

    let (mut app, mut ctx, mut target) = start_home_app(&dir);
    assert_eq!(app.library.summaries.len(), 3);

    let good_y = row_y(&ctx, "正常项目");
    let missing_y = row_y(&ctx, "不存在项目");
    let bad_y = row_y(&ctx, "坏属性项目");
    assert!(
        good_y < missing_y && good_y < bad_y,
        "失效条目应排在正常条目之后"
    );
    assert!(count_text_contains(&ctx, "失效条目") >= 2);
    assert!(all_text_contains(&ctx, "项目文件夹不存在"));
    assert!(all_text_contains(
        &ctx,
        &missing.to_string_lossy()
    ));
    assert!(all_text_contains(&ctx, "项目属性不合法"));

    // 失效条目不可打开。
    let missing_rect = find_exact_text_rect(&ctx, "不存在项目").expect("应显示失效条目名");
    let (mx, my) = rect_center(missing_rect);
    click_at(&mut ctx, &mut target, &mut app, mx, my);
    frame_n(&mut ctx, &mut target, &mut app, 3);
    assert_eq!(app.screen, Screen::Home, "失效条目不可打开");
    assert!(app.workspace.is_none());

    // 移除失效条目：确认框写明只移除登记不删除文件。
    open_remove_dialog(&mut ctx, &mut target, &mut app, "不存在项目");
    assert!(all_text_contains(&ctx, "从项目库移除「不存在项目」？"));
    assert!(all_text_contains(
        &ctx,
        "只从项目库列表移除，不删除项目文件夹和其中的公文、历史与资源。项目位置："
    ));
    assert!(all_text_contains(
        &ctx,
        &missing.to_string_lossy()
    ));
    click_text_top(&mut ctx, &mut target, &mut app, "从项目库移除");
    frame_n(&mut ctx, &mut target, &mut app, 6);
    assert!(
        find_exact_text_rect(&ctx, "不存在项目").is_none(),
        "移除后列表不再显示该失效条目"
    );
    assert!(
        !all_text_contains(&ctx, "项目文件夹不存在"),
        "对应的失效原因不再显示"
    );
    assert_eq!(count_text_contains(&ctx, "失效条目"), 1, "只剩另一条失效条目");
    assert!(all_text_contains(&ctx, "已从项目库移除「不存在项目」"));
    assert!(
        all_text_contains(&ctx, "只移除了登记，未删除任何项目文件夹和文件；登记路径："),
        "失效条目的提示不得声称文件仍在原位置"
    );
    assert!(
        !all_text_contains(&ctx, "仍保留在原位置"),
        "失效条目提示不得声称仍在原位置"
    );
    match library::load_registry(&library::registry_path(&settings)) {
        RegistryLoad::Loaded(registry) => {
            assert_eq!(registry.paths.len(), 2);
            assert!(registry.paths.iter().all(|p| !library::paths_match(p, &missing)));
        }
        other => panic!("登记表应合法: {other:?}"),
    }

    // 移除正常项目登记后磁盘文件仍在。
    app.remove_project_from_library(&good).expect("应能移除登记");
    frame_n(&mut ctx, &mut target, &mut app, 4);
    assert!(
        find_exact_text_rect(&ctx, "正常项目").is_none(),
        "移除后正常项目不再显示在列表"
    );
    assert!(find_exact_text_rect(&ctx, "坏属性项目").is_some());
    assert!(good.join("project.toml").is_file(), "移除登记不得删除 project.toml");
    assert_eq!(
        std::fs::read_to_string(good.join("docs").join("保留.txt")).unwrap(),
        "保留内容"
    );
    assert!(bad_meta.join("project.toml").is_file());
    assert!(all_text_contains(&ctx, "已从项目库移除「正常项目」"));
    assert!(
        all_text_contains(&ctx, "只移除了登记，项目文件夹和其中的文件仍保留在原位置"),
        "正常项目移除后仍提示文件保留在原位置"
    );
}

#[test]
fn removing_current_project_returns_home_clears_last_project_and_keeps_files() {
    let dir = TempDir::new("remove-current");
    let settings = dir.join("ui.toml");
    let root = dir.join("当前项目");
    make_project(&root, "当前项目", &settings);
    set_project_meta(&root, "当前项目", None, &["当前"]);
    std::fs::write(root.join("docs").join("保留.txt"), "内容").unwrap();
    write_registry(&settings, std::slice::from_ref(&root));
    write_settings(&settings, Some(&root), ThemePreference::Light, None);

    let (mut app, mut ctx, mut target) = start_home_app(&dir);
    assert!(all_text_contains(&ctx, "上次打开"));
    app.open_project_from_library(&root).expect("打开项目");
    frame_n(&mut ctx, &mut target, &mut app, 4);
    assert_eq!(app.screen, Screen::Project);
    assert!(app.workspace.is_some());

    app.remove_project_from_library(&root).expect("移除当前项目登记");
    assert_eq!(app.screen, Screen::Home, "移除当前项目应先回首页");
    assert!(app.workspace.is_none(), "当前项目视图应关闭");
    assert!(app.editor.is_none());
    assert!(app.library.error.is_none());
    assert!(
        app.library
            .message
            .as_deref()
            .unwrap_or("")
            .contains("已从项目库移除「当前项目」")
    );
    frame_n(&mut ctx, &mut target, &mut app, 4);
    assert!(all_text_contains(&ctx, "还没有项目"), "移除后登记表为空");
    assert!(all_text_contains(&ctx, "已从项目库移除「当前项目」"));
    assert_eq!(
        load_settings(&settings).unwrap().last_project,
        None,
        "匹配的 last_project 应清空"
    );
    assert!(root.join("project.toml").is_file(), "不得删除项目文件");
    assert_eq!(
        std::fs::read_to_string(root.join("docs").join("保留.txt")).unwrap(),
        "内容"
    );
    assert!(matches!(
        library::load_registry(&library::registry_path(&settings)),
        RegistryLoad::Loaded(r) if r.paths.is_empty()
    ));
}

// ---------------------------------------------------------------------------
// 项目页骨架与不可出现的内容
// ---------------------------------------------------------------------------

#[test]
fn project_page_shows_effective_dates_broken_docs_and_navigates_to_writing() {
    let dir = TempDir::new("project-page");
    let settings = dir.join("ui.toml");
    let root = dir.join("公文项目");
    make_project(&root, "公文项目", &settings);
    save_project_meta(
        &root.join("project.toml"),
        &ProjectMeta {
            name: Some("公文项目".to_owned()),
            title: Some("项目默认标题".to_owned()),
            signature: Some("某某办公室".to_owned()),
            date: Some("2026年12月31日".to_owned()),
            description: Some("用于项目页测试".to_owned()),
            tags: vec!["项目标签甲".to_owned()],
        },
    )
    .unwrap();
    let now = SystemTime::now();
    let id1 = project::create_document(&root, "公文甲", now).unwrap();
    set_doc_date(&root, &id1, "公文甲", Some("2026年1月2日"));
    let id2 = project::create_document(&root, "公文乙", now).unwrap();
    set_doc_date(&root, &id2, "公文乙", None);
    let id3 = project::create_document(&root, "坏公文", now).unwrap();
    std::fs::write(root.join("docs").join(&id3).join("属性.toml"), "doc-id = \n").unwrap();
    write_registry(&settings, std::slice::from_ref(&root));
    write_settings(&settings, None, ThemePreference::Light, None);

    let (mut app, mut ctx, mut target) = start_home_app(&dir);
    let name_rect = find_exact_text_rect(&ctx, "公文项目").expect("首页应显示项目名");
    let (nx, ny) = rect_center(name_rect);
    click_at(&mut ctx, &mut target, &mut app, nx, ny);
    frame_n(&mut ctx, &mut target, &mut app, 6);
    assert_eq!(app.screen, Screen::Project, "点击项目行应进入项目页");
    assert!(app.editor.is_none(), "项目页不自动打开公文");
    assert!(app.library.error.is_none());

    assert!(all_text_contains(&ctx, "返回项目库"));
    assert!(all_text_contains(&ctx, "公文项目"));
    assert!(all_text_contains(&ctx, "公文甲"));
    assert!(all_text_contains(&ctx, "公文乙"));
    assert!(
        all_text_contains(&ctx, "成文日期：2026年1月2日"),
        "文档级成文日期覆盖应显示"
    );
    assert!(
        all_text_contains(&ctx, "成文日期：2026年12月31日"),
        "缺省时回落项目级成文日期"
    );
    let broken_rect =
        find_text_rect(&ctx, &id3).unwrap_or_else(|| panic!("项目页应显示损坏公文 {id3}"));
    let date_rect = find_exact_text_rect(&ctx, "成文日期：2026年1月2日").expect("应有成文日期");
    assert!(
        broken_rect.3 - broken_rect.1 > (date_rect.3 - date_rect.1) * 1.5,
        "损坏原因应换行完整显示，不得被截成单行"
    );
    assert!(
        all_text_contains(&ctx, "属性.toml")
            || all_text_contains(&ctx, "doc-id")
            || all_text_contains(&ctx, "TOML"),
        "损坏公文应带原因"
    );
    let row1_y = find_exact_text_rect(&ctx, "公文甲").unwrap().1;
    let row2_y = find_exact_text_rect(&ctx, "公文乙").unwrap().1;
    assert!(
        row1_y < broken_rect.1 && row2_y < broken_rect.1,
        "损坏公文排在正常公文之后"
    );
    assert_project_forbidden(&ctx, "项目页");
    assert!(all_text_contains(&ctx, "用于项目页测试"), "项目页显示项目说明");
    assert!(all_text_contains(&ctx, "项目标签甲"), "项目页显示项目标签");
    assert!(all_text_contains(&ctx, "文档数：2"), "文档数只计可读公文，不含损坏条目");
    assert!(all_text_contains(&ctx, "新建公文"), "项目页应有新建公文入口");
    assert!(all_text_contains(&ctx, "项目设置"), "项目页应有项目设置入口");

    // 点击损坏公文不可打开。
    let (bx, by) = rect_center(broken_rect);
    click_at(&mut ctx, &mut target, &mut app, bx, by);
    frame_n(&mut ctx, &mut target, &mut app, 4);
    assert_eq!(app.screen, Screen::Project);
    assert!(app.editor.is_none());
    assert!(app.sidebar_state.selected_doc.is_none());

    // 点击可读公文进入现有写作页。
    let doc_rect = find_exact_text_rect(&ctx, "公文乙").expect("应有可读公文行");
    let (dx, dy) = rect_center(doc_rect);
    click_at(&mut ctx, &mut target, &mut app, dx, dy);
    frame_n(&mut ctx, &mut target, &mut app, 6);
    assert_eq!(app.screen, Screen::Writing);
    assert_eq!(app.sidebar_state.selected_doc.as_deref(), Some(id2.as_str()));
    assert_eq!(app.editor.as_ref().expect("应加载编辑会话").doc_id, id2);

    // 返回项目页（公开导航方法）：刷新列表。
    app.back_to_project().expect("返回项目页");
    frame_n(&mut ctx, &mut target, &mut app, 4);
    assert_eq!(app.screen, Screen::Project);
    assert!(app.editor.is_none());
    assert!(app.workspace.is_some());
    assert!(all_text_contains(&ctx, "成文日期：2026年1月2日"));

    // 点“返回项目库”：关闭项目视图回首页，首页显示项目（正常公文 2 份）。
    click_text_top(&mut ctx, &mut target, &mut app, "返回项目库");
    frame_n(&mut ctx, &mut target, &mut app, 6);
    assert_eq!(app.screen, Screen::Home);
    assert!(app.workspace.is_none());
    assert!(find_exact_text_rect(&ctx, "公文项目").is_some());
    assert!(all_text_contains(&ctx, "文档数：2"));
    let _ = id1;
}

#[test]
fn home_and_project_screens_have_no_history_settings_or_font_guidance() {
    let dir = TempDir::new("forbidden-scan");
    let settings = dir.join("ui.toml");
    let root = dir.join("扫描项目");
    make_project(&root, "扫描项目", &settings);
    set_project_meta(&root, "扫描项目", Some("中性说明文本"), &["分类甲"]);
    let doc_id = project::create_document(&root, "扫描公文标题", SystemTime::now()).unwrap();
    write_registry(&settings, std::slice::from_ref(&root));
    write_settings(&settings, None, ThemePreference::Light, None);

    let (mut app, mut ctx, mut target) = start_home_app(&dir);
    for required in [
        "Docunexus",
        "项目",
        "标签",
        "项目库",
        "打开已有项目",
        "新建项目",
        "扫描项目",
        "分类甲",
        "设置",
    ] {
        assert!(all_text_contains(&ctx, required), "首页应出现 `{required}`");
    }
    assert_home_forbidden(&ctx, "首页");
    for extra in [
        "项目设置",
        "项目标签",
        "公文标签",
        "字体配置",
        "字体引导",
    ] {
        assert!(!all_text_contains(&ctx, extra), "首页不应出现 `{extra}`");
    }
    assert!(
        !all_text_contains(&ctx, "扫描公文标题"),
        "项目行不显示公文信息"
    );

    app.handle_folder_dialog_result(home::OPEN_EXISTING_DIALOG_KEY, &root);
    frame_n(&mut ctx, &mut target, &mut app, 6);
    assert_eq!(app.screen, Screen::Project);
    for required in [
        "返回项目库",
        "扫描项目",
        "中性说明文本",
        "分类甲",
        "文档数：1",
        "扫描公文标题",
        "成文日期：",
        "新建公文",
        "项目设置",
    ] {
        assert!(all_text_contains(&ctx, required), "项目页应出现 `{required}`");
    }
    assert_project_forbidden(&ctx, "项目页");
    for extra in ["项目标签", "公文标签", "字体配置", "字体引导"] {
        assert!(!all_text_contains(&ctx, extra), "项目页不应出现 `{extra}`");
    }
    let _ = doc_id;
}

#[test]
fn missing_fonts_enters_home_with_badge_and_valid_fonts_also_enters_home() {
    let dir = TempDir::new("font-gate-home");
    let mut missing = DnxApp::new(
        dir.join("ui.toml"),
        dir.join("fonts.toml"),
        dir.join("templates"),
    );
    assert_eq!(missing.screen, Screen::Home, "字体配置缺失仍进入首页（S5.8 非阻断）");
    assert!(!missing.font_state.is_available());
    let (mut ctx, mut target) = new_context_and_target(missing.cpui_theme());
    frame_n(&mut ctx, &mut target, &mut missing, 4);
    assert!(all_text_contains(&ctx, "项目库"), "首页标题应可见");
    assert!(all_text_contains(&ctx, "还没有项目"));
    assert!(all_text_contains(&ctx, "字体未配置"), "顶栏应显示常驻字体提示");
    assert!(!all_text_contains(&ctx, "配置公文字体"), "不再有字体门禁页");
    assert!(!all_text_contains(&ctx, "保存并继续"));

    write_valid_fonts(&dir);
    let (app, ctx, _target) = start_home_app(&dir);
    assert!(app.font_state.is_available());
    assert_eq!(app.screen, Screen::Home);
    assert!(all_text_contains(&ctx, "Docunexus"));
    assert!(all_text_contains(&ctx, "还没有项目"));
    assert!(!all_text_contains(&ctx, "字体未配置"), "有效字体时不显示提示");
}
