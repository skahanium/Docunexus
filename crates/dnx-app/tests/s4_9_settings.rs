//! S4.9 离屏集成测试：设置页五个分区、字体非法路径拒写且 `fonts.toml` 不变、主题切换持久化、
//! 恢复备份确认对话框联动（草稿重读、取消防抖、重算、列表刷新）、字体保存后重载字体集、
//! 字体文件运行期被删时顶部状态用 `load_fonts` 报错、主题写失败提示、重启后主题与默认模板保持。

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Instant, SystemTime};

use cpui::accesskit::Role;
use cpui::{Context, FontSet, Key, Offscreen, Theme};
use dnx_app::export::TemplateChoice;
use dnx_app::project;
use dnx_app::settings::{AppSettings, ThemePreference, load_settings, save_settings};
use dnx_app::ui::font_form::Slot;
use dnx_app::ui::{DnxApp, SettingsSection};
use dnx_doc::{DocMeta, ProjectMeta, save_doc_meta, save_project_meta};
use dnx_font::{FontConfig, FontFaceIndices, LoadedFont, registered_names};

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

fn node_by_name(ctx: &Context, name: &str) -> Option<NodeView> {
    nodes(ctx)
        .into_iter()
        .find(|n| n.label == name || n.value == name)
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

fn click_named(ctx: &mut Context, target: &mut Offscreen, app: &mut DnxApp, name: &str) {
    let node = node_by_name(ctx, name).unwrap_or_else(|| {
        let names: Vec<String> = nodes(ctx)
            .into_iter()
            .filter(|n| n.role == Role::Button || n.role == Role::TextInput || n.role == Role::ComboBox)
            .map(|n| format!("{:?}:{}", n.role, n.label))
            .collect();
        panic!("可访问性树里应能找到 `{name}`；现有控件：{names:?}");
    });
    let (x, y) = node.center();
    click_at(ctx, target, app, x, y);
}

fn type_text(ctx: &mut Context, target: &mut Offscreen, app: &mut DnxApp, text: &str) {
    ctx.input.text.push_str(text);
    ctx.frame(target, app);
    ctx.input.text.clear();
    frame_n(ctx, target, app, 2);
}

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let seq = SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("dnx-s4_9-{}-{seq}-{tag}", std::process::id()));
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

fn system_font_files() -> Vec<PathBuf> {
    let mut dirs = vec![PathBuf::from(
        std::env::var("WINDIR").unwrap_or_else(|_| r"C:\Windows".to_string()),
    )
    .join("Fonts")];
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        dirs.push(PathBuf::from(local).join("Microsoft\\Windows\\Fonts"));
    }
    let mut files: Vec<PathBuf> = Vec::new();
    for font_dir in dirs {
        let Ok(rd) = std::fs::read_dir(&font_dir) else {
            continue;
        };
        for entry in rd.flatten() {
            let path = entry.path();
            if matches!(
                path.extension()
                    .and_then(|s| s.to_str())
                    .map(str::to_ascii_lowercase)
                    .as_deref(),
                Some("ttf" | "ttc" | "otf")
            ) {
                files.push(path);
            }
        }
    }
    files.sort();
    files
}

fn find_cjk_font_file() -> PathBuf {
    let registered = registered_names().expect("GDI 字体枚举应可用");
    system_font_files()
        .into_iter()
        .find(|path| {
            let Ok(font) = LoadedFont::open(path) else {
                return false;
            };
            "公文标题正文仿宋".chars().all(|c| font.covers(c))
                && font.family_names().iter().any(|candidate| {
                    registered.iter().any(|name| name.eq_ignore_ascii_case(candidate))
                })
        })
        .expect("字体测试环境契约：系统里应有覆盖中文且注册名匹配的字体")
}

fn write_valid_fonts(dir: &Path) -> (PathBuf, PathBuf) {
    let font_path = find_cjk_font_file();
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
    (fonts_toml, config.fang_song)
}

struct Fixture {
    _dir: TempDir,
    root: PathBuf,
    settings: PathBuf,
    fonts_toml: PathBuf,
    font_file: PathBuf,
    templates: PathBuf,
    app: DnxApp,
    ctx: Context,
    target: Offscreen,
}

