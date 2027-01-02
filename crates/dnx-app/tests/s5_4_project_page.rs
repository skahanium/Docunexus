//! S5.4 离屏集成测试：项目页完整头部与公文列表、空态、新建公文、项目设置六字段与防抖保存、
//! 保存后项目页/首页摘要联动、空名称回退、不可读保护、旧设置抽屉无项目分区、移除登记与失败保留。
//!
//! 文字定位用 Context::accessibility() 节点矩形并核对像素；输入走真实焦点与按键/文本事件。

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime};

use cpui::accesskit::Role;
use cpui::{Context, FontSet, Key, Offscreen, Theme};
use dnx_app::attrs::ProjectAttrs;
use dnx_app::autosave::SaveState;
use dnx_app::library::{self, ProjectRegistry, RegistryLoad};
use dnx_app::project;
use dnx_app::settings::{AppSettings, ThemePreference, load_settings, save_settings};
use dnx_app::ui::{DnxApp, Screen};
use dnx_doc::{DocMeta, ProjectMeta, load_doc_meta, load_project_meta, save_doc_meta, save_project_meta};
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

fn count_exact_text(ctx: &Context, exact: &str) -> usize {
    let tree = ctx.accessibility();
    tree.nodes
        .iter()
        .filter(|(_, n)| n.label() == Some(exact) || n.value() == Some(exact))
        .count()
}

#[derive(Debug, Clone)]
struct NodeView {
    label: String,
    value: String,
    role: Role,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
}

impl NodeView {
    fn center(&self) -> (f32, f32) {
        (self.x + self.w / 2.0, self.y + self.h / 2.0)
    }
}

fn nodes(ctx: &Context) -> Vec<NodeView> {
    let tree = ctx.accessibility();
    tree.nodes
        .iter()
        .filter_map(|(_, node)| {
            let bounds = node.bounds()?;
            if bounds.width() <= 0.0 || bounds.height() <= 0.0 {
                return None;
            }
            Some(NodeView {
                label: node.label().unwrap_or("").to_owned(),
                value: node.value().unwrap_or("").to_owned(),
                role: node.role(),
                x: bounds.x0 as f32,
                y: bounds.y0 as f32,
                w: bounds.width() as f32,
                h: bounds.height() as f32,
            })
        })
        .collect()
}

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

fn input_by_name(ctx: &Context, name: &str) -> NodeView {
    nodes(ctx)
        .into_iter()
        .find(|node| {
            matches!(node.role, Role::TextInput | Role::MultilineTextInput)
                && (node.label == name || node.value == name)
        })
        .or_else(|| {
            nodes(ctx).into_iter().find(|node| {
                matches!(node.role, Role::TextInput | Role::MultilineTextInput)
                    && node.label.contains(name)
            })
        })
        .unwrap_or_else(|| {
            let names: Vec<String> = nodes(ctx)
                .into_iter()
                .filter(|n| matches!(n.role, Role::TextInput | Role::MultilineTextInput))
                .map(|n| format!("{}/{}", n.label, n.value))
                .collect();
            panic!("找不到输入框 {name}；现有输入框：{names:?}")
        })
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
        .unwrap_or_else(|| panic!("可访问性树里应能找到文字 {exact}"));
    let (x, y) = ((rect.0 + rect.2) / 2.0, (rect.1 + rect.3) / 2.0);
    click_at(ctx, target, app, x, y);
}

fn press_key(ctx: &mut Context, target: &mut Offscreen, app: &mut DnxApp, key: Key) {
    ctx.input.keys.push(key);
    ctx.frame(target, app);
    ctx.input.keys.clear();
}

fn type_text(ctx: &mut Context, target: &mut Offscreen, app: &mut DnxApp, text: &str) {
    ctx.input.text.push_str(text);
    ctx.frame(target, app);
    ctx.input.text.clear();
}

fn focus_input(ctx: &mut Context, target: &mut Offscreen, app: &mut DnxApp, name: &str) {
    let input = input_by_name(ctx, name);
    let (x, y) = input.center();
    click_at(ctx, target, app, x, y);
    frame_n(ctx, target, app, 2);
}

fn append_input(ctx: &mut Context, target: &mut Offscreen, app: &mut DnxApp, name: &str, text: &str) {
    focus_input(ctx, target, app, name);
    press_key(ctx, target, app, Key::End);
    type_text(ctx, target, app, text);
    frame_n(ctx, target, app, 2);
}

fn set_input(ctx: &mut Context, target: &mut Offscreen, app: &mut DnxApp, name: &str, text: &str) {
    focus_input(ctx, target, app, name);
    press_key(ctx, target, app, Key::SelectAll);
    if text.is_empty() {
        press_key(ctx, target, app, Key::Backspace);
    } else {
        type_text(ctx, target, app, text);
    }
    frame_n(ctx, target, app, 2);
}

fn wait_save_frame(ctx: &mut Context, target: &mut Offscreen, app: &mut DnxApp) {
    std::thread::sleep(Duration::from_millis(450));
    frame_n(ctx, target, app, 4);
}

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let seq = SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("dnx-s5_4-{}-{seq}-{tag}", std::process::id()));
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
    panic!("系统字体目录中找不到覆盖基本汉字的 CJK 字体文件");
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

fn set_project_meta(root: &Path, meta: &ProjectMeta) {
    save_project_meta(&root.join("project.toml"), meta).expect("写 project.toml");
}

