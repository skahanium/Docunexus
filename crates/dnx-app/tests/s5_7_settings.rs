//! S5.7 离屏集成测试：设置悬浮面板入口（首页 / 项目页 / 写作页齿轮）、压暗遮罩、
//! 关闭回原屏、五子页导航与内容区独立滚动、常规四项、字体迁移、模板库迁移、
//! 版本历史只读、关于页、旧设置抽屉删除、模态对话框层级与 Esc 顺序、小窗口适配。

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime};

use cpui::accesskit::Role;
use cpui::{Context, FontSet, Key, Offscreen, Theme};
use dnx_app::library::{self, ProjectRegistry};
use dnx_app::project;
use dnx_app::settings::{AppSettings, ThemePreference, load_settings, save_settings};
use dnx_app::ui::font_form::Slot;
use dnx_app::ui::{DnxApp, Screen, SettingsOverlay, SettingsSection};
use dnx_doc::{DocMeta, ProjectMeta, save_doc_meta, save_project_meta};
use dnx_font::{FontConfig, FontFaceIndices, LoadedFont, registered_names};

const PANEL_W: f32 = 860.0;
const PANEL_H: f32 = 690.0;
const PANEL_MARGIN: f32 = 32.0;
const PANEL_PADDING: f32 = 24.0;
const CLEAN_BODY: &str = "# 测试公文\n\n各地区、各部门要认真贯彻执行本通知要求。\n";

fn new_context_and_target_sized(theme: Theme, width: f32, height: f32) -> (Context, Offscreen) {
    let fonts = FontSet::default();
    let target = Offscreen::with_fonts(width, height, 1.0, &fonts).expect("离屏渲染器应可创建");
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
    disabled: bool,
}

impl NodeView {
    fn center(&self) -> (f32, f32) {
        (self.x + self.w / 2.0, self.y + self.h / 2.0)
    }

    fn name(&self) -> &str {
        if !self.label.is_empty() {
            &self.label
        } else {
            &self.value
        }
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
                disabled: node.is_disabled(),
            })
        })
        .collect()
}

fn node_sig(node: &NodeView) -> String {
    format!(
        "{:?}|{}|{}|{}|{}|{}",
        node.role,
        node.name(),
        node.x.round() as i32,
        node.y.round() as i32,
        node.w.round() as i32,
        node.h.round() as i32
    )
}

fn all_sigs(ctx: &Context) -> HashSet<String> {
    nodes(ctx).iter().map(node_sig).collect()
}

fn node_by_name(ctx: &Context, name: &str) -> Option<NodeView> {
    nodes(ctx)
        .into_iter()
        .find(|node| node.label == name || node.value == name)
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

fn type_text(ctx: &mut Context, target: &mut Offscreen, app: &mut DnxApp, text: &str) {
    ctx.input.text.push_str(text);
    ctx.frame(target, app);
    ctx.input.text.clear();
    frame_n(ctx, target, app, 2);
}

fn mean_luminance(target: &Offscreen, rect: (u32, u32, u32, u32)) -> f32 {
    let snap = target.snapshot();
    let (x0, y0, x1, y1) = (
        rect.0.min(snap.width),
        rect.1.min(snap.height),
        rect.2.min(snap.width),
        rect.3.min(snap.height),
    );
    let mut sum = 0.0f32;
    let mut count = 0u32;
    let lum = |px: u32| {
        let r = ((px >> 16) & 0xff) as f32 / 255.0;
        let g = ((px >> 8) & 0xff) as f32 / 255.0;
        let b = (px & 0xff) as f32 / 255.0;
        0.2126 * r + 0.7152 * g + 0.0722 * b
    };
    for y in y0..y1 {
        for x in x0..x1 {
            sum += lum(snap.pixels[(y * snap.width + x) as usize]);
            count += 1;
        }
    }
    if count == 0 { 0.0 } else { sum / count as f32 }
}

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let seq = SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("dnx-s5_7-{}-{seq}-{tag}", std::process::id()));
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