fn open_fixture(tag: &str) -> Fixture {
    let dir = TempDir::new(tag);
    let (fonts_toml, font_file) = write_valid_fonts(&dir.0);
    let settings = dir.join("ui.toml");
    save_settings(&settings, &AppSettings::default()).unwrap();
    let templates = dir.join("templates");
    std::fs::create_dir_all(&templates).unwrap();

    let root = dir.join("项目");
    project::create_project(&root, "设置测试项目", &settings).expect("建项目");
    save_project_meta(
        &root.join("project.toml"),
        &ProjectMeta {
            name: Some("设置测试项目".to_owned()),
            title: Some("项目默认标题".to_owned()),
            signature: Some("项目默认署名".to_owned()),
            date: None,
            description: None,
            tags: Vec::new(),
        },
    )
    .unwrap();
    let doc_id = project::create_document(&root, "原始公文标题", SystemTime::now()).expect("建公文");
    save_doc_meta(
        &root.join("docs").join(&doc_id).join("属性.toml"),
        &DocMeta {
            doc_id: doc_id.clone(),
            title: Some("备份前的标题".to_owned()),
            signature: Some(String::new()),
            date: None,
        },
    )
    .unwrap();
    std::fs::write(
        root.join("docs").join(&doc_id).join("正文.md"),
        "# 备份前的标题\n\n正文保持不动。\n",
    )
    .unwrap();

    let mut app = DnxApp::new(settings.clone(), fonts_toml.clone(), templates.clone());
    assert!(app.font_state.is_available());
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
    assert!(app.editor.is_some());
    Fixture {
        _dir: dir,
        root,
        settings,
        fonts_toml,
        font_file,
        templates,
        app,
        ctx,
        target,
    }
}

impl Fixture {
    fn frame(&mut self, n: usize) {
        frame_n(&mut self.ctx, &mut self.target, &mut self.app, n);
    }

    fn open_settings_general(&mut self) {
        self.app.open_settings_at(SettingsSection::General);
        self.frame(8);
    }

    fn open_settings_fonts(&mut self) {
        self.app.open_settings_at(SettingsSection::Fonts);
        self.frame(8);
    }

    fn use_tall_canvas(&mut self, height: f32) {
        let fonts = FontSet::default();
        self.target = Offscreen::with_fonts(1280.0, height, 1.0, &fonts).unwrap();
        self.frame(3);
    }

    fn click(&mut self, name: &str) {
        click_named(&mut self.ctx, &mut self.target, &mut self.app, name);
        self.frame(5);
    }

    /// 点击设置面板内容区里的控件：若目标在滚动视口之外，先滚动内容区把它带进视口再点击。
    fn click_scrolled(&mut self, name: &str) {
        let node = ensure_content_visible(&mut self.ctx, &mut self.target, &mut self.app, name);
        let (x, y) = node.center();
        click_at(&mut self.ctx, &mut self.target, &mut self.app, x, y);
        self.frame(5);
    }
}

/// 设置面板内容滚动区的可见矩形 (left, top, right, bottom)。
fn content_rect(ctx: &Context) -> (f32, f32, f32, f32) {
    let close = nodes(ctx)
        .into_iter()
        .find(|n| n.role == Role::Button && (n.label == "关闭设置面板" || n.value == "关闭设置面板"))
        .expect("打开的设置面板应有关闭按钮");
    let panel_right = close.x + close.w + 24.0;
    let panel_left = panel_right - 860.0;
    let panel_top = close.y - 24.0;
    let panel_bottom = panel_top + 690.0;
    (
        panel_left + 200.0,
        close.y + close.h + 24.0,
        panel_right - 40.0,
        panel_bottom - 30.0,
    )
}

fn ensure_content_visible(
    ctx: &mut Context,
    target: &mut Offscreen,
    app: &mut DnxApp,
    name: &str,
) -> NodeView {
    for _ in 0..40 {
        let (left, top, right, bottom) = content_rect(ctx);
        if let Some(node) = node_by_name(ctx, name) {
            let (cx, cy) = node.center();
            if cy >= top && cy <= bottom && cx >= left && cx <= right {
                return node;
            }
        }
        let delta = match node_by_name(ctx, name) {
            Some(node) if node.center().1 < top => -240.0,
            _ => 240.0,
        };
        let x = (left + right) / 2.0;
        let y = (top + bottom) / 2.0;
        ctx.input.pointer = Some((x, y));
        ctx.input.scroll = delta;
        ctx.frame(target, app);
        ctx.input.scroll = 0.0;
        ctx.frame(target, app);
        ctx.input.pointer = None;
        ctx.frame(target, app);
    }
    panic!(
        "滚动设置面板内容区后仍找不到可点击的 {name}；现有按钮：{:?}",
        nodes(ctx)
            .into_iter()
            .filter(|n| n.role == Role::Button)
            .map(|n| format!("{}@{:.0},{:.0}", n.label, n.x, n.y))
            .collect::<Vec<_>>()
    );
}