fn write_settings(settings: &Path, last_project: Option<&Path>, theme: ThemePreference) {
    let value = AppSettings {
        theme,
        font_guide_dismissed: false,
        default_template: None,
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

fn start_app(dir: &TempDir) -> (DnxApp, Context, Offscreen) {
    if !dir.join("fonts.toml").exists() {
        write_valid_fonts(dir);
    }
    let mut app = DnxApp::new(dir.join("ui.toml"), dir.join("fonts.toml"), dir.join("templates"));
    assert!(app.font_state.is_available(), "有效字体配置应可用");
    assert_eq!(app.screen, Screen::Home);
    let (mut ctx, mut target) = new_context_and_target(app.cpui_theme());
    frame_n(&mut ctx, &mut target, &mut app, 4);
    (app, ctx, target)
}

fn create_project_fixture(dir: &TempDir, folder: &str, meta: ProjectMeta) -> PathBuf {
    let settings = dir.join("ui.toml");
    let root = dir.join(folder);
    project::create_project(&root, meta.name.as_deref().unwrap_or(folder), &settings).expect("建项目");
    set_project_meta(&root, &meta);
    write_registry(&settings, std::slice::from_ref(&root));
    write_settings(&settings, None, ThemePreference::Light);
    root
}

fn assert_project_forbidden(ctx: &Context, where_: &str) {
    for word in ["历史", "提交", "提交记录", "版本数", "字体", "导出", "公文标签"] {
        assert!(!all_text_contains(ctx, word), "{where_} 不应出现 {word}");
    }
}

fn set_readonly(path: &Path, readonly: bool) {
    let mut perms = std::fs::metadata(path).expect("metadata").permissions();
    perms.set_readonly(readonly);
    std::fs::set_permissions(path, perms).expect("set_permissions");
}

// ---------------------------------------------------------------------------
// 7 + 13：项目页头部、公文列表、损坏条目与空态
// ---------------------------------------------------------------------------

#[test]
fn project_page_shows_header_docs_counts_only_readable_and_blocks_broken() {
    let dir = TempDir::new("page-header");
    let meta = ProjectMeta {
        name: Some("完整项目".to_owned()),
        title: Some("项目默认标题".to_owned()),
        signature: Some("某某办公室".to_owned()),
        date: Some("2026年12月31日".to_owned()),
        description: Some("完整的项目说明".to_owned()),
        tags: vec!["工作".to_owned(), "年度".to_owned()],
    };
    let root = create_project_fixture(&dir, "完整项目目录", meta);
    let now = SystemTime::now();
    let id_a = project::create_document(&root, "公文甲", now).unwrap();
    let id_b = project::create_document(&root, "公文乙", now).unwrap();
    save_doc_meta(
        &root.join("docs").join(&id_a).join("属性.toml"),
        &DocMeta {
            doc_id: id_a.clone(),
            title: Some("公文甲".to_owned()),
            signature: None,
            date: Some("2026年1月2日".to_owned()),
        },
    )
    .unwrap();
    let id_broken = project::create_document(&root, "坏公文", now).unwrap();
    std::fs::write(root.join("docs").join(&id_broken).join("属性.toml"), "doc-id = \n").unwrap();

    let (mut app, mut ctx, mut target) = start_app(&dir);
    let rect = find_exact_text_rect(&ctx, "完整项目").expect("首页应显示项目");
    click_at(&mut ctx, &mut target, &mut app, (rect.0 + rect.2) / 2.0, (rect.1 + rect.3) / 2.0);
    frame_n(&mut ctx, &mut target, &mut app, 6);
    assert_eq!(app.screen, Screen::Project);

    for required in [
        "返回项目库",
        "完整项目",
        "完整的项目说明",
        "工作",
        "年度",
        "文档数：2",
        "公文甲",
        "公文乙",
        "成文日期：2026年1月2日",
        "成文日期：2026年12月31日",
        "新建公文",
        "项目设置",
    ] {
        assert!(all_text_contains(&ctx, required), "项目页应显示 {required}");
    }
    assert_project_forbidden(&ctx, "项目页");
    let broken_rect = find_exact_text_rect(&ctx, &format!("{id_broken}（")).or_else(|| {
        find_exact_text_rect(&ctx, &id_broken).or_else(|| {
            nodes(&ctx)
                .into_iter()
                .find(|n| n.label.contains(&id_broken) || n.value.contains(&id_broken))
                .map(|n| (n.x, n.y, n.x + n.w, n.y + n.h))
        })
    });
    let broken_rect = broken_rect.expect("项目页应显示损坏公文目录名");
    // 损坏条目不计数（文档数：2），点击不打开。
    let (bx, by) = ((broken_rect.0 + broken_rect.2) / 2.0, (broken_rect.1 + broken_rect.3) / 2.0);
    click_at(&mut ctx, &mut target, &mut app, bx, by);
    frame_n(&mut ctx, &mut target, &mut app, 4);
    assert_eq!(app.screen, Screen::Project);
    assert!(app.editor.is_none());

    // 可读公文可打开进入写作页，返回项目页后仍显示完整头部。
    let row = find_exact_text_rect(&ctx, "公文乙").expect("可读公文行");
    click_at(&mut ctx, &mut target, &mut app, (row.0 + row.2) / 2.0, (row.1 + row.3) / 2.0);
    frame_n(&mut ctx, &mut target, &mut app, 6);
    assert_eq!(app.screen, Screen::Writing);
    assert_eq!(app.editor.as_ref().unwrap().doc_id, id_b);
    app.back_to_project().expect("返回项目页");
    frame_n(&mut ctx, &mut target, &mut app, 4);
    assert!(all_text_contains(&ctx, "文档数：2"));
    assert_project_forbidden(&ctx, "项目页");
    let _ = id_broken;
}

#[test]
fn empty_project_page_shows_empty_state_and_new_doc_entry() {
    let dir = TempDir::new("empty-page");
    let meta = ProjectMeta {
        name: Some("空项目".to_owned()),
        ..ProjectMeta::default()
    };
    let root = create_project_fixture(&dir, "空项目", meta);
    assert!(root.is_dir());
    let (mut app, mut ctx, mut target) = start_app(&dir);
    let rect = find_exact_text_rect(&ctx, "空项目").expect("首页应显示空项目");
    click_at(&mut ctx, &mut target, &mut app, (rect.0 + rect.2) / 2.0, (rect.1 + rect.3) / 2.0);
    frame_n(&mut ctx, &mut target, &mut app, 6);
    assert_eq!(app.screen, Screen::Project);
    assert!(all_text_contains(&ctx, "这个项目还没有公文"));
    assert!(all_text_contains(&ctx, "文档数：0"));
    assert!(
        count_exact_text(&ctx, "新建公文") >= 2,
        "空态应提供独立的新建公文入口（顶部与空态各一个）"
    );
    assert!(all_text_contains(&ctx, "项目设置"));
    assert_project_forbidden(&ctx, "项目页");
}

// ---------------------------------------------------------------------------
// 8：项目设置六字段、防抖保存、.bak 与标签 chips
// ---------------------------------------------------------------------------

#[test]
fn project_settings_edit_six_fields_debounce_save_bak_and_chips() {
    let dir = TempDir::new("settings-six");
    let meta = ProjectMeta {
        name: Some("配置项目".to_owned()),
        title: Some("默认标题原".to_owned()),
        signature: Some("原署名".to_owned()),
        date: Some("2026年12月31日".to_owned()),
        description: Some("初始说明".to_owned()),
        tags: vec!["旧标签".to_owned()],
    };
    let root = create_project_fixture(&dir, "配置项目", meta);
    let _doc_id = project::create_document(&root, "配置公文", SystemTime::now()).unwrap();
    let before_bytes = std::fs::read(root.join("project.toml")).unwrap();

    let (mut app, mut ctx, mut target) = start_app(&dir);
    app.open_project_from_library(&root).expect("打开项目");
    frame_n(&mut ctx, &mut target, &mut app, 4);
    click_text(&mut ctx, &mut target, &mut app, "项目设置");
    frame_n(&mut ctx, &mut target, &mut app, 4);
    for label in ["项目名称", "说明", "标签", "默认标题", "默认署名", "默认成文日期"] {
        assert!(
            nodes(&ctx).iter().any(|n| (n.label == label || n.value == label)
                || n.label.contains(label)),
            "项目设置应显示字段 {label}"
        );
    }

    append_input(&mut ctx, &mut target, &mut app, "项目名称", "改");
    append_input(&mut ctx, &mut target, &mut app, "说明", "增补");
    append_input(&mut ctx, &mut target, &mut app, "标签", "，新标签, 旧标签, 新标签");
    append_input(&mut ctx, &mut target, &mut app, "默认标题", "（默）");
    append_input(&mut ctx, &mut target, &mut app, "默认署名", "（署）");
    append_input(&mut ctx, &mut target, &mut app, "默认成文日期", "（期）");
    frame_n(&mut ctx, &mut target, &mut app, 2);

    assert!(
        matches!(
            app.project_attrs.as_ref().unwrap().save_state(),
            SaveState::Pending { .. }
        ),
        "输入后应进入 400ms 防抖待保存"
    );
    assert!(
        all_text_contains(&ctx, "新标签"),
        "标签预览 chips 应随输入立即更新（含忽略大小写去重后的首次写法）"
    );
    assert!(
        !std::fs::read_to_string(root.join("project.toml"))
            .unwrap()
            .contains("配置项目改"),
        "防抖未到点不应写盘"
    );

    wait_save_frame(&mut ctx, &mut target, &mut app);
    assert_eq!(
        app.project_attrs.as_ref().unwrap().save_state(),
        &SaveState::Clean,
        "防抖到点保存成功"
    );
    assert!(all_text_contains(&ctx, "已保存"));
    let saved = load_project_meta(&root.join("project.toml")).unwrap();
    assert_eq!(saved.name.as_deref(), Some("配置项目改"));
    assert_eq!(saved.description.as_deref(), Some("初始说明增补"));
    assert_eq!(
        saved.tags,
        vec!["旧标签".to_owned(), "新标签".to_owned()],
        "全角/半角逗号拆分、去重并保留首次写法"
    );
    assert_eq!(saved.title.as_deref(), Some("默认标题原（默）"));
    assert_eq!(saved.signature.as_deref(), Some("原署名（署）"));
    assert_eq!(saved.date.as_deref(), Some("2026年12月31日（期）"));
    assert_eq!(
        std::fs::read(root.join("project.toml.bak")).unwrap(),
        before_bytes,
        ".bak 是保存前的 project.toml 内容"
    );

    // 关闭对话框：关闭前 flush 成功；页面头部与公文行生效日期刷新。
    click_text(&mut ctx, &mut target, &mut app, "关闭");
    frame_n(&mut ctx, &mut target, &mut app, 4);
    assert!(!app.project_page.settings_open);
    assert!(all_text_contains(&ctx, "配置项目改"));
    assert!(all_text_contains(&ctx, "初始说明增补"));
    assert!(all_text_contains(&ctx, "成文日期：2026年12月31日（期）"));
}

// ---------------------------------------------------------------------------
// 9：保存后项目页/首页联动、标签筛选失效与空名称回退
// ---------------------------------------------------------------------------

#[test]
fn project_settings_save_refreshes_page_home_summary_and_blank_name_falls_back() {
    let dir = TempDir::new("settings-refresh");
    let meta = ProjectMeta {
        name: Some("刷新项目".to_owned()),
        description: Some("旧项目说明".to_owned()),
        tags: vec!["旧标签".to_owned(), "即将移除".to_owned()],
        ..ProjectMeta::default()
    };
    let root = create_project_fixture(&dir, "原始目录名", meta);
    let _doc_id = project::create_document(&root, "刷新公文", SystemTime::now()).unwrap();

    let (mut app, mut ctx, mut target) = start_app(&dir);
    // 首页缓存了初始摘要，并带一个之后将失效的标签筛选。
    assert!(app.library.summaries.iter().any(|s| s.name == "刷新项目"));
    app.library.tag_filter = Some("即将移除".to_owned());
    frame_n(&mut ctx, &mut target, &mut app, 3);

    let rect = find_exact_text_rect(&ctx, "刷新项目").expect("首页项目行");
    click_at(&mut ctx, &mut target, &mut app, (rect.0 + rect.2) / 2.0, (rect.1 + rect.3) / 2.0);
    frame_n(&mut ctx, &mut target, &mut app, 6);
    assert_eq!(app.screen, Screen::Project);

    click_text(&mut ctx, &mut target, &mut app, "项目设置");
    frame_n(&mut ctx, &mut target, &mut app, 4);
    append_input(&mut ctx, &mut target, &mut app, "项目名称", "改名");
    append_input(&mut ctx, &mut target, &mut app, "说明", "已更新");
    set_input(&mut ctx, &mut target, &mut app, "标签", "旧标签, 新标签, 共享标签");
    wait_save_frame(&mut ctx, &mut target, &mut app);
    assert_eq!(app.project_attrs.as_ref().unwrap().save_state(), &SaveState::Clean);

    // 保存后：项目页头部刷新，首页摘要缓存同步更新，失效标签筛选被清掉。
    assert_eq!(app.workspace.as_ref().unwrap().name, "刷新项目改名");
    for required in ["刷新项目改名", "旧项目说明已更新", "新标签", "共享标签"] {
        assert!(all_text_contains(&ctx, required), "项目页头部应显示 {required}");
    }
    let summary = app
        .library
        .summaries
        .iter()
        .find(|s| s.root == root)
        .expect("首页摘要仍存在");
    assert_eq!(summary.name, "刷新项目改名");
    assert_eq!(summary.description.as_deref(), Some("旧项目说明已更新"));
    assert_eq!(
        summary.tags,
        vec!["旧标签".to_owned(), "新标签".to_owned(), "共享标签".to_owned()]
    );
    assert!(
        app.library.tag_filter.is_none(),
        "已消失的标签筛选应在保存后失效清除"
    );
    click_text(&mut ctx, &mut target, &mut app, "关闭");
    frame_n(&mut ctx, &mut target, &mut app, 4);

    // 返回首页：首页行同步新名称 / 说明 / 标签。
    click_text(&mut ctx, &mut target, &mut app, "返回项目库");
    frame_n(&mut ctx, &mut target, &mut app, 6);
    assert_eq!(app.screen, Screen::Home);
    for required in ["刷新项目改名", "旧项目说明已更新", "新标签", "共享标签"] {
        assert!(all_text_contains(&ctx, required), "首页行应显示 {required}");
    }

    // 再次打开项目：清空名称/说明/标签后保存，名称回退文件夹名，空说明/标签不显示。
    let rect = find_exact_text_rect(&ctx, "刷新项目改名").expect("首页新名称行");
    click_at(&mut ctx, &mut target, &mut app, (rect.0 + rect.2) / 2.0, (rect.1 + rect.3) / 2.0);
    frame_n(&mut ctx, &mut target, &mut app, 6);
    click_text(&mut ctx, &mut target, &mut app, "项目设置");
    frame_n(&mut ctx, &mut target, &mut app, 4);
    set_input(&mut ctx, &mut target, &mut app, "项目名称", "");
    set_input(&mut ctx, &mut target, &mut app, "说明", "");
    set_input(&mut ctx, &mut target, &mut app, "标签", "");
    wait_save_frame(&mut ctx, &mut target, &mut app);
    assert_eq!(app.project_attrs.as_ref().unwrap().save_state(), &SaveState::Clean);

    let saved = load_project_meta(&root.join("project.toml")).unwrap();
    assert_eq!(saved.name, None, "空名称不写 name 键");
    assert_eq!(saved.description, None, "空说明不写 description 键");
    assert!(saved.tags.is_empty(), "空标签不写 tags 键");
    assert_eq!(
        app.workspace.as_ref().unwrap().name, "原始目录名",
        "项目名称为空时回退文件夹名"
    );
    assert_eq!(app.shell.project_name.as_deref(), Some("原始目录名"));
    click_text(&mut ctx, &mut target, &mut app, "关闭");
    frame_n(&mut ctx, &mut target, &mut app, 4);
    assert!(all_text_contains(&ctx, "原始目录名"));
    assert!(!all_text_contains(&ctx, "旧项目说明已更新"), "空说明不显示");
    assert!(!all_text_contains(&ctx, "新标签"), "空标签不显示");
    assert!(all_text_contains(&ctx, "文档数：1"));
    let _ = _doc_id;
}

#[test]
fn project_defaults_save_reloads_open_document_effective_meta_and_recomputes() {
    let dir = TempDir::new("defaults-open-doc");
    let meta = ProjectMeta {
        name: Some("默认属性项目".to_owned()),
        title: Some("项目默认标题".to_owned()),
        signature: Some("原署名".to_owned()),
        date: Some("2026年1月1日".to_owned()),
        ..ProjectMeta::default()
    };
    let root = create_project_fixture(&dir, "默认属性项目", meta);
    let doc_id = project::create_document(&root, "继承公文", SystemTime::now()).unwrap();
    let (mut app, mut ctx, mut target) = start_app(&dir);
    app.open_project_from_library(&root).expect("打开项目");
    app.open_document_in_current_project(&doc_id)
        .expect("打开公文");
    frame_n(&mut ctx, &mut target, &mut app, 5);
    assert_eq!(app.screen, Screen::Writing);
    {
        let session = app.editor.as_ref().unwrap();
        assert_eq!(session.meta.signature.as_deref(), Some("原署名"));
        assert_eq!(session.meta.date.as_deref(), Some("2026年1月1日"));
    }
    let compute_before = app.editor.as_ref().unwrap().draft.compute_count;

    // 保持编辑会话打开，在项目页项目设置里改默认署名与默认成文日期。
    app.screen = Screen::Project;
    frame_n(&mut ctx, &mut target, &mut app, 4);
    click_text(&mut ctx, &mut target, &mut app, "项目设置");
    frame_n(&mut ctx, &mut target, &mut app, 4);
    append_input(&mut ctx, &mut target, &mut app, "默认署名", "（新）");
    append_input(&mut ctx, &mut target, &mut app, "默认成文日期", "改");
    wait_save_frame(&mut ctx, &mut target, &mut app);
    assert_eq!(app.project_attrs.as_ref().unwrap().save_state(), &SaveState::Clean);

    let session = app.editor.as_ref().expect("编辑会话仍在");
    assert_eq!(
        session.meta.signature.as_deref(),
        Some("原署名（新）"),
        "项目默认保存后打开的公文应立即重新合并生效属性"
    );
    assert_eq!(session.meta.date.as_deref(), Some("2026年1月1日改"));

    // 回到写作页渲染编辑器：已被作废的校验缓存随即强制重算一次。
    app.screen = Screen::Writing;
    frame_n(&mut ctx, &mut target, &mut app, 4);
    assert!(
        app.editor.as_ref().unwrap().draft.compute_count > compute_before,
        "项目默认变化后应作废缓存并重算校验"
    );
    let session = app.editor.as_ref().unwrap();
    assert_eq!(session.meta.signature.as_deref(), Some("原署名（新）"));
    assert_eq!(session.meta.date.as_deref(), Some("2026年1月1日改"));
}

// ---------------------------------------------------------------------------
// 10：project.toml 不可读时禁止写盘、显示原因、关闭失败保留对话框与草稿
// ---------------------------------------------------------------------------

#[test]
fn unreadable_project_meta_refuses_write_and_close_keeps_dialog_and_draft() {
    let dir = TempDir::new("unreadable");
    let meta = ProjectMeta {
        name: Some("不可读项目".to_owned()),
        ..ProjectMeta::default()
    };
    let root = create_project_fixture(&dir, "不可读项目", meta);
    let (mut app, mut ctx, mut target) = start_app(&dir);
    app.open_project_from_library(&root).expect("打开项目");
    frame_n(&mut ctx, &mut target, &mut app, 4);

    // 模拟 project.toml 已变为非法内容、读取失败（原文件必须保持不动）。
    let bad = "这不是合法的 TOML = \n".to_owned();
    std::fs::write(root.join("project.toml"), &bad).unwrap();
    app.project_attrs = Some(ProjectAttrs::unreadable(&root, "模拟读取失败：非法 TOML"));
    frame_n(&mut ctx, &mut target, &mut app, 3);

    click_text(&mut ctx, &mut target, &mut app, "项目设置");
    frame_n(&mut ctx, &mut target, &mut app, 4);
    assert!(
        all_text_contains(&ctx, "项目级属性读取失败，为避免覆盖原文件未写盘"),
        "应显示读取失败原因"
    );
    append_input(&mut ctx, &mut target, &mut app, "项目名称", "追加");
    wait_save_frame(&mut ctx, &mut target, &mut app);
    assert!(
        matches!(
            app.project_attrs.as_ref().unwrap().save_state(),
            SaveState::Failed { .. }
        ),
        "不可读时保存必须失败"
    );
    assert!(
        all_text_contains(&ctx, "保存失败") && all_text_contains(&ctx, "未写盘"),
        "界面应显示保存失败原因，不得假装成功"
    );
    assert_eq!(
        std::fs::read_to_string(root.join("project.toml")).unwrap(),
        bad,
        "不可读时禁止覆盖原文件"
    );
    assert!(app.project_page.settings_open, "保存失败后对话框保持打开");

    // 关闭前 flush 失败：保留对话框、错误与草稿。
    let draft_before = app.project_attrs.as_ref().unwrap().name.clone();
    assert!(draft_before.ends_with("追加"));
    click_text(&mut ctx, &mut target, &mut app, "关闭");
    frame_n(&mut ctx, &mut target, &mut app, 4);
    assert!(app.project_page.settings_open, "关闭前保存失败不得静默关闭");
    assert_eq!(app.project_attrs.as_ref().unwrap().name, draft_before);
    assert!(
        all_text_contains(&ctx, "项目设置") && all_text_contains(&ctx, "保存失败"),
        "对话框与失败原因应保留"
    );
    assert_eq!(
        std::fs::read_to_string(root.join("project.toml")).unwrap(),
        bad
    );

    // Esc / 遮罩关闭同样先 flush；失败时重新打开对话框并保留草稿与错误。
    press_key(&mut ctx, &mut target, &mut app, Key::Escape);
    frame_n(&mut ctx, &mut target, &mut app, 5);
    assert!(app.project_page.settings_open, "Esc 关闭遇保存失败仍保留对话框状态");
    assert!(
        all_text_contains(&ctx, "项目级属性读取失败，为避免覆盖原文件未写盘"),
        "对话框应在下一帧重新打开并显示原因"
    );
    assert_eq!(app.project_attrs.as_ref().unwrap().name, draft_before);
    assert_eq!(
        std::fs::read_to_string(root.join("project.toml")).unwrap(),
        bad
    );
}

#[test]
fn project_settings_write_failure_shows_reason_keeps_draft_and_does_not_update_summary() {
    let dir = TempDir::new("settings-write-fail");
    let meta = ProjectMeta {
        name: Some("权限项目".to_owned()),
        description: Some("原说明".to_owned()),
        tags: vec!["原标签".to_owned()],
        ..ProjectMeta::default()
    };
    let root = create_project_fixture(&dir, "权限项目", meta);
    let project_toml = root.join("project.toml");
    let disk_before = std::fs::read(&project_toml).unwrap();
    let (mut app, mut ctx, mut target) = start_app(&dir);
    let rect = find_exact_text_rect(&ctx, "权限项目").expect("首页项目行");
    click_at(&mut ctx, &mut target, &mut app, (rect.0 + rect.2) / 2.0, (rect.1 + rect.3) / 2.0);
    frame_n(&mut ctx, &mut target, &mut app, 6);
    assert_eq!(app.screen, Screen::Project);

    set_readonly(&project_toml, true);
    click_text(&mut ctx, &mut target, &mut app, "项目设置");
    frame_n(&mut ctx, &mut target, &mut app, 4);
    append_input(&mut ctx, &mut target, &mut app, "项目名称", "改");
    wait_save_frame(&mut ctx, &mut target, &mut app);
    assert!(
        matches!(
            app.project_attrs.as_ref().unwrap().save_state(),
            SaveState::Failed { .. }
        ),
        "只读 project.toml 保存应失败"
    );
    assert_eq!(app.project_attrs.as_ref().unwrap().name, "权限项目改", "草稿保留");
    assert!(
        all_text_contains(&ctx, "保存失败") && all_text_contains(&ctx, "project.toml"),
        "对话框应显示带路径的保存失败原因"
    );
    assert_eq!(
        app.workspace.as_ref().unwrap().name, "权限项目",
        "保存失败不更新项目页头部名称"
    );
    let summary = app
        .library
        .summaries
        .iter()
        .find(|s| s.root == root)
        .expect("首页摘要");
    assert_eq!(summary.name, "权限项目", "保存失败不更新首页摘要");
    assert_eq!(
        std::fs::read(&project_toml).unwrap(),
        disk_before,
        "保存失败不改写 project.toml"
    );
    assert!(app.project_page.settings_open);

    click_text(&mut ctx, &mut target, &mut app, "关闭");
    frame_n(&mut ctx, &mut target, &mut app, 4);
    set_readonly(&project_toml, false);
    assert!(app.project_page.settings_open, "保存失败时关闭前 flush 不得静默关闭");
    assert_eq!(app.project_attrs.as_ref().unwrap().name, "权限项目改");
    assert!(
        all_text_contains(&ctx, "保存失败") && all_text_contains(&ctx, "未关闭"),
        "应显示关闭前保存失败原因"
    );
}

// ---------------------------------------------------------------------------
// 11：新建公文（空白拒绝、创建成功进入写作页、失败不产生半份公文）
// ---------------------------------------------------------------------------

#[test]
fn new_doc_dialog_rejects_blank_creates_document_and_opens_writing() {
    let dir = TempDir::new("new-doc");
    let meta = ProjectMeta {
        name: Some("新建公文项目".to_owned()),
        ..ProjectMeta::default()
    };
    let root = create_project_fixture(&dir, "新建公文项目", meta);
    let (mut app, mut ctx, mut target) = start_app(&dir);
    let rect = find_exact_text_rect(&ctx, "新建公文项目").expect("首页项目行");
    click_at(&mut ctx, &mut target, &mut app, (rect.0 + rect.2) / 2.0, (rect.1 + rect.3) / 2.0);
    frame_n(&mut ctx, &mut target, &mut app, 6);
    assert_eq!(app.screen, Screen::Project);

    click_text(&mut ctx, &mut target, &mut app, "新建公文");
    frame_n(&mut ctx, &mut target, &mut app, 4);
    assert!(all_text_contains(&ctx, "公文标题（必填）"));
    assert!(all_text_contains(&ctx, "新建"));
    for forbidden in ["默认署名", "默认成文日期", "默认标题", "署名", "成文日期"] {
        assert!(
            !all_text_contains(&ctx, forbidden),
            "新建公文对话框不放 {forbidden} 字段"
        );
    }

    // 纯空白标题被拒绝并提示，不创建半份公文。
    set_input(&mut ctx, &mut target, &mut app, "公文标题（必填）", "   ");
    click_text(&mut ctx, &mut target, &mut app, "新建");
    frame_n(&mut ctx, &mut target, &mut app, 4);
    assert_eq!(app.screen, Screen::Project);
    assert!(app.editor.is_none());
    assert!(app.project_page.new_doc_open, "拒绝后对话框保持打开");
    assert!(
        all_text_contains(&ctx, "公文标题不能为空或纯空白"),
        "应提示标题必填"
    );
    assert_eq!(
        std::fs::read_dir(root.join("docs")).unwrap().count(),
        0,
        "空白标题不得创建任何公文目录"
    );
    assert!(
        app.sidebar_state.status_bar.contains("公文标题不能为空"),
        "拒绝时状态栏同步提示：{}",
        app.sidebar_state.status_bar
    );

    // 合法标题：创建成功、列表刷新、进入现有写作页。
    set_input(&mut ctx, &mut target, &mut app, "公文标题（必填）", "关于新公文的通知");
    click_text(&mut ctx, &mut target, &mut app, "新建");
    frame_n(&mut ctx, &mut target, &mut app, 8);
    assert_eq!(app.screen, Screen::Writing, "创建成功后应进入现有写作页");
    assert!(!app.project_page.new_doc_open);
    let entries: Vec<_> = std::fs::read_dir(root.join("docs"))
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(entries.len(), 1, "应只创建一份公文");
    let doc_id = entries[0].clone();
    assert_eq!(app.sidebar_state.selected_doc.as_deref(), Some(doc_id.as_str()));
    assert_eq!(app.editor.as_ref().expect("编辑会话").doc_id, doc_id);
    assert!(
        app.sidebar_state.status_bar.is_empty(),
        "成功后不残留上次失败提示：{}",
        app.sidebar_state.status_bar
    );
    let doc_dir = root.join("docs").join(&doc_id);
    assert!(doc_dir.join("资源").is_dir());
    assert_eq!(std::fs::read(doc_dir.join("正文.md")).unwrap(), b"");
    let attr_text = std::fs::read_to_string(doc_dir.join("属性.toml")).unwrap();
    assert!(attr_text.contains(&doc_id), "{attr_text}");
    assert!(attr_text.contains("关于新公文的通知"), "{attr_text}");
    assert!(!attr_text.contains("signature"), "新建对话框不写署名：{attr_text}");
    assert!(!attr_text.contains("date"), "新建对话框不写日期：{attr_text}");
    assert!(!attr_text.contains("tags"), "项目标签不进入文档属性：{attr_text}");
    let doc_meta = load_doc_meta(&doc_dir.join("属性.toml")).unwrap();
    assert_eq!(doc_meta.title.as_deref(), Some("关于新公文的通知"));
    assert_eq!(doc_meta.signature, None);
    assert_eq!(doc_meta.date, None);

    app.back_to_project().expect("返回项目页");
    frame_n(&mut ctx, &mut target, &mut app, 4);
    assert!(all_text_contains(&ctx, "关于新公文的通知"));
    assert!(all_text_contains(&ctx, "文档数：1"));
    assert_project_forbidden(&ctx, "项目页");
}

#[test]
fn new_doc_failure_keeps_dialog_and_leaves_no_partial_document() {
    let dir = TempDir::new("new-doc-fail");
    let meta = ProjectMeta {
        name: Some("失败项目".to_owned()),
        ..ProjectMeta::default()
    };
    let root = create_project_fixture(&dir, "失败项目", meta);
    let (mut app, mut ctx, mut target) = start_app(&dir);
    app.open_project_from_library(&root).expect("打开项目");
    frame_n(&mut ctx, &mut target, &mut app, 4);

    // 让项目根不再是合法项目（缺 project.toml）：创建应失败并带路径/原因，不产生半份公文。
    std::fs::remove_file(root.join("project.toml")).unwrap();
    click_text(&mut ctx, &mut target, &mut app, "新建公文");
    frame_n(&mut ctx, &mut target, &mut app, 4);
    set_input(&mut ctx, &mut target, &mut app, "公文标题（必填）", "失败测试公文");
    click_text(&mut ctx, &mut target, &mut app, "新建");
    frame_n(&mut ctx, &mut target, &mut app, 5);
    assert_eq!(app.screen, Screen::Project);
    assert!(app.editor.is_none());
    assert!(app.project_page.new_doc_open, "失败后留在对话框");
    let error = app
        .project_page
        .new_doc_error
        .as_deref()
        .expect("应显示失败原因");
    assert!(
        error.contains("项目") || error.contains("project.toml"),
        "失败原因应带路径/原因：{error}"
    );
    assert!(all_text_contains(&ctx, "不是 Docunexus 项目"), "界面应显示失败原因");
    assert_eq!(
        std::fs::read_dir(root.join("docs")).unwrap().count(),
        0,
        "失败时不得留下半份公文"
    );
    assert!(app.project_page.new_doc_error.is_some());
}

// ---------------------------------------------------------------------------
// 12：从项目库移除（共用确认文案、取消、确认后回首页且文件夹保留、写失败保留）
// ---------------------------------------------------------------------------

#[test]
fn remove_from_project_settings_confirms_keeps_folder_and_cancel_stays() {
    let dir = TempDir::new("remove-settings");
    let meta = ProjectMeta {
        name: Some("待移除项目".to_owned()),
        ..ProjectMeta::default()
    };
    let root = create_project_fixture(&dir, "待移除项目", meta);
    std::fs::write(root.join("docs").join("保留.txt"), "保留内容").unwrap();
    let settings = dir.join("ui.toml");
    write_settings(&settings, Some(&root), ThemePreference::Light);

    let (mut app, mut ctx, mut target) = start_app(&dir);
    let rect = find_exact_text_rect(&ctx, "待移除项目").expect("首页项目行");
    click_at(&mut ctx, &mut target, &mut app, (rect.0 + rect.2) / 2.0, (rect.1 + rect.3) / 2.0);
    frame_n(&mut ctx, &mut target, &mut app, 6);
    assert_eq!(app.screen, Screen::Project);

    // 项目设置底部“从项目库移除”：确认文案明确不删除公文/历史/资源，不提供删除项目入口。
    click_text(&mut ctx, &mut target, &mut app, "项目设置");
    frame_n(&mut ctx, &mut target, &mut app, 4);
    for forbidden in ["删除项目", "删除全部公文", "回收站"] {
        assert!(!all_text_contains(&ctx, forbidden), "项目设置不应出现 {forbidden}");
    }
    click_text(&mut ctx, &mut target, &mut app, "从项目库移除");
    frame_n(&mut ctx, &mut target, &mut app, 5);
    assert!(
        all_text_contains(
            &ctx,
            "只从项目库列表移除，不删除项目文件夹和其中的公文、历史与资源。项目位置："
        ),
        "确认文案必须说明只移除登记、不删除文件"
    );
    assert!(all_text_contains(&ctx, root.to_string_lossy().as_ref()));
    assert!(!app.project_page.settings_open, "打开确认前应关闭项目设置");

    // 取消：保持当前项目页与登记。
    click_text(&mut ctx, &mut target, &mut app, "取消");
    frame_n(&mut ctx, &mut target, &mut app, 4);
    assert_eq!(app.screen, Screen::Project);
    assert!(app.workspace.is_some());
    assert!(app.library.pending_remove.is_none());
    match library::load_registry(&library::registry_path(&settings)) {
        RegistryLoad::Loaded(registry) => assert_eq!(registry.paths, vec![root.clone()]),
        other => panic!("取消后登记应保持：{other:?}"),
    }
    assert!(root.join("project.toml").is_file());

    // 再次打开并确认移除：返回首页，文件夹与其中内容仍在，登记与 last_project 清理。
    click_text(&mut ctx, &mut target, &mut app, "项目设置");
    frame_n(&mut ctx, &mut target, &mut app, 4);
    click_text(&mut ctx, &mut target, &mut app, "从项目库移除");
    frame_n(&mut ctx, &mut target, &mut app, 5);
    click_text(&mut ctx, &mut target, &mut app, "从项目库移除");
    frame_n(&mut ctx, &mut target, &mut app, 6);
    assert_eq!(app.screen, Screen::Home, "移除当前项目后返回首页");
    assert!(app.workspace.is_none());
    assert!(app.editor.is_none());
    assert!(app.library.error.is_none());
    assert!(
        app.library
            .message
            .as_deref()
            .unwrap_or("")
            .contains("已从项目库移除「待移除项目」"),
        "应提示已从项目库移除"
    );
    assert!(root.join("project.toml").is_file(), "不得删除项目文件");
    assert_eq!(
        std::fs::read_to_string(root.join("docs").join("保留.txt")).unwrap(),
        "保留内容",
        "项目文件及历史资源应保留"
    );
    match library::load_registry(&library::registry_path(&settings)) {
        RegistryLoad::Loaded(registry) => assert!(registry.paths.is_empty(), "登记条目应消失"),
        other => panic!("登记表应可读：{other:?}"),
    }
    assert_eq!(
        load_settings(&settings).unwrap().last_project,
        None,
        "匹配的 last_project 应清空"
    );
    assert!(all_text_contains(&ctx, "还没有项目"));
}

#[test]
fn remove_write_failure_keeps_project_page_and_registry_entry() {
    let dir = TempDir::new("remove-fail");
    let meta = ProjectMeta {
        name: Some("移除失败项目".to_owned()),
        ..ProjectMeta::default()
    };
    let root = create_project_fixture(&dir, "移除失败项目", meta);
    std::fs::write(root.join("docs").join("保留.txt"), "失败也保留").unwrap();
    let settings = dir.join("ui.toml");
    let registry_path = library::registry_path(&settings);
    let (mut app, mut ctx, mut target) = start_app(&dir);
    app.open_project_from_library(&root).expect("打开项目");
    frame_n(&mut ctx, &mut target, &mut app, 4);
    set_readonly(&registry_path, true);

    click_text(&mut ctx, &mut target, &mut app, "项目设置");
    frame_n(&mut ctx, &mut target, &mut app, 4);
    click_text(&mut ctx, &mut target, &mut app, "从项目库移除");
    frame_n(&mut ctx, &mut target, &mut app, 5);
    click_text(&mut ctx, &mut target, &mut app, "从项目库移除");
    frame_n(&mut ctx, &mut target, &mut app, 6);
    set_readonly(&registry_path, false);

    assert_eq!(app.screen, Screen::Project, "移除写失败应保留项目页");
    assert!(app.workspace.is_some());
    let error = app.library.error.as_deref().expect("应显示移除失败原因");
    assert!(
        error.contains("projects.toml") || error.contains(&registry_path.to_string_lossy().to_string()),
        "失败原因应带路径：{error}"
    );
    assert!(all_text_contains(&ctx, "移除失败项目"), "项目页仍在");
    assert!(
        all_text_contains(&ctx, "移除") || all_text_contains(&ctx, "失败"),
        "项目页应显示错误横幅"
    );
    match library::load_registry(&registry_path) {
        RegistryLoad::Loaded(registry) => {
            assert_eq!(registry.paths, vec![root.clone()], "登记条目不得丢失")
        }
        other => panic!("登记表应仍可读：{other:?}"),
    }
    assert!(root.join("project.toml").is_file());
    assert_eq!(
        std::fs::read_to_string(root.join("docs").join("保留.txt")).unwrap(),
        "失败也保留",
        "移除失败时文件夹中的内容不得被删除"
    );
}