fn find_cjk_font_file() -> PathBuf {
    let mut dirs = vec![PathBuf::from(
        std::env::var("WINDIR").unwrap_or_else(|_| r"C:\Windows".to_string()),
    )
    .join("Fonts")];
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        dirs.push(PathBuf::from(local).join("Microsoft\\Windows\\Fonts"));
    }
    let registered = registered_names().expect("GDI 字体枚举应可用");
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
        .into_iter()
        .find(|path| {
            let Ok(font) = LoadedFont::open(path) else {
                return false;
            };
            "公文标题正文仿宋".chars().all(|c| font.covers(c))
                && font.family_names().iter().any(|candidate| {
                    registered
                        .iter()
                        .any(|name| name.eq_ignore_ascii_case(candidate))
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

#[derive(Clone, Copy)]
enum StartAt {
    Home,
    Project,
    Writing,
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
    width: f32,
    height: f32,
}

fn open_fixture_sized(tag: &str, start: StartAt, width: f32, height: f32) -> Fixture {
    let dir = TempDir::new(tag);
    let (fonts_toml, font_file) = write_valid_fonts(&dir.0);
    let settings = dir.join("ui.toml");
    save_settings(&settings, &AppSettings::default()).expect("写初始 ui.toml");
    let templates = dir.join("templates");
    std::fs::create_dir_all(&templates).unwrap();
    std::fs::write(templates.join("内部稿.toml"), "[page]\nmargin_top_mm = 40\n").unwrap();
    std::fs::write(templates.join("坏模板.toml"), "[page]\nline_pt = 999\n").unwrap();

    let root = dir.join("项目");
    project::create_project(&root, "设置测试项目", &settings).expect("建项目");
    save_project_meta(
        &root.join("project.toml"),
        &ProjectMeta {
            name: Some("设置测试项目".to_owned()),
            title: Some("项目默认标题".to_owned()),
            signature: Some("某某办公室".to_owned()),
            date: Some("2026年12月31日".to_owned()),
            description: Some("项目说明示例".to_owned()),
            tags: vec!["综合".to_owned()],
        },
    )
    .unwrap();
    let doc_id = project::create_document(&root, "测试公文", SystemTime::now()).expect("建公文");
    std::fs::write(root.join("docs").join(&doc_id).join("正文.md"), CLEAN_BODY).unwrap();
    save_doc_meta(
        &root.join("docs").join(&doc_id).join("属性.toml"),
        &DocMeta {
            doc_id: doc_id.clone(),
            title: Some("测试公文".to_owned()),
            signature: Some(String::new()),
            date: None,
        },
    )
    .unwrap();

    // 模拟已有全局设置：默认模板与上次项目都可能存在于磁盘上（主题切换时须合并保留）。
    save_settings(
        &settings,
        &AppSettings {
            theme: ThemePreference::Light,
            font_guide_dismissed: true,
            default_template: Some("内部稿".to_owned()),
            last_project: Some(root.to_string_lossy().into_owned()),
        },
    )
    .unwrap();
    let mut registry = ProjectRegistry::default();
    library::register(&mut registry, &root);
    library::save_registry(&library::registry_path(&settings), &registry).expect("写登记表");

    let mut app = DnxApp::new(settings.clone(), fonts_toml.clone(), templates.clone());
    assert!(app.font_state.is_available(), "有效字体配置应可用");
    assert_eq!(app.screen, Screen::Home, "启动固定进入首页项目库");
    let (mut ctx, mut target) = new_context_and_target_sized(app.cpui_theme(), width, height);
    match start {
        StartAt::Home => {}
        StartAt::Project => {
            app.open_project_from_library(&root).expect("打开项目");
        }
        StartAt::Writing => {
            app.open_project_from_library(&root).expect("打开项目");
            app.open_document_in_current_project(&doc_id).expect("打开公文");
        }
    }
    frame_n(&mut ctx, &mut target, &mut app, 6);
    let expected_screen = match start {
        StartAt::Home => Screen::Home,
        StartAt::Project => Screen::Project,
        StartAt::Writing => Screen::Writing,
    };
    assert_eq!(app.screen, expected_screen, "夹具应停在预期屏幕");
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
        width,
        height,
    }
}

fn open_fixture(tag: &str, start: StartAt) -> Fixture {
    open_fixture_sized(tag, start, 1280.0, 800.0)
}

impl Fixture {
    fn frame(&mut self, n: usize) {
        frame_n(&mut self.ctx, &mut self.target, &mut self.app, n);
    }

    fn press_key(&mut self, key: Key) {
        self.ctx.input.keys.push(key);
        self.ctx.frame(&mut self.target, &mut self.app);
        self.ctx.input.keys.clear();
        frame_n(&mut self.ctx, &mut self.target, &mut self.app, 2);
    }

    fn click_at(&mut self, x: f32, y: f32) {
        click_at(&mut self.ctx, &mut self.target, &mut self.app, x, y);
        self.frame(3);
    }

    fn click_text(&mut self, exact: &str) {
        let node = node_by_name(&self.ctx, exact)
            .unwrap_or_else(|| panic!("可访问性树里应能找到 `{exact}`"));
        let (x, y) = node.center();
        self.click_at(x, y);
    }

    fn click_button(&mut self, name: &str) {
        let node = nodes(&self.ctx)
            .into_iter()
            .find(|n| n.role == Role::Button && n.name() == name)
            .unwrap_or_else(|| {
                let buttons: Vec<String> = nodes(&self.ctx)
                    .into_iter()
                    .filter(|n| n.role == Role::Button)
                    .map(|n| n.name().to_owned())
                    .collect();
                panic!("应能找到按钮 `{name}`；现有按钮：{buttons:?}")
            });
        assert!(!node.disabled, "按钮 `{name}` 不应被禁用");
        let (x, y) = node.center();
        self.click_at(x, y);
    }

    fn gear_node(&self) -> Option<NodeView> {
        nodes(&self.ctx)
            .into_iter()
            .find(|n| n.role == Role::Button && n.name() == "设置" && n.x < 80.0 && n.y > self.height - 130.0)
    }

    /// 点左下角齿轮（首页 / 项目页悬浮齿轮或写作页窄栏齿轮）打开设置悬浮面板。
    fn open_settings_via_gear(&mut self) {
        let gear = self.gear_node().unwrap_or_else(|| {
            panic!(
                "应在左下角找到设置齿轮；现有按钮：{:?}",
                nodes(&self.ctx)
                    .into_iter()
                    .filter(|n| n.role == Role::Button)
                    .map(|n| format!("{}@{:.0},{:.0}", n.name(), n.x, n.y))
                    .collect::<Vec<_>>()
            )
        });
        let (x, y) = gear.center();
        click_at(&mut self.ctx, &mut self.target, &mut self.app, x, y);
        self.frame(6);
        assert!(self.app.settings_overlay.open, "齿轮应打开设置悬浮面板");
    }

    fn close_settings_via_button(&mut self) {
        self.click_button("关闭设置面板");
        self.frame(4);
        assert!(!self.app.settings_overlay.open, "关闭按钮应关闭设置悬浮面板");
    }

    /// 面板矩形 (left, top, right, bottom)：标题“设置”位于面板左上角内边距 24px。
    fn panel_rect(&self) -> (f32, f32, f32, f32) {
        let title = nodes(&self.ctx)
            .into_iter()
            .find(|n| n.role != Role::Button && n.name() == "设置")
            .expect("打开的设置面板应有标题“设置”");
        let left = title.x - PANEL_PADDING;
        let top = title.y - PANEL_PADDING;
        (
            left,
            top,
            (left + PANEL_W).min(self.width - PANEL_MARGIN),
            (top + PANEL_H).min(self.height - PANEL_MARGIN),
        )
    }

    fn panel_added_nodes(&self, before: &HashSet<String>) -> Vec<NodeView> {
        nodes(&self.ctx)
            .into_iter()
            .filter(|n| !before.contains(&node_sig(n)))
            .collect()
    }

    fn click_nav(&mut self, label: &str) {
        let (left, top, right, bottom) = self.panel_rect();
        let mut cands: Vec<NodeView> = nodes(&self.ctx)
            .into_iter()
            .filter(|n| {
                n.name() == label
                    && n.x >= left - 1.0
                    && n.x < left + 190.0
                    && n.y >= top - 12.0
                    && n.y <= bottom
            })
            .collect();
        cands.sort_by(|a, b| a.x.partial_cmp(&b.x).unwrap_or(std::cmp::Ordering::Equal));
        let node = cands.into_iter().next().unwrap_or_else(|| {
            panic!(
                "左侧导航应有“{label}”；面板控件：{:?}",
                nodes(&self.ctx)
                    .into_iter()
                    .filter(|n| n.x >= left && n.x <= right && n.y >= top && n.y <= bottom)
                    .map(|n| format!("{:?}:{}@{:.0},{:.0}", n.role, n.name(), n.x, n.y))
                    .collect::<Vec<_>>()
            )
        });
        let (x, y) = node.center();
        click_at(&mut self.ctx, &mut self.target, &mut self.app, x, y);
        self.frame(6);
    }

    fn content_rect(&self) -> (f32, f32, f32, f32) {
        let close = nodes(&self.ctx)
            .into_iter()
            .find(|n| n.role == Role::Button && n.name() == "关闭设置面板")
            .expect("打开的设置面板应有关闭按钮");
        let (left, _top, right, bottom) = self.panel_rect();
        (left + 200.0, close.y + close.h + 24.0, right - 40.0, bottom - 30.0)
    }

    fn scroll_content(&mut self, delta: f32) {
        let (left, top, right, bottom) = self.content_rect();
        let x = (left + right) / 2.0;
        let y = (top + bottom) / 2.0;
        self.ctx.input.pointer = Some((x, y));
        self.ctx.input.scroll = delta;
        self.ctx.frame(&mut self.target, &mut self.app);
        self.ctx.input.scroll = 0.0;
        self.ctx.frame(&mut self.target, &mut self.app);
        self.ctx.input.pointer = None;
        self.ctx.frame(&mut self.target, &mut self.app);
    }

    fn ensure_button_visible(&mut self, name: &str) -> NodeView {
        self.scroll_content(-4000.0);
        for _ in 0..40 {
            let (left, top, right, bottom) = self.content_rect();
            if let Some(node) = nodes(&self.ctx)
                .into_iter()
                .find(|n| n.role == Role::Button && n.name() == name)
            {
                let (cx, cy) = node.center();
                if cx >= left && cx <= right && cy >= top && cy <= bottom {
                    return node;
                }
            }
            self.scroll_content(240.0);
        }
        panic!(
            "滚动内容区后仍找不到可点击按钮 `{name}`；现有按钮：{:?}",
            nodes(&self.ctx)
                .into_iter()
                .filter(|n| n.role == Role::Button)
                .map(|n| format!("{}@{:.0},{:.0}", n.name(), n.x, n.y))
                .collect::<Vec<_>>()
        );
    }

    fn click_panel_button_scrolled(&mut self, name: &str) {
        let node = self.ensure_button_visible(name);
        let (x, y) = node.center();
        click_at(&mut self.ctx, &mut self.target, &mut self.app, x, y);
        self.frame(5);
    }
}

fn panel_texts(added: &[NodeView]) -> String {
    added
        .iter()
        .map(|n| format!("{} {}", n.label, n.value))
        .collect::<Vec<_>>()
        .join("\n")
}

fn is_control(role: Role) -> bool {
    matches!(role, Role::Button | Role::CheckBox | Role::ComboBox | Role::TextInput)
}

// 1（§4.1）：SettingsOverlay 默认关闭、默认 General；open_settings_at(Fonts) 打开后 section==Fonts；关闭后回到 return_screen。
#[test]
fn settings_overlay_state_defaults_and_open_close() {
    let overlay = SettingsOverlay::default();
    assert!(!overlay.open, "默认关闭");
    assert_eq!(overlay.section, SettingsSection::General, "默认子页为常规");
    assert_eq!(overlay.return_screen, Screen::Home);

    let mut overlay = SettingsOverlay::default();
    overlay.open_at(SettingsSection::Fonts, Screen::Project);
    assert!(overlay.open);
    assert_eq!(overlay.section, SettingsSection::Fonts);
    assert_eq!(overlay.return_screen, Screen::Project, "打开时记录当前屏幕");
    overlay.close();
    assert!(!overlay.open, "close 只关闭面板");
    assert_eq!(overlay.return_screen, Screen::Project, "关闭后回到打开前的屏幕");
    assert_eq!(overlay.section, SettingsSection::Fonts);
}

// 2（§4.2）：面板打开/关闭不改 Screen / 当前项目 / 当前公文 / 编辑缓冲区；写作中自动保存仍按期落盘。
#[test]
fn panel_toggle_preserves_screen_document_buffer_and_autosave_continues() {
    let mut fx = open_fixture("autosave", StartAt::Writing);
    let doc_id = fx.app.editor.as_ref().unwrap().doc_id.clone();
    let body_file = fx.root.join("docs").join(&doc_id).join("正文.md");
    fx.click_at(600.0, 620.0);
    type_text(&mut fx.ctx, &mut fx.target, &mut fx.app, "改");
    fx.frame(2);
    let draft = fx.app.editor.as_ref().unwrap().draft.buffer.clone();
    assert!(draft.contains('改') && draft != CLEAN_BODY, "应产生未落盘草稿");

    fx.open_settings_via_gear();
    assert_eq!(fx.app.screen, Screen::Writing);
    assert_eq!(fx.app.settings_overlay.return_screen, Screen::Writing);
    assert!(fx.app.workspace.is_some());
    assert_eq!(fx.app.editor.as_ref().unwrap().doc_id, doc_id);
    assert_eq!(fx.app.editor.as_ref().unwrap().draft.buffer, draft);

    // 面板打开期间等待自动保存防抖到期：正文仍按期落盘，草稿不丢。
    std::thread::sleep(Duration::from_millis(650));
    fx.frame(5);
    assert_eq!(fx.app.screen, Screen::Writing, "面板打开不得切屏");
    assert_eq!(fx.app.editor.as_ref().unwrap().doc_id, doc_id, "面板打开不得切公文");
    assert_eq!(fx.app.editor.as_ref().unwrap().draft.buffer, draft, "草稿不得丢失");
    let saved = std::fs::read_to_string(&body_file).expect("读正文文件");
    assert!(saved.contains('改'), "设置面板打开时自动保存仍应按期落盘：{saved:?}");
    assert!(fx.app.settings_overlay.open, "自动保存不应关闭设置面板");

    fx.close_settings_via_button();
    assert_eq!(fx.app.screen, Screen::Writing, "关闭面板仍停留在写作页");
    assert_eq!(fx.app.editor.as_ref().unwrap().doc_id, doc_id);
    assert_eq!(fx.app.editor.as_ref().unwrap().draft.buffer, draft);
}

// 3（§4.3；S5.9 迁移）：主题切换写 ui.toml 的 theme，保留磁盘 default_template、last_project
// 与 font_guide_dismissed（S5.9 起该键在白名单并总是写出），不覆盖其它键。
#[test]
fn theme_switch_merges_disk_settings_and_preserves_font_guide_dismissed() {
    let mut fx = open_fixture("theme", StartAt::Writing);
    fx.open_settings_via_gear();
    assert_eq!(fx.app.settings_overlay.section, SettingsSection::General);
    fx.click_text("外观主题");
    fx.frame(4);
    let dark = nodes(&fx.ctx)
        .into_iter()
        .find(|n| n.name() == "深色")
        .expect("展开主题下拉后应有“深色”选项");
    let (x, y) = dark.center();
    fx.click_at(x, y);
    fx.frame(8);

    assert_eq!(fx.app.theme_preference(), ThemePreference::Dark, "主题立即生效");
    let saved = load_settings(&fx.settings).expect("读 ui.toml");
    assert_eq!(saved.theme, ThemePreference::Dark, "ui.toml 的 theme 应为 dark");
    assert_eq!(
        saved.default_template.as_deref(),
        Some("内部稿"),
        "写盘前须合并磁盘上的 default_template"
    );
    assert_eq!(
        saved.last_project.as_deref(),
        Some(fx.root.to_string_lossy().as_ref()),
        "写盘前须合并磁盘上的 last_project"
    );
    assert!(
        saved.font_guide_dismissed,
        "写盘前须合并磁盘上的 font_guide_dismissed（true）"
    );
    let raw = std::fs::read_to_string(&fx.settings).unwrap();
    assert!(
        raw.contains("font_guide_dismissed = true"),
        "S5.9 起 font_guide_dismissed 应在白名单并写出：{raw}"
    );
    assert!(fx.app.settings_overlay.open, "主题写盘成功后面板不关闭");
}

// 5（§4.5、§4.13、§3.9）：首页 / 项目页 / 写作页左下角齿轮打开面板、压暗主界面、关闭回到原屏幕与原选择；
// 遮罩点击不穿透；项目设置仍在项目页，设置面板无项目字段。
#[test]
fn gears_open_panel_dim_background_and_return_home_project_writing() {
    // --- 首页 ---
    let mut fx = open_fixture("gear-home", StartAt::Home);
    assert!(fx.app.workspace.is_none());
    let row = nodes(&fx.ctx)
        .into_iter()
        .filter(|n| n.name() == "设置测试项目")
        .min_by(|a, b| a.y.partial_cmp(&b.y).unwrap())
        .expect("首页应显示已登记项目行");
    let before_lum = mean_luminance(&fx.target, (0, 0, 180, 80));
    assert!(before_lum > 0.4, "浅色首页左上应明亮：{before_lum}");
    fx.open_settings_via_gear();
    assert_eq!(fx.app.settings_overlay.section, SettingsSection::General);
    assert_eq!(fx.app.settings_overlay.return_screen, Screen::Home);
    assert_eq!(fx.app.screen, Screen::Home, "打开设置不切换页面");
    assert!(node_by_name(&fx.ctx, "设置测试项目").is_some(), "底层首页仍在后台");
    let after_lum = mean_luminance(&fx.target, (0, 0, 180, 80));
    assert!(
        after_lum < before_lum - 0.02,
        "面板打开后主界面应被压暗：before={before_lum} after={after_lum}"
    );
    // 点底层齿轮原位置：命中的是遮罩（关闭面板），不穿透再次打开面板。
    let gear = fx.gear_node().expect("底层齿轮仍在树中");
    let (gx, gy) = gear.center();
    fx.click_at(gx, gy);
    assert!(!fx.app.settings_overlay.open, "点遮罩关闭设置面板");
    assert_eq!(fx.app.screen, Screen::Home, "遮罩点击不穿透到首页");
    // 重新打开后用关闭按钮关闭，回首页且原有项目行仍在。
    fx.open_settings_via_gear();
    fx.close_settings_via_button();
    assert_eq!(fx.app.screen, Screen::Home);
    assert_eq!(fx.app.settings_overlay.return_screen, Screen::Home);
    let row_after = node_by_name(&fx.ctx, "设置测试项目").expect("关闭后首页项目行仍在");
    assert!((row_after.y - row.y).abs() < 1.0, "关闭后回到原有首页选择");

    // --- 项目页 ---
    let mut fx = open_fixture("gear-project", StartAt::Project);
    assert_eq!(fx.app.screen, Screen::Project);
    assert!(node_by_name(&fx.ctx, "项目设置").is_some(), "项目页仍保留项目设置入口");
    let before_lum = mean_luminance(&fx.target, (0, 0, 180, 80));
    let before_sigs = all_sigs(&fx.ctx);
    fx.open_settings_via_gear();
    assert_eq!(fx.app.settings_overlay.return_screen, Screen::Project);
    assert_eq!(fx.app.screen, Screen::Project);
    assert!(node_by_name(&fx.ctx, "项目设置").is_some(), "底层项目页仍在后台");
    let after_lum = mean_luminance(&fx.target, (0, 0, 180, 80));
    assert!(after_lum < before_lum - 0.02, "项目页打开设置也应压暗");
    let added = fx.panel_added_nodes(&before_sigs);
    assert!(
        added.iter().all(|n| n.role != Role::TextInput),
        "常规子页不应出现任何文本输入（含项目字段）：{added:?}"
    );
    for forbidden in ["项目名称", "项目说明", "标签", "默认标题", "署名", "日期"] {
        assert!(
            !added.iter().any(|n| n.name().contains(forbidden)),
            "设置面板不应出现项目字段「{forbidden}」"
        );
    }
    assert!(
        !added.iter().any(|n| n.name() == "项目设置"),
        "项目设置入口仍在项目页而非设置面板"
    );
    // 点遮罩下底层顶栏“返回项目库”：只关闭面板，不切回首页。
    let back = nodes(&fx.ctx)
        .into_iter()
        .find(|n| n.name() == "返回项目库" && n.y < 48.0)
        .expect("项目页顶栏应有返回项目库");
    let (bx, by) = back.center();
    fx.click_at(bx, by);
    assert!(!fx.app.settings_overlay.open, "点遮罩关闭设置面板");
    assert_eq!(fx.app.screen, Screen::Project, "遮罩点击不穿透到返回项目库");
    fx.open_settings_via_gear();
    fx.press_key(Key::Escape);
    assert!(!fx.app.settings_overlay.open, "Esc 关闭设置面板");
    assert_eq!(fx.app.screen, Screen::Project);
    assert!(node_by_name(&fx.ctx, "新建公文").is_some());

    // --- 写作页 ---
    let mut fx = open_fixture("gear-writing", StartAt::Writing);
    let doc_id = fx.app.editor.as_ref().unwrap().doc_id.clone();
    let draft = fx.app.editor.as_ref().unwrap().draft.buffer.clone();
    assert!(!fx.app.writing_ui.history_sidebar_open);
    let before_lum = mean_luminance(&fx.target, (0, 0, 180, 80));
    fx.open_settings_via_gear();
    assert_eq!(fx.app.settings_overlay.return_screen, Screen::Writing);
    assert_eq!(fx.app.screen, Screen::Writing);
    assert!(fx.gear_node().is_some(), "底层写作页仍在后台");
    let after_lum = mean_luminance(&fx.target, (0, 0, 180, 80));
    assert!(after_lum < before_lum - 0.02, "写作页打开设置也应压暗");
    // 点遮罩下顶栏“历史”：不穿透（不展开历史栏），只关闭面板。
    let history = nodes(&fx.ctx)
        .into_iter()
        .find(|n| n.name() == "历史" && n.x >= 64.0 && n.y < 48.0)
        .expect("写作顶栏应有历史按钮");
    let (hx, hy) = history.center();
    fx.click_at(hx, hy);
    assert!(!fx.app.settings_overlay.open, "点遮罩关闭设置面板");
    assert!(!fx.app.writing_ui.history_sidebar_open, "遮罩点击不穿透到顶栏历史");
    assert_eq!(fx.app.screen, Screen::Writing);
    fx.open_settings_via_gear();
    fx.press_key(Key::Escape);
    assert!(!fx.app.settings_overlay.open, "Esc 关闭设置面板");
    assert_eq!(fx.app.screen, Screen::Writing);
    assert_eq!(fx.app.editor.as_ref().unwrap().doc_id, doc_id);
    assert_eq!(fx.app.editor.as_ref().unwrap().draft.buffer, draft);
}

// 6（§4.6）：左侧五子页可切换；内容区只滚动自身，不撑高面板。
#[test]
fn five_sections_switch_and_content_scrolls_inside_fixed_panel() {
    let mut fx = open_fixture("nav-scroll", StartAt::Writing);
    fx.open_settings_via_gear();
    let (left, top, right, bottom) = fx.panel_rect();
    assert!((right - left - PANEL_W).abs() < 2.0, "面板宽度应约 860：{left}..{right}");
    assert!((bottom - top - PANEL_H).abs() < 4.0, "800 高窗口下面板高度应约 690：{top}..{bottom}");
    assert!(left >= PANEL_MARGIN - 1.0 && right <= fx.width - PANEL_MARGIN + 1.0);
    assert!(top >= PANEL_MARGIN - 1.0 && bottom <= fx.height - PANEL_MARGIN + 1.0);

    for (label, section, marker) in [
        ("字体", SettingsSection::Fonts, "重新检查字体"),
        ("模板库", SettingsSection::Templates, "新建模板按钮"),
        ("版本历史", SettingsSection::VersionHistory, "本页暂无可调项"),
        ("关于", SettingsSection::About, "应用名称：Docunexus"),
        ("常规", SettingsSection::General, "外观主题"),
    ] {
        fx.click_nav(label);
        assert_eq!(fx.app.settings_overlay.section, section, "点“{label}”应切到对应子页");
        assert!(fx.app.settings_overlay.open);
        assert!(
            all_text_contains(&fx.ctx, marker),
            "“{label}”子页应显示 `{marker}`"
        );
    }
    // 左侧导航五项顺序为 常规 / 字体 / 模板库 / 版本历史 / 关于。
    let (left, _top, _right, _bottom) = fx.panel_rect();
    let mut ys: Vec<(f32, String)> = ["常规", "字体", "模板库", "版本历史", "关于"]
        .iter()
        .map(|label| {
            let node = nodes(&fx.ctx)
                .into_iter()
                .filter(|n| n.name() == *label && n.x >= left && n.x < left + 190.0)
                .min_by(|a, b| a.x.partial_cmp(&b.x).unwrap())
                .unwrap_or_else(|| panic!("导航应有 {label}"));
            (node.y, (*label).to_owned())
        })
        .collect();
    ys.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap());
    assert_eq!(
        ys.iter().map(|(_, l)| l.as_str()).collect::<Vec<_>>(),
        vec!["常规", "字体", "模板库", "版本历史", "关于"],
        "左侧导航顺序应固定为五个子页"
    );

    // 模板库进入字段编辑器后内容很长：滚动内容区，顶部控件移出，面板标题/关闭按钮位置不变。
    fx.click_nav("模板库");
    fx.click_button("编辑:内部稿");
    fx.frame(4);
    let create_before = node_by_name(&fx.ctx, "新建模板按钮")
        .or_else(|| node_by_name(&fx.ctx, "保存模板字段"))
        .expect("模板库顶部应有控件");
    let close_before = node_by_name(&fx.ctx, "关闭设置面板").unwrap();
    fx.scroll_content(300.0);
    let close_after = node_by_name(&fx.ctx, "关闭设置面板").unwrap();
    assert!(
        (close_after.x - close_before.x).abs() < 0.5 && (close_after.y - close_before.y).abs() < 0.5,
        "滚动内容区不应移动面板关闭按钮：{close_before:?} -> {close_after:?}"
    );
    let moved = node_by_name(&fx.ctx, "新建模板按钮")
        .map(|n| n.y < create_before.y - 50.0)
        .unwrap_or(true);
    assert!(moved, "滚动内容区后顶部控件应移出视口或明显上移");
    let (_l, _t, _r, bottom_after) = fx.panel_rect();
    assert!((bottom_after - bottom).abs() < 2.0, "滚动不应撑高面板");
}

// 7（§4.7、§4.13）：常规子页四项；无项目分区 / 字体表单 / 模板摘要 / 项目字段输入。
#[test]
fn general_subpage_has_four_sections_without_moved_sections_or_project_fields() {
    let mut fx = open_fixture("general", StartAt::Writing);
    let before_sigs = all_sigs(&fx.ctx);
    fx.open_settings_via_gear();
    let added = fx.panel_added_nodes(&before_sigs);
    let texts = panel_texts(&added);
    for needle in [
        "主题",
        "外观主题",
        "属性备份",
        "导出备份",
        "从备份恢复",
        "%APPDATA%\\Docunexus",
        "项目数据（项目属性、公文、资源与版本历史）位于各项目文件夹内。",
        "数据位置",
        "启动进入项目库；不自动打开上次项目。",
        "启动行为",
    ] {
        assert!(texts.contains(needle), "常规子页应包含 `{needle}`：\n{texts}");
    }
    for forbidden in [
        "管理模板库",
        "自定义模板",
        "字体验证状态",
        "小标宋",
        "扩展 B",
        "打开目录",
        "打开上次项目",
        "项目设置",
    ] {
        assert!(
            !added.iter().any(|n| n.name() == forbidden),
            "常规子页不应出现「{forbidden}」"
        );
    }
    assert!(
        !added.iter().any(|n| n.role == Role::TextInput),
        "常规子页不应有文本输入控件（项目字段已迁至项目页）"
    );
    let combos: Vec<&str> = added
        .iter()
        .filter(|n| n.role == Role::ComboBox)
        .map(|n| n.name())
        .collect();
    assert_eq!(combos, vec!["外观主题"], "常规子页只应有主题下拉");
    let export = added
        .iter()
        .find(|n| n.role == Role::Button && n.name() == "导出备份")
        .expect("应有导出备份按钮");
    let restore = added
        .iter()
        .find(|n| n.role == Role::Button && n.name() == "从备份恢复")
        .expect("应有从备份恢复按钮");
    assert!(!export.disabled && !restore.disabled, "已打开项目时备份按钮可用");
    let export_btn = node_by_name(&fx.ctx, "导出备份").unwrap();
    let restore_btn = node_by_name(&fx.ctx, "从备份恢复").unwrap();
    assert!(!export_btn.disabled && !restore_btn.disabled);
    // 备份导出走请求路径：点击后弹出保存文件对话框请求，面板仍打开。
    fx.click_panel_button_scrolled("导出备份");
    assert!(fx.app.settings_overlay.open);
}

// 7b（§3.3）：未打开项目时“导出备份 / 从备份恢复”禁用。
#[test]
fn general_backup_buttons_disabled_without_open_project() {
    let mut fx = open_fixture("general-home", StartAt::Home);
    assert!(fx.app.workspace.is_none());
    fx.open_settings_via_gear();
    let export = nodes(&fx.ctx)
        .into_iter()
        .find(|n| n.role == Role::Button && n.name() == "导出备份")
        .expect("应有导出备份按钮");
    let restore = nodes(&fx.ctx)
        .into_iter()
        .find(|n| n.role == Role::Button && n.name() == "从备份恢复")
        .expect("应有从备份恢复按钮");
    assert!(export.disabled, "无打开项目时导出备份禁用");
    assert!(restore.disabled, "无打开项目时从备份恢复禁用");
    // 点禁用按钮不触发文件对话框、不关闭面板。
    let (x, y) = export.center();
    fx.click_at(x, y);
    assert!(fx.app.settings_overlay.open, "点禁用按钮不应关闭面板");
    assert!(!all_text_contains(&fx.ctx, "主题选择未能保存"));
}

// 8（§4.8）：字体子页显示字体验证状态、重新检查按钮与表单；保存有效配置重载；无效路径不写盘。
#[test]
fn fonts_subpage_rechecks_saves_valid_and_rejects_invalid_path() {
    let mut fx = open_fixture("fonts", StartAt::Writing);
    fx.open_settings_via_gear();
    fx.click_nav("字体");
    assert_eq!(fx.app.settings_overlay.section, SettingsSection::Fonts);
    assert!(fx.app.font_state.is_available(), "进入字体子页应重新检查并通过");
    assert!(all_text_contains(&fx.ctx, "字体验证状态：通过"), "应显示通过状态");
    assert!(
        nodes(&fx.ctx)
            .iter()
            .any(|n| n.role == Role::Button && n.name() == "重新检查字体"),
        "应有重新检查字体按钮"
    );
    assert!(node_by_name(&fx.ctx, "小标宋字体路径").is_some(), "应有字体路径表单");

    // 保存有效配置：复制字体文件改路径，点“保存”→写 fonts.toml、重载 FontSet、强制重算编辑器。
    let copied = fx._dir.join("copy-font.ttf");
    std::fs::copy(&fx.font_file, &copied).unwrap();
    fx.app
        .font_form
        .set_path_text(Slot::XiaoBiaoSong, copied.to_string_lossy().into_owned());
    let count_before = fx.app.editor.as_ref().unwrap().draft.compute_count;
    fx.click_panel_button_scrolled("保存");
    fx.frame(8);
    assert!(fx.app.font_form.last_ok, "有效配置应保存成功：{:?}", fx.app.font_form.messages);
    let saved = dnx_doc::load_font_config(&fx.fonts_toml).unwrap();
    assert_eq!(saved.xiao_biao_song, copied, "fonts.toml 写入新路径");
    assert!(fx.app.font_state.is_available());
    assert!(
        fx.app.editor.as_ref().unwrap().draft.compute_count > count_before,
        "保存成功后必须强制重算当前编辑器"
    );
    assert!(fx.app.settings_overlay.open);

    // 无效路径：错误消息带上路径、fonts.toml 不变、编辑器仍在。
    let before_bytes = std::fs::read(&fx.fonts_toml).unwrap();
    let bad = fx._dir.join("不存在字体_7c1a.ttf");
    let bad_text = bad.to_string_lossy().replace('\\', "/");
    fx.app
        .font_form
        .set_path_text(Slot::XiaoBiaoSong, bad_text.clone());
    fx.click_panel_button_scrolled("保存");
    fx.frame(6);
    assert!(!fx.app.font_form.last_ok, "不存在路径不应通过验证");
    assert!(
        fx.app
            .font_form
            .messages
            .iter()
            .any(|m| m.contains("不存在字体_7c1a.ttf")),
        "错误提示应包含出错路径：{:?}",
        fx.app.font_form.messages
    );
    assert_eq!(
        std::fs::read(&fx.fonts_toml).unwrap(),
        before_bytes,
        "验证失败时 fonts.toml 不得改写"
    );
    assert!(fx.app.editor.is_some(), "字体保存失败不影响当前公文");

    // 切走再进入字体子页：重新按配置读取表单（不是每帧读盘）并重新检查。
    fx.click_nav("常规");
    fx.click_nav("字体");
    assert_eq!(
        fx.app.font_form.path_text(Slot::XiaoBiaoSong),
        copied.to_string_lossy(),
        "进入字体子页应从 fonts.toml 重读已保存路径"
    );
    assert!(fx.app.font_state.is_available());

    // 运行期删除字体文件后点“重新检查字体”：顶部状态显示未通过。
    std::fs::remove_file(&copied).unwrap();
    fx.click_panel_button_scrolled("重新检查字体");
    fx.frame(6);
    assert!(!fx.app.font_state.is_available(), "字体文件被删后重新检查应报未通过");
    assert!(
        all_text_contains(&fx.ctx, "字体验证状态") && !all_text_contains(&fx.ctx, "字体验证状态：通过"),
        "字体子页应显示未通过状态"
    );
}

// 9（§4.9、§4.15）：模板库子页显示列表与既有操作；模板名称/删除确认对话框在面板之上；
// Esc 优先关对话框、面板仍在；取消不写盘；删除确认后写盘并刷新列表。
#[test]
fn templates_subpage_dialogs_sit_above_panel_and_escape_closes_dialog_first() {
    let mut fx = open_fixture("templates", StartAt::Writing);
    fx.open_settings_via_gear();
    fx.click_nav("模板库");
    assert_eq!(fx.app.settings_overlay.section, SettingsSection::Templates);
    for button in [
        "新建模板按钮",
        "设为默认:内部稿",
        "编辑:内部稿",
        "重命名:内部稿",
        "删除:内部稿",
        "编辑:坏模板",
        "删除:坏模板",
    ] {
        assert!(
            nodes(&fx.ctx)
                .iter()
                .any(|n| n.role == Role::Button && n.name() == button),
            "模板库应有按钮 `{button}`"
        );
    }

    // 删除确认对话框：Esc 只关对话框，面板仍在、文件未被删除。
    fx.click_button("删除:内部稿");
    fx.frame(4);
    assert!(
        all_text_contains(&fx.ctx, "删除模板「内部稿」？"),
        "应弹出删除确认对话框"
    );
    assert!(fx.app.settings_overlay.open, "对话框打开时设置面板仍在");
    fx.press_key(Key::Escape);
    assert!(
        !all_text_contains(&fx.ctx, "删除模板「内部稿」？"),
        "Esc 应先关闭删除确认对话框"
    );
    assert!(fx.app.settings_overlay.open, "Esc 关闭对话框后设置面板仍在");
    assert!(fx.templates.join("内部稿.toml").is_file(), "取消删除不写盘");

    // 重命名对话框：Esc 只关对话框，面板仍在、文件未被改名。
    fx.click_button("重命名:内部稿");
    fx.frame(4);
    assert!(
        node_by_name(&fx.ctx, "模板名称输入").is_some(),
        "应弹出模板名称对话框"
    );
    assert!(fx.app.settings_overlay.open);
    fx.press_key(Key::Escape);
    assert!(
        node_by_name(&fx.ctx, "模板名称输入").is_none(),
        "Esc 应先关闭模板名称对话框"
    );
    assert!(fx.app.settings_overlay.open, "Esc 关闭名称对话框后设置面板仍在");
    assert!(
        fx.app.templates_ui.name_dialog.is_none(),
        "Esc 关闭模板名称对话框后 TemplatesUi 名称对话框状态应同步清空"
    );
    assert!(fx.templates.join("内部稿.toml").is_file(), "取消重命名不写盘");
    assert!(!fx.templates.join("改名稿.toml").exists());
    assert!(
        nodes(&fx.ctx)
            .iter()
            .any(|n| n.role == Role::Button && n.name() == "重命名:内部稿"),
        "取消后仍在模板库原位置"
    );
    // 取消后再次打开重命名对话框：应重新出现并预填原名，不残留旧弹窗状态。
    fx.click_button("重命名:内部稿");
    fx.frame(4);
    let input = node_by_name(&fx.ctx, "模板名称输入")
        .expect("取消后再次点重命名应重新出现模板名称输入框");
    assert_eq!(input.value, "内部稿", "重命名对话框应重新预填原名");
    fx.press_key(Key::Escape);
    assert!(
        node_by_name(&fx.ctx, "模板名称输入").is_none(),
        "第二次 Esc 也应关闭模板名称对话框"
    );
    assert!(fx.app.settings_overlay.open);

    // 真正确认删除：写盘、面板保持打开、列表刷新。
    fx.click_button("删除:内部稿");
    fx.frame(4);
    fx.click_button("确认删除");
    fx.frame(8);
    assert!(!fx.templates.join("内部稿.toml").exists(), "确认删除应写盘");
    assert!(fx.app.settings_overlay.open, "删除后仍在设置面板");
    assert!(
        !nodes(&fx.ctx)
            .iter()
            .any(|n| n.role == Role::Button && n.name() == "删除:内部稿"),
        "模板列表应刷新"
    );
    assert!(
        nodes(&fx.ctx)
            .iter()
            .any(|n| n.role == Role::Button && n.name() == "删除:坏模板"),
        "其他模板仍列出"
    );
}

// 10（§4.10）：版本历史只读说明；无提交列表 / diff / 回滚 / 清除按钮 / 可调开关 / 保留数量控件。
#[test]
fn version_history_subpage_is_read_only_without_controls_or_commit_list() {
    let mut fx = open_fixture("history-readonly", StartAt::Writing);
    let before_sigs = all_sigs(&fx.ctx);
    fx.open_settings_via_gear();
    fx.click_nav("版本历史");
    assert_eq!(fx.app.settings_overlay.section, SettingsSection::VersionHistory);
    let added = fx.panel_added_nodes(&before_sigs);
    let texts = panel_texts(&added);
    for needle in [
        "本页暂无可调项",
        "提交由作者手动触发",
        "提交说明可选",
        "没有任何改动时不能提交",
        "提交前会先把未保存的正文与属性落盘",
        "回滚、标签与清除历史都是单篇公文的操作",
        "写作页右侧历史栏 / 历史面板",
        "彻底清除历史需要两次确认",
        "是否同时删除工作区文件",
        "默认不勾选",
        "当前没有自动保留或自动清理策略",
    ] {
        assert!(texts.contains(needle), "版本历史说明应覆盖 `{needle}`：\n{texts}");
    }
    let nav_labels = ["常规", "字体", "模板库", "版本历史", "关于"];
    for node in &added {
        let name = node.name();
        if !is_control(node.role) {
            // 纯文本也不应出现未定义的“保留 N 个”样式。
            if name.contains("保留") && name.chars().any(|c| c.is_ascii_digit()) {
                panic!("版本历史只读页不应出现保留数量文案：{name}");
            }
            continue;
        }
        assert!(!node.disabled, "只读页不应放置禁用控件：{node:?}");
        if node.role == Role::Button && (name == "关闭设置面板" || nav_labels.contains(&name)) {
            continue;
        }
        panic!("版本历史只读页不应有额外控件：{:?} {name}", node.role);
    }
    for forbidden in ["差异", "回滚", "清除", "删除", "设为默认", "保存", "提交", "新建", "标签"] {
        assert!(
            !added
                .iter()
                .any(|n| is_control(n.role) && n.name().contains(forbidden)),
            "版本历史只读页不应有含「{forbidden}」的操作控件"
        );
    }
    assert!(
        !added.iter().any(|n| matches!(
            n.role,
            Role::CheckBox | Role::ComboBox | Role::TextInput
        )),
        "版本历史只读页不应有任何输入 / 勾选 / 开关控件"
    );
}

// 11（§4.11）：关于子页显示应用名与版本、数据位置、字体不内置与离线说明；无网络/更新入口。
#[test]
fn about_subpage_shows_version_location_font_and_offline_without_network_entries() {
    let mut fx = open_fixture("about", StartAt::Writing);
    let before_sigs = all_sigs(&fx.ctx);
    fx.open_settings_via_gear();
    fx.click_nav("关于");
    assert_eq!(fx.app.settings_overlay.section, SettingsSection::About);
    let added = fx.panel_added_nodes(&before_sigs);
    let texts = panel_texts(&added);
    for needle in [
        "应用名称：Docunexus",
        "版本：0.",
        "数据位置：%APPDATA%\\Docunexus",
        "不内置",
        "不分发",
        "由用户配置",
        "离线运行",
        "不联网",
    ] {
        assert!(texts.contains(needle), "关于子页应包含 `{needle}`：\n{texts}");
    }
    let version = format!("版本：{}", env!("CARGO_PKG_VERSION"));
    assert!(texts.contains(&version), "应显示 crate 版本号：{version}");
    let nav_labels = ["常规", "字体", "模板库", "版本历史", "关于"];
    for node in &added {
        let name = node.name();
        if node.role == Role::Button {
            assert!(
                name == "关闭设置面板" || nav_labels.contains(&name),
                "关于子页只应有导航与关闭按钮，不应有外部入口：{name}"
            );
        } else if is_control(node.role) {
            panic!("关于子页不应有输入 / 选择控件：{:?} {name}", node.role);
        }
        for forbidden in ["更新", "http", "网络", "链接", "授权", "隐私", "字体检测"] {
            assert!(
                !name.contains(forbidden),
                "关于子页不应出现「{forbidden}」：{name}"
            );
        }
    }
}

// 12（§4.12、§3.8）：旧设置抽屉已删除，设置唯一入口是左下角齿轮。
#[test]
fn legacy_settings_drawer_removed_and_gear_is_only_settings_entry() {
    for (tag, start, expected_screen) in [
        ("no-drawer-home", StartAt::Home, Screen::Home),
        ("no-drawer-project", StartAt::Project, Screen::Project),
        ("no-drawer-writing", StartAt::Writing, Screen::Writing),
    ] {
        let fx = open_fixture(tag, start);
        assert_eq!(fx.app.screen, expected_screen);
        assert!(!fx.app.settings_overlay.open);
        for forbidden in [
            "抽屉",
            "关闭抽屉",
            "设置子页",
            "管理模板库",
            "常规设置",
            "模板库",
            "版本历史",
            "字体验证状态",
        ] {
            assert!(
                !all_text_contains(&fx.ctx, forbidden),
                "{expected_screen:?} 不应再出现旧设置抽屉内容「{forbidden}」"
            );
        }
        let settings_buttons: Vec<NodeView> = nodes(&fx.ctx)
            .into_iter()
            .filter(|n| n.role == Role::Button && n.name() == "设置")
            .collect();
        assert_eq!(
            settings_buttons.len(),
            1,
            "{expected_screen:?} 只应有唯一设置齿轮：{settings_buttons:?}"
        );
        let gear = &settings_buttons[0];
        assert!(
            gear.x < 80.0 && gear.y > fx.height - 130.0,
            "{expected_screen:?} 齿轮应在左下角：{gear:?}"
        );
        assert!(
            !all_text_contains(&fx.ctx, "旧设置抽屉") && node_by_name(&fx.ctx, "常规").is_none(),
            "旧抽屉的常规页不应常驻"
        );
    }
}

// 15（§4.15）：备份恢复确认对话框在面板之上；取消不写盘且仍在面板；Esc 先关对话框再关面板。
#[test]
fn backup_restore_confirm_dialog_cancel_and_escape_order() {
    let mut fx = open_fixture("backup-modal", StartAt::Writing);
    let backup = fx._dir.join("属性备份.toml");
    dnx_doc::export_meta_backup(&fx.root, &backup).expect("导出属性备份");
    let before_bytes = std::fs::read(fx.root.join("project.toml")).unwrap();
    fx.open_settings_via_gear();

    fx.app.handle_backup_open_result(&backup);
    fx.frame(6);
    assert!(
        all_text_contains(&fx.ctx, "将覆盖项目属性与全部公文的属性"),
        "应弹出恢复确认对话框"
    );
    assert!(fx.app.settings_overlay.open, "确认框打开时设置面板仍在");
    // 取消：不写盘、对话框关闭、仍在设置面板。
    fx.click_button("取消");
    fx.frame(4);
    assert!(!all_text_contains(&fx.ctx, "将覆盖项目属性与全部公文的属性"));
    assert!(fx.app.settings_overlay.open, "取消恢复后仍在设置面板");
    assert_eq!(
        std::fs::read(fx.root.join("project.toml")).unwrap(),
        before_bytes,
        "取消恢复不写盘"
    );

    // 再次弹出确认框：第一次 Esc 只关对话框，第二次 Esc 才关设置面板。
    fx.app.handle_backup_open_result(&backup);
    fx.frame(6);
    assert!(all_text_contains(&fx.ctx, "将覆盖项目属性与全部公文的属性"));
    fx.press_key(Key::Escape);
    assert!(
        !all_text_contains(&fx.ctx, "将覆盖项目属性与全部公文的属性"),
        "第一次 Esc 应关闭恢复确认对话框"
    );
    assert!(fx.app.settings_overlay.open, "第一次 Esc 后设置面板仍在");
    fx.press_key(Key::Escape);
    assert!(!fx.app.settings_overlay.open, "第二次 Esc 才关闭设置面板");
    assert_eq!(fx.app.screen, Screen::Writing);
}

// 小窗口适配（§3.2、§3.9）：960×600 下面板不溢出、保留边距，导航与内容仍可操作。
#[test]
fn panel_fits_small_window_without_overflow_and_stays_operable() {
    let mut fx = open_fixture_sized("small-window", StartAt::Writing, 960.0, 600.0);
    let before_sigs = all_sigs(&fx.ctx);
    fx.open_settings_via_gear();
    let (left, top, right, bottom) = fx.panel_rect();
    assert!(
        left >= PANEL_MARGIN - 1.0 && top >= PANEL_MARGIN - 1.0,
        "小窗口面板应保留边距：left={left} top={top}"
    );
    assert!(
        right <= fx.width - PANEL_MARGIN + 1.0 && bottom <= fx.height - PANEL_MARGIN + 1.0,
        "小窗口面板不得溢出：right={right} bottom={bottom}"
    );
    assert!(right - left <= fx.width * 0.9 + 1.0, "面板宽不超过窗口约 90%");
    assert!(bottom - top <= fx.height * 0.9 + 1.0, "面板高不超过窗口约 90%");
    let added = fx.panel_added_nodes(&before_sigs);
    for node in &added {
        assert!(
            node.x >= -1.0
                && node.y >= -1.0
                && node.x + node.w <= fx.width + 1.0
                && node.y + node.h <= fx.height + 1.0,
            "面板节点不得溢出窗口：{node:?}"
        );
    }
    for label in ["常规", "字体", "模板库", "版本历史", "关于"] {
        fx.click_nav(label);
        assert_eq!(fx.app.settings_overlay.section, match label {
            "常规" => SettingsSection::General,
            "字体" => SettingsSection::Fonts,
            "模板库" => SettingsSection::Templates,
            "版本历史" => SettingsSection::VersionHistory,
            _ => SettingsSection::About,
        });
    }
    // 小窗口下模板库仍可滚动并操作。
    fx.click_nav("模板库");
    fx.click_panel_button_scrolled("删除:坏模板");
    fx.frame(4);
    assert!(all_text_contains(&fx.ctx, "删除模板「坏模板」？"), "小窗口下仍可打开删除确认框");
    fx.press_key(Key::Escape);
    assert!(fx.app.settings_overlay.open, "小窗口下 Esc 先关对话框");
    fx.close_settings_via_button();
    assert_eq!(fx.app.screen, Screen::Writing);
}