#[test]
fn settings_page_renders_global_sections_without_project_section() {
    let mut fx = open_fixture("four-sections");
    fx.open_settings_general();

    // S5.7 §3.3：常规子页按四项排列：主题、属性备份、数据位置、启动行为；
    // 不再包含项目分区、字体分区、模板分区摘要或字体验证状态条。
    for section in ["主题", "属性备份", "数据位置", "启动行为"] {
        let present = nodes(&fx.ctx)
            .iter()
            .any(|n| n.label == section || n.value == section)
            || all_text_contains(&fx.ctx, section);
        assert!(present, "常规子页应渲染出「{section}」");
    }
    for nav in ["常规", "字体", "模板库", "版本历史", "关于"] {
        assert!(
            all_text_contains(&fx.ctx, nav),
            "设置面板左侧导航应有「{nav}」"
        );
    }
    // 各项实际内容可见。
    assert!(all_text_contains(&fx.ctx, "外观主题"), "主题区应有外观主题下拉");
    assert!(all_text_contains(&fx.ctx, "导出备份"), "属性备份区应有导出按钮");
    assert!(all_text_contains(&fx.ctx, "从备份恢复"), "属性备份区应有恢复按钮");
    assert!(
        all_text_contains(&fx.ctx, r"%APPDATA%\Docunexus"),
        "数据位置应只读显示用户配置目录"
    );
    assert!(
        all_text_contains(&fx.ctx, "启动进入项目库；不自动打开上次项目"),
        "启动行为应为只读说明"
    );
    assert!(
        !all_text_contains(&fx.ctx, "管理模板库"),
        "旧“管理模板库…”入口已删除"
    );
    assert!(
        !all_text_contains(&fx.ctx, "自定义模板"),
        "常规子页不再有模板分区摘要"
    );
    assert!(
        !all_text_contains(&fx.ctx, "字体验证状态"),
        "字体验证状态条已迁到字体子页"
    );
    assert!(
        !all_text_contains(&fx.ctx, "小标宋") && !all_text_contains(&fx.ctx, "扩展 B 补充字体"),
        "常规子页不再包含字体表单"
    );
    assert!(
        !all_text_contains(&fx.ctx, "项目名称"),
        "设置面板不再提供项目属性编辑入口"
    );
}

#[test]
fn setting_font_path_to_nonexistent_file_shows_path_error_and_keeps_fonts_toml_unchanged() {
    let mut fx = open_fixture("bad-font");
    fx.use_tall_canvas(2600.0);
    fx.open_settings_fonts();

    let before = std::fs::read(&fx.fonts_toml).unwrap();
    let bad_path = fx._dir.join("不存在的字体文件_9f2c.ttf");
    let bad_text = bad_path.to_string_lossy().replace('\\', "/");

    // 通过真实输入框交互改写小标宋路径（S5.9：字体页新增检测卡片，先滚动到输入框再点）。
    let input = ensure_content_visible(&mut fx.ctx, &mut fx.target, &mut fx.app, "小标宋字体路径");
    assert_eq!(input.role, Role::TextInput);
    let (x, y) = input.center();
    click_at(&mut fx.ctx, &mut fx.target, &mut fx.app, x, y);
    fx.ctx.input.keys.push(Key::SelectAll);
    fx.ctx.frame(&mut fx.target, &mut fx.app);
    fx.ctx.input.keys.clear();
    type_text(&mut fx.ctx, &mut fx.target, &mut fx.app, &bad_text);

    // 点字体表单里的“保存”按钮（在设置面板的字体子页里只有这一个文本为“保存”的按钮）。
    fx.click_scrolled("保存");
    fx.frame(6);

    assert!(!fx.app.font_form.last_ok, "字体含不存在路径时验证不应通过");
    assert!(
        all_text_contains(&fx.ctx, &bad_text) || all_text_contains(&fx.ctx, "不存在的字体文件_9f2c.ttf"),
        "界面错误提示里应包含出错的路径；现有消息：{:?}",
        fx.app.font_form.messages
    );
    assert_eq!(
        std::fs::read(&fx.fonts_toml).unwrap(),
        before,
        "字体验证失败时 fonts.toml 必须未被改写"
    );
}

#[test]
fn switching_theme_updates_ui_toml_immediately_and_persists_across_restart() {
    let mut fx = open_fixture("theme-switch");
    // 先把默认模板设为“内部稿”（验收出口 1：重启后主题与默认模板保持）。
    std::fs::write(fx.templates.join("内部稿.toml"), "[page]\nmargin_top_mm = 40\n").unwrap();
    let mut settings = load_settings(&fx.settings).unwrap();
    settings.default_template = Some("内部稿".to_owned());
    save_settings(&fx.settings, &settings).unwrap();
    fx.app.current_template = TemplateChoice::Named("内部稿".to_owned());

    fx.open_settings_general();
    // 通过“外观主题”下拉把浅色切为深色。
    click_named(&mut fx.ctx, &mut fx.target, &mut fx.app, "外观主题");
    fx.frame(4);
    let dark_opt = nodes(&fx.ctx)
        .into_iter()
        .find(|n| n.label == "深色" || n.value == "深色")
        .expect("下拉展开后应有“深色”选项");
    let (x, y) = dark_opt.center();
    click_at(&mut fx.ctx, &mut fx.target, &mut fx.app, x, y);
    fx.frame(6);

    assert_eq!(fx.app.theme_preference(), ThemePreference::Dark);
    assert_eq!(
        load_settings(&fx.settings).unwrap().theme,
        ThemePreference::Dark,
        "ui.toml 的 theme 应立即变为 dark"
    );
    assert_eq!(
        load_settings(&fx.settings).unwrap().theme,
        ThemePreference::Dark,
        "重新读配置应得到新值"
    );

    // 模拟重启：用同一个配置目录新建 DnxApp。
    let restarted = DnxApp::new(
        fx.settings.clone(),
        fx.fonts_toml.clone(),
        fx.templates.clone(),
    );
    assert_eq!(
        restarted.theme_preference(),
        ThemePreference::Dark,
        "重启后主题应保持深色"
    );
    assert_eq!(
        restarted.current_template,
        TemplateChoice::Named("内部稿".to_owned()),
        "重启后默认模板也应保持"
    );
}

#[test]
fn backup_export_and_restore_via_confirm_dialog_reloads_drafts_and_cancels_debounce() {
    let mut fx = open_fixture("backup-dialog-flow");
    fx.open_settings_general();
    // 顶部属性按钮在未滚动时可见；用高画布点“导出备份”按钮走一次 UI 请求路径（对话框交给操作系统，
    // 离屏直接调它与对话框回调共用的 handle_backup_export_save_result）。

    let before_bytes = std::fs::read(fx.root.join("project.toml")).unwrap();
    let backup_file = fx._dir.join("导出的备份.toml");
    fx.app.handle_backup_export_save_result(&backup_file);
    fx.frame(4);
    assert!(backup_file.is_file(), "备份文件应已生成");
    assert!(all_text_contains(&fx.ctx, "已导出 1 份公文"), "界面应提示备份包含的公文数");

    // 在磁盘上把项目名改掉模拟变化前的状态，并在内存里留下未保存脏草稿与未到期防抖。
    let doc_id = fx.app.editor.as_ref().unwrap().doc_id.clone();
    let now = Instant::now();
    {
        let pa = fx.app.project_attrs.as_mut().unwrap();
        pa.name = "脏项目名草稿".to_owned();
        pa.sync_draft(now);
        assert!(pa.due().is_some());
        let session = fx.app.editor.as_mut().unwrap();
        session.doc_meta.title = Some("脏文档标题草稿".to_owned());
        session.mark_meta_dirty(now);
        assert!(session.meta_due().is_some());
    }
    // 用户在外部改动了磁盘属性文件，然后我们用备份恢复覆盖它。
    save_project_meta(
        &fx.root.join("project.toml"),
        &ProjectMeta {
            name: Some("磁盘上被改过的名字".to_owned()),
            title: Some("外部标题".to_owned()),
            signature: None,
            date: None,
            description: None,
            tags: Vec::new(),
        },
    )
    .unwrap();

    // 选好备份文件 → 弹出确认对话框（含规格要求的说明文案）→ 点“确认恢复”。
    fx.app.handle_backup_open_result(&backup_file);
    fx.frame(6);
    assert!(
        all_text_contains(&fx.ctx, "将覆盖项目属性与全部公文的属性；正文、资源与版本历史不受影响"),
        "确认对话框应显示规格要求的说明"
    );
    fx.click("确认恢复");
    fx.frame(10);

    assert_eq!(
        std::fs::read(fx.root.join("project.toml")).unwrap(),
        before_bytes,
        "恢复后 project.toml 应与备份时逐字节一致"
    );
    assert_eq!(
        fx.app.project_attrs.as_ref().unwrap().name,
        "设置测试项目",
        "项目级草稿已按恢复后文件重读"
    );
    assert!(
        fx.app.project_attrs.as_ref().unwrap().due().is_none(),
        "项目级属性防抖已取消"
    );
    let session = fx.app.editor.as_ref().unwrap();
    assert_eq!(session.doc_id, doc_id, "已打开的公文无需重开");
    assert_eq!(session.doc_meta.title.as_deref(), Some("备份前的标题"));
    assert_eq!(session.doc_meta.signature.as_deref(), Some(""));
    assert!(session.meta_due().is_none(), "文档级属性防抖已取消");
    assert_eq!(session.meta.title, "备份前的标题", "生效属性 meta 已同步");
    assert!(
        all_text_contains(&fx.ctx, "已从备份恢复 1 份公文"),
        "界面应提示恢复的公文数"
    );
}

#[test]
fn saving_valid_font_in_settings_reloads_font_set_and_recomputes_open_editor() {
    let mut fx = open_fixture("font-save-link");
    fx.use_tall_canvas(2600.0);
    fx.open_settings_fonts();

    // 复制一份字体文件到新位置作为新字体路径；改小标宋路径后点保存。
    let copied = fx._dir.join("copy-font.ttf");
    std::fs::copy(&fx.font_file, &copied).unwrap();
    fx.app.font_form.set_path_text(Slot::XiaoBiaoSong, copied.to_string_lossy().into_owned());

    let count_before = fx.app.editor.as_ref().unwrap().draft.compute_count;
    fx.click_scrolled("保存");
    fx.frame(10);

    assert!(fx.app.font_form.last_ok, "合法字体应验证并保存成功：{:?}", fx.app.font_form.messages);
    let saved_cfg = dnx_doc::load_font_config(&fx.fonts_toml).unwrap();
    assert_eq!(saved_cfg.xiao_biao_song, copied, "fonts.toml 已写入新字体路径");
    assert!(fx.app.font_state.is_available(), "保存后顶部字体验证状态应为通过");
    assert!(fx.app.editor.is_some(), "已打开的公文保持打开，无需重开");
    assert!(
        fx.app.editor.as_ref().unwrap().draft.compute_count > count_before,
        "字体保存成功后编辑器缓存必须强制重算"
    );

    // 字体文件在运行期被删除：下一次检查用 load_fonts 报出来，设置页顶部显示未通过。
    std::fs::remove_file(&copied).unwrap();
    fx.click_scrolled("重新检查字体");
    fx.frame(5);
    assert!(!fx.app.font_state.is_available(), "删掉字体文件后重新检查应报未通过");
    assert!(
        all_text_contains(&fx.ctx, "字体验证状态") && !all_text_contains(&fx.ctx, "字体验证状态：通过"),
        "设置页顶部应显示当前验证未通过"
    );
}

#[test]
fn theme_write_failure_still_switches_theme_and_shows_warning() {
    let mut fx = open_fixture("theme-fail");
    fx.open_settings_general();

    // 把 ui.toml 换成同名目录，使原子写 rename 必失败。
    std::fs::remove_file(&fx.settings).unwrap();
    std::fs::create_dir(&fx.settings).unwrap();

    click_named(&mut fx.ctx, &mut fx.target, &mut fx.app, "外观主题");
    fx.frame(4);
    let dark_opt = nodes(&fx.ctx)
        .into_iter()
        .find(|n| n.label == "深色" || n.value == "深色")
        .expect("下拉展开后应有“深色”选项");
    let (x, y) = dark_opt.center();
    click_at(&mut fx.ctx, &mut fx.target, &mut fx.app, x, y);
    fx.frame(8);

    assert_eq!(fx.app.theme_preference(), ThemePreference::Dark, "写失败时主题照样切换");
    assert!(
        fx.app.theme_save_warning.as_deref().unwrap_or("").contains("主题选择未能保存"),
        "应记录“主题选择未能保存”提示"
    );
    assert!(
        all_text_contains(&fx.ctx, "主题选择未能保存"),
        "设置页主题分区应显示“主题选择未能保存”"
    );
}

#[test]
fn changing_font_path_via_file_dialog_like_path_edit_saves_valid_font_config() {
    // 额外确认：复用 S4.1 表单实例时 `set_path_text` 与直接改路径都能走同一保存流程。
    let mut fx = open_fixture("font-ext-b");
    fx.open_settings_general();
    // 把扩展 B 设为当前字体文件（覆盖正文中的汉字），验证可选扩展 B 槽也能经设置表单保存。
    let cfg_before = std::fs::read(&fx.fonts_toml).unwrap();
    fx.app
        .font_form
        .set_path_text(Slot::ExtB, fx.font_file.to_string_lossy().into_owned());
    assert_eq!(std::fs::read(&fx.fonts_toml).unwrap(), cfg_before, "只填输入框未点保存时不写盘");
    let saved = fx.app.font_form.verify_and_save(&fx.fonts_toml);
    assert!(saved.is_some());
    assert!(saved.unwrap().ext_b.is_some());
}

#[test]
fn restore_backup_with_extra_doc_creates_attr_only_dir_and_refreshes_list() {
    let mut fx = open_fixture("restore-extra-doc");
    let src = fx._dir.join("另一份完整项目");
    project::create_project(&src, "完整项目", &fx.settings).unwrap();
    // 复制同一个 doc-id 与一份全新公文属性到 src。
    let current_doc_id = fx.app.editor.as_ref().unwrap().doc_id.clone();
    let docs_dir = src.join("docs");
    std::fs::create_dir_all(&docs_dir).unwrap();

    for id in [&current_doc_id, &"doc-20260101-newbie".to_owned()] {
        let dir = docs_dir.join(id);
        std::fs::create_dir_all(&dir).unwrap();
        save_doc_meta(
            &dir.join("属性.toml"),
            &DocMeta {
                doc_id: id.clone(),
                title: Some(if id.as_str() == current_doc_id.as_str() { "备份里的标题" } else { "备份带来的新公文" }.to_owned()),
                signature: Some("新署名".to_owned()),
                date: None,
            },
        )
        .unwrap();
    }
    save_project_meta(
        &src.join("project.toml"),
        &ProjectMeta {
            name: Some("备份带来的项目名".to_owned()),
            title: Some("新默认标题".to_owned()),
            signature: Some("项目署名".to_owned()),
            date: None,
            description: None,
            tags: Vec::new(),
        },
    )
    .unwrap();

    let backup = fx._dir.join("two-docs-backup.toml");
    dnx_doc::export_meta_backup(&src, &backup).unwrap();

    // 通过恢复确认链路恢复。
    fx.app.handle_backup_open_result(&backup);
    fx.frame(4);
    fx.app.confirm_restore_backup();
    fx.frame(10);

    let ws = fx.app.workspace.as_ref().unwrap();
    let listed: Vec<&str> = ws.documents.iter().filter_map(|e| e.doc_id()).collect();
    assert!(
        listed.contains(&"doc-20260101-newbie"),
        "文档列表刷新后应包含备份带来的新公文：{listed:?}"
    );
    assert!(fx.root.join("docs/doc-20260101-newbie/属性.toml").is_file());
    assert!(
        !fx.root.join("docs/doc-20260101-newbie/正文.md").exists(),
        "备份恢复只为新公文建目录与属性文件，不凭空生成正文"
    );
    assert_eq!(
        fx.app.project_attrs.as_ref().unwrap().name,
        "备份带来的项目名",
        "项目名称与项目级草稿同步刷新"
    );
    assert_eq!(
        fx.app.editor.as_ref().unwrap().doc_meta.title.as_deref(),
        Some("备份里的标题"),
        "当前公文属性按备份刷新"
    );
}
