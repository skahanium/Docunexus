//! S5.9 离屏集成测试：字体自动探测与首次引导。
//!
//! 覆盖：启动不触发探测、首次进入字体子页懒启动与缓存、重新探测与运行中忽略重复触发、
//! 不自动填入、只填空项/不可加载项、ExtB 与无候选槽、替代字体保存与导出、
//! 首次引导横幅三屏出现/去配置字体/稍后持久化/重启仍隐藏、成功保存字体后重置关闭标记、
//! ui.toml 合并保留、字体有效无横幅/异常已关闭仍阻塞导出、探测失败降级与手动表单可用。

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, SystemTime};

use cpui::accesskit::Role;
use cpui::{Context, FontSet, Offscreen, Theme};
use dnx_app::export::TemplateChoice;
use dnx_app::fonts::FontIssue;
use dnx_app::library::{self, ProjectRegistry};
use dnx_app::project;
use dnx_app::settings::{AppSettings, ThemePreference, load_settings, save_settings};
use dnx_app::ui::font_form::Slot;
use dnx_app::ui::{DnxApp, Screen, SettingsSection};
use dnx_doc::{
    DocMeta, ProjectMeta, load_font_config, save_doc_meta, save_font_config, save_project_meta,
};
use dnx_font::{
    DetectedFont, DetectionReport, FontConfig, FontFaceIndices, FontTarget, LoadedFont,
    registered_names,
};

const W: f32 = 1280.0;
const H: f32 = 800.0;
const PANEL_W: f32 = 860.0;
const PANEL_H: f32 = 690.0;
const PANEL_PADDING: f32 = 24.0;
const CLEAN_BODY: &str = "# 测试公文\n\n各地区、各部门要认真贯彻执行本通知要求。\n";
const GUIDE_DESCRIPTION: &str =
    "缺字检查与已安装字体检查暂不可用；编辑、保存、提交与回滚不受影响。配置好字体后才能导出 Word。";

fn new_context_and_target(theme: Theme) -> (Context, Offscreen) {
    let fonts = FontSet::default();
    let target = Offscreen::with_fonts(W, H, 1.0, &fonts).expect("离屏渲染器应可创建");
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

fn node_by_name(ctx: &Context, name: &str) -> Option<NodeView> {
    nodes(ctx)
        .into_iter()
        .find(|node| node.label == name || node.value == name)
}

fn button_node(ctx: &Context, name: &str) -> Option<NodeView> {
    nodes(ctx)
        .into_iter()
        .find(|node| node.role == Role::Button && node.name() == name)
}

fn text_node_count(ctx: &Context, name: &str) -> usize {
    let tree = ctx.accessibility();
    tree.nodes
        .iter()
        .filter(|(_, node)| node.label().unwrap_or("") == name || node.value().unwrap_or("") == name)
        .count()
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

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let seq = SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("dnx-s5_9-{}-{seq}-{tag}", std::process::id()));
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

/// 字体测试环境契约：扫描系统与用户字体目录，动态挑覆盖中文且家族名在系统注册显示名里的字体。
fn find_cjk_font_file() -> &'static PathBuf {
    static FONT: OnceLock<PathBuf> = OnceLock::new();
    FONT.get_or_init(|| {
        let mut dirs = vec![
            PathBuf::from(std::env::var("WINDIR").unwrap_or_else(|_| r"C:\Windows".to_string()))
                .join("Fonts"),
        ];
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
    })
}

/// 字体测试环境契约：扫描系统字体，动态挑一个多 face 且第 1 个 face 可打开的字体文件。
fn find_multi_face_font_file() -> &'static PathBuf {
    static FONT: OnceLock<PathBuf> = OnceLock::new();
    FONT.get_or_init(|| {
        let mut dirs = vec![
            PathBuf::from(std::env::var("WINDIR").unwrap_or_else(|_| r"C:\Windows".to_string()))
                .join("Fonts"),
        ];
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
                    Some("ttf" | "ttc" | "otf" | "otc")
                ) {
                    files.push(path);
                }
            }
        }
        files.sort();
        files
            .into_iter()
            .find(|path| {
                let Ok(faces) = LoadedFont::faces(path) else {
                    return false;
                };
                faces.len() > 1 && LoadedFont::open_index(path, 1).is_ok()
            })
            .expect("字体测试环境契约：系统里应至少有一个多 face 字体文件（TTC/OTC）用于 face 索引测试")
    })
}

fn copy_fixture_font(dir: &Path, stem: &str) -> PathBuf {
    let source = find_cjk_font_file();
    let ext = source
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("ttf");
    let dest = dir.join(format!("{stem}.{ext}"));
    std::fs::copy(source, &dest).expect("复制夹具字体文件");
    dest
}

fn link_or_copy_font(source: &Path, dest: &Path) -> PathBuf {
    if std::fs::hard_link(source, dest).is_err() {
        std::fs::copy(source, dest).expect("复制夹具字体文件");
    }
    dest.to_path_buf()
}

fn write_valid_config(fonts_toml: &Path, font_path: &Path) {
    let config = FontConfig {
        xiao_biao_song: font_path.to_path_buf(),
        fang_song: font_path.to_path_buf(),
        hei_ti: font_path.to_path_buf(),
        kai_ti: font_path.to_path_buf(),
        song_ti: font_path.to_path_buf(),
        ext_b: None,
        face_indices: FontFaceIndices::default(),
    };
    save_font_config(fonts_toml, &config).expect("写 fonts.toml");
}

#[derive(Clone, Copy)]
enum FontMode {
    Missing,
    Valid,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Start {
    Home,
    Writing,
}

struct Paths {
    dir: TempDir,
    root: PathBuf,
    doc_id: String,
    settings: PathBuf,
    fonts_toml: PathBuf,
    templates: PathBuf,
    font_a: PathBuf,
    font_b: PathBuf,
    font_c: PathBuf,
}

fn prepare(tag: &str, mode: FontMode, dismissed: bool) -> Paths {
    let dir = TempDir::new(tag);
    let settings = dir.join("ui.toml");
    save_settings(&settings, &AppSettings::default()).expect("写初始 ui.toml");
    let fonts_toml = dir.join("fonts.toml");
    let templates = dir.join("templates");
    std::fs::create_dir_all(&templates).unwrap();
    std::fs::write(templates.join("内部稿.toml"), "[page]\nmargin_top_mm = 40\n").unwrap();

    let font_a = copy_fixture_font(&dir.0, "font-a");
    let ext = font_a
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("ttf");
    let font_b = link_or_copy_font(&font_a, &dir.0.join(format!("font-b.{ext}")));
    let font_c = link_or_copy_font(&font_a, &dir.0.join(format!("font-c.{ext}")));

    match mode {
        FontMode::Missing => {}
        FontMode::Valid => write_valid_config(&fonts_toml, &font_a),
    }

    let root = dir.join("项目");
    project::create_project(&root, "字体探测项目", &settings).expect("建项目");
    save_project_meta(
        &root.join("project.toml"),
        &ProjectMeta {
            name: Some("字体探测项目".to_owned()),
            title: Some("项目默认标题".to_owned()),
            signature: Some("某某办公室".to_owned()),
            date: Some("2026年12月31日".to_owned()),
            description: Some("项目说明".to_owned()),
            tags: Vec::new(),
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
    let mut registry = ProjectRegistry::default();
    library::register(&mut registry, &root);
    library::save_registry(&library::registry_path(&settings), &registry).expect("写登记表");

    save_settings(
        &settings,
        &AppSettings {
            theme: ThemePreference::Light,
            font_guide_dismissed: dismissed,
            default_template: None,
            last_project: None,
        },
    )
    .expect("写 ui.toml");
    Paths {
        dir,
        root,
        doc_id,
        settings,
        fonts_toml,
        templates,
        font_a,
        font_b,
        font_c,
    }
}

struct Fixture {
    paths: Paths,
    app: DnxApp,
    ctx: Context,
    target: Offscreen,
}

fn launch(paths: Paths, start: Start) -> Fixture {
    let mut app = DnxApp::new(
        paths.settings.clone(),
        paths.fonts_toml.clone(),
        paths.templates.clone(),
    );
    let (mut ctx, mut target) = new_context_and_target(app.cpui_theme());
    match start {
        Start::Home => {}
        Start::Writing => {
            app.open_project_from_library(&paths.root).expect("打开项目");
            app.open_document_in_current_project(&paths.doc_id)
                .expect("打开公文");
        }
    }
    frame_n(&mut ctx, &mut target, &mut app, 6);
    let expected = match start {
        Start::Home => Screen::Home,
        Start::Writing => Screen::Writing,
    };
    assert_eq!(app.screen, expected, "夹具应停在预期屏幕");
    Fixture {
        paths,
        app,
        ctx,
        target,
    }
}

fn fixture(tag: &str, mode: FontMode, start: Start, dismissed: bool) -> Fixture {
    launch(prepare(tag, mode, dismissed), start)
}

fn panel_rect(ctx: &Context) -> (f32, f32, f32, f32) {
    let title = nodes(ctx)
        .into_iter()
        .find(|n| n.role != Role::Button && n.name() == "设置")
        .expect("打开的设置面板应有标题“设置”");
    let left = title.x - PANEL_PADDING;
    let top = title.y - PANEL_PADDING;
    (left, top, left + PANEL_W, top + PANEL_H)
}

fn content_rect(ctx: &Context) -> (f32, f32, f32, f32) {
    let close = nodes(ctx)
        .into_iter()
        .find(|n| n.role == Role::Button && n.name() == "关闭设置面板")
        .expect("打开的设置面板应有关闭按钮");
    let (left, top, _right, _bottom) = panel_rect(ctx);
    (
        left + 200.0,
        close.y + close.h + 24.0,
        left + PANEL_W - 40.0,
        top + PANEL_H - 30.0,
    )
}

impl Fixture {
    fn frame(&mut self, n: usize) {
        frame_n(&mut self.ctx, &mut self.target, &mut self.app, n);
    }

    fn click_at(&mut self, x: f32, y: f32) {
        click_at(&mut self.ctx, &mut self.target, &mut self.app, x, y);
        self.frame(3);
    }

    fn click_node(&mut self, node: &NodeView) {
        let (x, y) = node.center();
        self.click_at(x, y);
    }

    fn find_button(&self, name: &str) -> Option<NodeView> {
        button_node(&self.ctx, name)
    }

    fn click_button(&mut self, name: &str) {
        let node = self.find_button(name).unwrap_or_else(|| {
            let buttons: Vec<String> = nodes(&self.ctx)
                .into_iter()
                .filter(|n| n.role == Role::Button)
                .map(|n| format!("{}@{:.0},{:.0}", n.name(), n.x, n.y))
                .collect();
            panic!("应能找到按钮“{name}”；现有按钮：{buttons:?}");
        });
        assert!(!node.disabled, "按钮“{name}”不应被禁用");
        self.click_node(&node);
    }

    fn click_text(&mut self, name: &str) {
        let node = node_by_name(&self.ctx, name)
            .unwrap_or_else(|| panic!("可访问性树里应能找到“{name}”"));
        self.click_node(&node);
    }

    fn click_editor(&mut self) {
        self.click_at(600.0, 640.0);
    }

    fn type_text(&mut self, text: &str) {
        self.ctx.input.text.push_str(text);
        self.ctx.frame(&mut self.target, &mut self.app);
        self.ctx.input.text.clear();
        self.frame(2);
    }

    fn scroll_content(&mut self, delta: f32) {
        let (left, top, right, bottom) = content_rect(&self.ctx);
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
        for _ in 0..60 {
            let (left, top, right, bottom) = content_rect(&self.ctx);
            if let Some(node) = self.find_button(name) {
                let (cx, cy) = node.center();
                if cx >= left && cx <= right && cy >= top && cy <= bottom {
                    return node;
                }
            }
            self.scroll_content(240.0);
        }
        panic!(
            "滚动内容区后仍找不到可点击按钮“{name}”；现有按钮：{:?}",
            nodes(&self.ctx)
                .into_iter()
                .filter(|n| n.role == Role::Button)
                .map(|n| format!("{}@{:.0},{:.0}", n.name(), n.x, n.y))
                .collect::<Vec<_>>()
        );
    }

    fn click_panel_button_scrolled(&mut self, name: &str) {
        let node = self.ensure_button_visible(name);
        self.click_node(&node);
        self.frame(5);
    }

    fn click_nav(&mut self, label: &str) {
        let (left, top, _right, bottom) = panel_rect(&self.ctx);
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
                    .filter(|n| n.x >= left && n.x <= left + 190.0)
                    .map(|n| format!("{:?}:{}@{:.0},{:.0}", n.role, n.name(), n.x, n.y))
                    .collect::<Vec<_>>()
            )
        });
        self.click_node(&node);
        self.frame(6);
    }

    fn close_settings(&mut self) {
        self.click_button("关闭设置面板");
        self.frame(4);
        assert!(!self.app.settings_overlay.open, "关闭按钮应关闭设置面板");
    }

    fn open_settings_fonts(&mut self) {
        self.app.open_settings_at(SettingsSection::Fonts);
        self.frame(5);
        assert!(self.app.settings_overlay.open);
        assert_eq!(self.app.settings_overlay.section, SettingsSection::Fonts);
    }

    fn wait_detection(&mut self) {
        for _ in 0..500 {
            self.app.poll_font_detection();
            if !self.app.font_detection.is_running() {
                break;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        assert!(
            !self.app.font_detection.is_running(),
            "后台字体探测应在超时内结束"
        );
        self.frame(2);
    }
}

fn detected(
    target: FontTarget,
    family: &str,
    path: &Path,
    face_index: u32,
    strict: bool,
) -> DetectedFont {
    DetectedFont {
        target,
        family: family.to_owned(),
        path: path.to_path_buf(),
        face_index,
        strict,
    }
}

fn report(matches: Vec<DetectedFont>, notes: &[&str]) -> DetectionReport {
    DetectionReport {
        matches,
        notes: notes.iter().map(|note| (*note).to_owned()).collect(),
    }
}

fn strict_five(font: &Path) -> DetectionReport {
    report(
        vec![
            detected(FontTarget::XiaoBiaoSong, "严格小标宋", font, 0, true),
            detected(FontTarget::FangSong, "严格仿宋", font, 0, true),
            detected(FontTarget::HeiTi, "严格黑体", font, 0, true),
            detected(FontTarget::KaiTi, "严格楷体", font, 0, true),
            detected(FontTarget::SongTi, "严格宋体", font, 0, true),
        ],
        &[],
    )
}

// 1（§4.2.1）：启动不触发探测：新建 DnxApp 为 Idle，渲染首页与打开设置常规页都不调用探测。
#[test]
fn startup_does_not_trigger_font_detection() {
    let mut fx = fixture("startup-idle", FontMode::Missing, Start::Home, false);
    assert!(fx.app.font_detection.is_idle(), "新建 DnxApp 初始应为 Idle");
    assert!(fx.app.font_detection.failed_reason().is_none());

    let calls = Arc::new(AtomicUsize::new(0));
    let c2 = calls.clone();
    fx.app.set_font_detector_for_test(move || {
        c2.fetch_add(1, Ordering::SeqCst);
        Ok(DetectionReport::default())
    });
    assert!(fx.app.font_detection.is_idle());
    fx.frame(10);
    assert_eq!(calls.load(Ordering::SeqCst), 0, "启动与首页渲染不得触发探测");
    assert!(fx.app.font_detection.is_idle());

    fx.app.open_settings_at(SettingsSection::General);
    fx.frame(6);
    assert_eq!(calls.load(Ordering::SeqCst), 0, "打开常规子页不得触发探测");
    assert!(fx.app.font_detection.is_idle());
}

// 2（§4.2.2）：首次进入设置 → 字体子页才启动探测；完成后显示严格与替代候选；再次进入用缓存不重复启动。
#[test]
fn first_fonts_visit_starts_detection_shows_strict_and_alternatives_and_caches() {
    let mut fx = fixture("lazy-start", FontMode::Missing, Start::Home, false);
    assert!(fx.app.font_detection.is_idle());
    let calls = Arc::new(AtomicUsize::new(0));
    let c2 = calls.clone();
    let data = report(
        vec![
            detected(FontTarget::XiaoBiaoSong, "严格小标宋", &fx.paths.font_a, 0, true),
            detected(FontTarget::FangSong, "严格仿宋", &fx.paths.font_a, 0, true),
            detected(FontTarget::FangSong, "替代仿宋", &fx.paths.font_b, 0, false),
            detected(FontTarget::HeiTi, "替代黑体", &fx.paths.font_c, 0, false),
        ],
        &["测试说明：个别候选文件无法解析"],
    );
    let data2 = data.clone();
    fx.app.set_font_detector_for_test(move || {
        c2.fetch_add(1, Ordering::SeqCst);
        Ok(data2.clone())
    });
    fx.frame(4);
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    assert!(fx.app.font_detection.is_idle());

    fx.app.open_settings_at(SettingsSection::General);
    fx.frame(5);
    assert_eq!(calls.load(Ordering::SeqCst), 0, "只开常规子页不应启动探测");
    assert!(fx.app.font_detection.is_idle());

    fx.click_nav("字体");
    assert_eq!(calls.load(Ordering::SeqCst), 1, "首次进入字体子页应启动一次探测");
    fx.wait_detection();
    assert!(fx.app.font_detection.report().is_some(), "探测应完成并缓存");
    assert_eq!(fx.app.font_detection.report().unwrap().matches.len(), 4);

    let path_a = fx.paths.font_a.display().to_string();
    let path_b = fx.paths.font_b.display().to_string();
    let path_c = fx.paths.font_c.display().to_string();
    let needles: Vec<String> = vec![
        "本机字体检测".to_owned(),
        format!("严格口径：严格小标宋（{path_a}，face 0）"),
        format!("严格口径：严格仿宋（{path_a}，face 0）"),
        format!("替代（非严格口径）：替代仿宋（{path_b}，face 0）"),
        format!("替代（非严格口径）：替代黑体（{path_c}，face 0）"),
        "未找到严格口径字体".to_owned(),
        "可选，未找到".to_owned(),
        "测试说明：个别候选文件无法解析".to_owned(),
    ];
    for needle in &needles {
        assert!(
            all_text_contains(&fx.ctx, needle),
            "字体页应显示检测结果“{needle}”"
        );
    }

    // 切换到常规再回字体：使用缓存报告，不重复启动。
    fx.click_nav("常规");
    fx.click_nav("字体");
    assert_eq!(calls.load(Ordering::SeqCst), 1, "再次进入字体子页应使用缓存");
    assert!(fx.app.font_detection.report().is_some());
    assert!(all_text_contains(&fx.ctx, "严格口径：严格小标宋"));
    assert_eq!(fx.app.font_detection.report().unwrap().matches.len(), 4);
}

// 3（§4.2.3）：重新探测清缓存并重新探测；运行中显示“正在检测本机字体…”，按钮禁用且不重复触发。
#[test]
fn redetect_clears_cache_and_running_state_disables_button() {
    let mut fx = fixture("redetect", FontMode::Missing, Start::Home, false);
    let (gate_tx, gate_rx) = std::sync::mpsc::channel::<()>();
    let gate_rx = Arc::new(Mutex::new(gate_rx));
    let calls = Arc::new(AtomicUsize::new(0));
    let calls2 = calls.clone();
    let gate2 = gate_rx.clone();
    let first = strict_five(&fx.paths.font_a);
    let second = strict_five(&fx.paths.font_b);
    let first_family = first.matches[0].family.clone();
    let second_family = second.matches[0].family.clone();
    let (r1, r2) = (first.clone(), second.clone());
    fx.app.set_font_detector_for_test(move || {
        let n = calls2.fetch_add(1, Ordering::SeqCst);
        if let Ok(guard) = gate2.lock() {
            let _ = guard.recv_timeout(Duration::from_secs(10));
        }
        Ok(if n == 0 { r1.clone() } else { r2.clone() })
    });

    fx.open_settings_fonts();
    assert_eq!(calls.load(Ordering::SeqCst), 1, "进入字体页应启动探测");
    fx.frame(2);
    assert!(fx.app.font_detection.is_running());
    assert!(all_text_contains(&fx.ctx, "正在检测本机字体…"));
    let redetect = fx.find_button("重新探测").expect("应有“重新探测”按钮");
    assert!(redetect.disabled, "运行中“重新探测”应禁用");

    // 运行中再次点击 / 再次调用启动入口：忽略重复触发。
    let (x, y) = redetect.center();
    click_at(&mut fx.ctx, &mut fx.target, &mut fx.app, x, y);
    fx.frame(2);
    fx.app.start_font_detection();
    fx.frame(2);
    assert_eq!(calls.load(Ordering::SeqCst), 1, "运行中不应重复启动探测");
    assert!(fx.app.font_detection.is_running());

    gate_tx.send(()).unwrap();
    fx.wait_detection();
    assert!(fx.app.font_detection.report().is_some());
    let path_a = fx.paths.font_a.display().to_string();
    let expected_first = format!("严格口径：{first_family}（{path_a}，face 0）");
    assert!(
        all_text_contains(&fx.ctx, &expected_first),
        "完成后应显示首轮严格结果：{expected_first}"
    );

    // 完成后点重新探测：清掉旧报告重新启动。
    fx.click_panel_button_scrolled("重新探测");
    assert_eq!(calls.load(Ordering::SeqCst), 2, "重新探测应重新启动");
    assert!(fx.app.font_detection.is_running(), "第二轮尚未放行时应为运行中");
    assert!(
        !all_text_contains(&fx.ctx, &expected_first),
        "重新探测开始后旧报告应被清掉"
    );
    assert!(all_text_contains(&fx.ctx, "正在检测本机字体…"));
    assert!(fx.find_button("重新探测").unwrap().disabled);

    gate_tx.send(()).unwrap();
    fx.wait_detection();
    let path_b = fx.paths.font_b.display().to_string();
    let expected_second = format!("严格口径：{second_family}（{path_b}，face 0）");
    assert!(
        all_text_contains(&fx.ctx, &expected_second),
        "重新探测完成后应显示新结果：{expected_second}"
    );
    assert!(!all_text_contains(&fx.ctx, &expected_first));
    assert!(!fx.find_button("重新探测").unwrap().disabled);
}

// 4（§4.2.4）：探测完成不自动填入；点“填入检测结果”才填，且不写 fonts.toml。
#[test]
fn detection_does_not_auto_fill_form_until_button_clicked() {
    let mut fx = fixture("no-auto-fill", FontMode::Missing, Start::Home, false);
    let data = report(
        vec![
            detected(FontTarget::XiaoBiaoSong, "严格小标宋", &fx.paths.font_a, 0, true),
            detected(FontTarget::FangSong, "严格仿宋", &fx.paths.font_a, 0, true),
        ],
        &[],
    );
    fx.app.set_font_detection_for_test(Ok(data));
    fx.open_settings_fonts();
    fx.frame(4);
    assert!(all_text_contains(&fx.ctx, "严格口径：严格小标宋"));
    for slot in Slot::ALL {
        assert!(
            fx.app.font_form.path_text(slot).is_empty(),
            "探测完成不应自动填入：槽位 {} 被自动写入 {}",
            slot.label(),
            fx.app.font_form.path_text(slot)
        );
    }
    assert!(!fx.paths.fonts_toml.exists(), "探测与展示不得写 fonts.toml");

    fx.click_panel_button_scrolled("填入检测结果");
    let expected = fx.paths.font_a.to_string_lossy().into_owned();
    assert_eq!(fx.app.font_form.path_text(Slot::XiaoBiaoSong), expected.as_str());
    assert_eq!(fx.app.font_form.path_text(Slot::FangSong), expected.as_str());
    assert!(fx.app.font_form.path_text(Slot::HeiTi).is_empty());
    assert_eq!(
        fx.app.font_form.fill_message.as_deref(),
        Some("已填入 2 个槽位（严格 2、替代 0）；请检查后点“保存”。")
    );
    assert!(!fx.paths.fonts_toml.exists(), "填入只改表单，不得写 fonts.toml");
}

// 5（§4.2.5）：只填空项/不可加载项：已有可用路径不被更严格候选覆盖；无效路径被替换；
// 无严格时填替代并标注；TTC face 索引写入且不丢；无候选槽保持原样。
#[test]
fn fill_only_fills_empty_or_unloadable_slots_and_marks_alternatives() {
    let mut fx = fixture("fill-rules", FontMode::Missing, Start::Home, false);
    let ttc = find_multi_face_font_file();
    let nonexistent_a = fx.paths.dir.join("不存在的仿宋_9f2c.ttf");
    let nonexistent_b = fx.paths.dir.join("不存在的楷体_9f2c.ttf");
    let data = report(
        vec![
            // 小标宋：已有可用路径（font_a），检测到另一严格字体（font_b）也不覆盖。
            detected(FontTarget::XiaoBiaoSong, "更严格小标宋", &fx.paths.font_b, 0, true),
            // 仿宋：当前无效 → 被严格结果替换。
            detected(FontTarget::FangSong, "严格仿宋", &fx.paths.font_b, 0, true),
            // 黑体：当前为空，只有替代候选 → 填入并标注非严格。
            detected(FontTarget::HeiTi, "替代黑体", &fx.paths.font_c, 0, false),
            // 宋体：当前为空，TTC 第 1 个 face。
            detected(FontTarget::SongTi, "宋体集合字体", ttc, 1, true),
        ],
        &["候选表说明：楷体没有可用候选"],
    );
    fx.app.set_font_detection_for_test(Ok(data));
    fx.open_settings_fonts();
    fx.frame(3);

    fx.app
        .font_form
        .set_path_text(Slot::XiaoBiaoSong, fx.paths.font_a.to_string_lossy().into_owned());
    fx.app
        .font_form
        .set_path_text(Slot::FangSong, nonexistent_a.to_string_lossy().into_owned());
    fx.app
        .font_form
        .set_path_text(Slot::KaiTi, nonexistent_b.to_string_lossy().into_owned());
    fx.frame(2);

    fx.click_panel_button_scrolled("填入检测结果");

    // 已有可用路径不覆盖（即使检测到更严格字体）。
    assert_eq!(
        fx.app.font_form.path_text(Slot::XiaoBiaoSong),
        fx.paths.font_a.to_string_lossy().as_ref()
    );
    // 无效路径被严格结果替换。
    assert_eq!(
        fx.app.font_form.path_text(Slot::FangSong),
        fx.paths.font_b.to_string_lossy().as_ref()
    );
    assert_eq!(fx.app.font_form.selected_face(Slot::FangSong), 0);
    // 无严格时填替代并标注。
    assert_eq!(
        fx.app.font_form.path_text(Slot::HeiTi),
        fx.paths.font_c.to_string_lossy().as_ref()
    );
    // 无候选保持原样（不猜、不借用）。
    assert_eq!(
        fx.app.font_form.path_text(Slot::KaiTi),
        nonexistent_b.to_string_lossy().as_ref()
    );
    assert!(fx.app.font_form.path_text(Slot::ExtB).is_empty());
    // TTC face 索引写入并保留，face 列表重新探测。
    assert_eq!(
        fx.app.font_form.path_text(Slot::SongTi),
        ttc.to_string_lossy().as_ref()
    );
    assert_eq!(fx.app.font_form.selected_face(Slot::SongTi), 1);
    assert!(
        fx.app.font_form.face_list(Slot::SongTi).len() > 1,
        "TTC face 列表应重新探测到多个 face"
    );
    assert!(fx.app.font_form.uses_non_strict_font());
    assert_eq!(fx.app.font_form.non_strict_slots(), vec![Slot::HeiTi]);
    assert!(
        fx.app
            .font_form
            .fill_message
            .as_deref()
            .is_some_and(|m| m.contains("当前包含非严格口径字体")),
        "填入含替代槽位时应提示非严格口径：{:?}",
        fx.app.font_form.fill_message
    );
    assert!(
        all_text_contains(&fx.ctx, "当前包含非严格口径字体（替代候选）；可确认后点“保存”，不会被自动拒绝或替换。"),
        "字体页应显示非严格口径提示"
    );
    assert!(all_text_contains(&fx.ctx, "候选表说明：楷体没有可用候选"));
    assert!(!fx.paths.fonts_toml.exists(), "填入只改表单，不得写盘");
}

// 6（§4.2.6）：ExtB 空则填、已有可用 ExtB 不覆盖；无候选的槽位保持原样，不借用其他槽字体。
#[test]
fn fill_handles_extb_and_missing_candidates_without_borrowing() {
    // A：ExtB 为空且有候选 → 填入。
    let mut fx = fixture("extb-empty", FontMode::Missing, Start::Home, false);
    let data = report(
        vec![detected(
            FontTarget::ExtB,
            "扩展 B 测试字体",
            &fx.paths.font_c,
            0,
            true,
        )],
        &[],
    );
    fx.app.set_font_detection_for_test(Ok(data));
    fx.open_settings_fonts();
    fx.frame(3);
    fx.click_panel_button_scrolled("填入检测结果");
    assert_eq!(
        fx.app.font_form.path_text(Slot::ExtB),
        fx.paths.font_c.to_string_lossy().as_ref()
    );
    for slot in [Slot::XiaoBiaoSong, Slot::FangSong, Slot::HeiTi, Slot::KaiTi, Slot::SongTi] {
        assert!(
            fx.app.font_form.path_text(slot).is_empty(),
            "没有候选的槽位 {} 应保持原样（不得借用 ExtB 字体）",
            slot.label()
        );
    }
    assert!(!fx.app.font_form.uses_non_strict_font());

    // B：已有可用 ExtB 不覆盖；空/无效且无候选的槽位保持原样。
    let paths = prepare("extb-keep", FontMode::Missing, false);
    let missing = paths.dir.join("不存在的_小标宋_9f2c.ttf");
    save_font_config(
        &paths.fonts_toml,
        &FontConfig {
            xiao_biao_song: missing.clone(),
            fang_song: paths.font_a.clone(),
            hei_ti: paths.font_a.clone(),
            kai_ti: paths.font_a.clone(),
            song_ti: paths.font_a.clone(),
            ext_b: Some(paths.font_a.clone()),
            face_indices: FontFaceIndices::default(),
        },
    )
    .expect("写混合字体配置");
    let mut fx2 = launch(paths, Start::Home);
    let extb_new = fx2.paths.font_c.clone();
    let data = report(
        vec![detected(FontTarget::ExtB, "另一个扩展 B", &extb_new, 0, true)],
        &[],
    );
    fx2.app.set_font_detection_for_test(Ok(data));
    fx2.open_settings_fonts();
    fx2.frame(3);
    fx2.click_panel_button_scrolled("填入检测结果");
    assert_eq!(
        fx2.app.font_form.path_text(Slot::ExtB),
        fx2.paths.font_a.to_string_lossy().as_ref(),
        "已有可用 ExtB 不应被覆盖"
    );
    assert_eq!(
        fx2.app.font_form.path_text(Slot::XiaoBiaoSong),
        missing.to_string_lossy().as_ref(),
        "无候选的空/无效槽位保持原样"
    );
    assert_eq!(
        fx2.app.font_form.fill_message.as_deref(),
        Some("没有可填入的空缺槽位（已有可用路径不覆盖）。")
    );
}

// 7（§4.2.7）：替代字体保存成功后 FontState 可用、导出通过、font_guide_dismissed 写回 false；
// 使用替代字体时有非严格提示但允许保存，不被自动拒绝。
#[test]
fn saving_with_alternative_font_unblocks_export_and_resets_guide_flag() {
    let mut fx = fixture("save-alt", FontMode::Missing, Start::Writing, true);
    assert!(load_settings(&fx.paths.settings).unwrap().font_guide_dismissed);
    let data = report(
        vec![
            detected(FontTarget::XiaoBiaoSong, "严格小标宋", &fx.paths.font_a, 0, true),
            detected(FontTarget::FangSong, "严格仿宋", &fx.paths.font_a, 0, true),
            detected(FontTarget::HeiTi, "严格黑体", &fx.paths.font_a, 0, true),
            detected(FontTarget::KaiTi, "替代楷体", &fx.paths.font_b, 0, false),
            detected(FontTarget::SongTi, "严格宋体", &fx.paths.font_a, 0, true),
        ],
        &[],
    );
    fx.app.set_font_detection_for_test(Ok(data));
    fx.open_settings_fonts();
    fx.frame(3);
    fx.click_panel_button_scrolled("填入检测结果");
    assert!(fx.app.font_form.uses_non_strict_font());
    assert!(all_text_contains(&fx.ctx, "当前包含非严格口径字体"));
    assert!(!fx.paths.fonts_toml.exists(), "填入本身不得写盘");

    fx.click_panel_button_scrolled("保存");
    fx.frame(6);
    assert!(
        fx.app.font_form.last_ok,
        "替代字体仍应有完整验证并允许保存：{:?}",
        fx.app.font_form.messages
    );
    assert!(
        fx.app.font_form.fill_message.is_none(),
        "保存成功后旧的填入提示应清掉：{:?}",
        fx.app.font_form.fill_message
    );
    assert!(
        !fx.app.font_form.uses_non_strict_font(),
        "保存成功后不应继续提示“确认后再点保存”"
    );
    assert!(fx.app.font_state.is_available(), "保存成功后 FontState 应可用");
    let config = load_font_config(&fx.paths.fonts_toml).expect("应已写出 fonts.toml");
    assert_eq!(config.xiao_biao_song, fx.paths.font_a);
    assert_eq!(config.kai_ti, fx.paths.font_b);
    assert_eq!(config.ext_b, None);
    assert!(
        !load_settings(&fx.paths.settings).unwrap().font_guide_dismissed,
        "成功保存字体后 font_guide_dismissed 应写回 false"
    );
    assert!(!fx.app.font_guide_dismissed());

    fx.close_settings();
    assert!(!all_text_contains(&fx.ctx, "公文字体尚未配置"), "字体可用后横幅消失");
    assert!(fx.find_button("字体未配置").is_none());
    assert!(fx.find_button("字体配置异常").is_none());
    assert!(fx.app.editor_fonts.is_some(), "保存成功后应刷新编辑器字体集");

    // 导出通过（替代字体不因“非严格”被自动拒绝）。
    fx.click_button("导出");
    fx.frame(4);
    assert!(all_text_contains(&fx.ctx, "导出 docx"), "应打开导出对话框");
    let check = fx.app.export_ui.check.clone().expect("打开导出应已校验");
    assert!(!check.font_blocked, "有效替代字体不得被字体阻塞");
    assert!(check.can_export, "有效替代字体应可导出：{check:?}");
    assert!(!fx.find_button("确认导出").unwrap().disabled);
    fx.click_button("确认导出");
    fx.frame(4);
    let out_dir = fx.paths.dir.join("输出");
    std::fs::create_dir_all(&out_dir).unwrap();
    let target = out_dir.join("替代字体导出.docx");
    fx.app.handle_export_save_result(&target);
    fx.frame(6);
    assert!(target.is_file(), "导出应写出 docx");
    assert!(std::fs::metadata(&target).unwrap().len() > 0);
}

// 8（§4.2.8）：引导横幅无字体且未关闭时出现在首页/项目页/写作页；去配置字体打开设置 → 字体且不置关闭标记；
// 稍后写 true 并隐藏，常驻提示保留；重启仍隐藏；横幅非模态不拦截编辑。
#[test]
fn guide_banner_three_screens_dismiss_persists_and_does_not_block_editing() {
    let mut fx = fixture("guide", FontMode::Missing, Start::Home, false);
    fx.app.set_font_detection_for_test(Ok(DetectionReport::default()));
    assert!(all_text_contains(&fx.ctx, "公文字体尚未配置"));
    assert!(all_text_contains(&fx.ctx, GUIDE_DESCRIPTION));
    assert!(fx.find_button("去配置字体").is_some());
    assert!(fx.find_button("稍后").is_some());
    assert!(fx.find_button("字体未配置").is_some(), "顶栏常驻提示仍保留");
    // 横幅位于顶栏下方、内容上方，不遮挡内容。
    let banner = node_by_name(&fx.ctx, "公文字体尚未配置").expect("首页应有引导横幅标题");
    let heading = node_by_name(&fx.ctx, "项目库").expect("首页应有内容标题");
    assert!(banner.y >= 56.0, "横幅不应覆盖顶栏：{banner:?}");
    assert!(
        banner.y + banner.h <= heading.y,
        "横幅应位于内容上方且不遮挡内容：banner={:?} heading={:?}",
        banner,
        heading
    );

    // 去配置字体：打开设置 → 字体，不置关闭标记；关闭设置后横幅仍在。
    fx.click_button("去配置字体");
    fx.frame(5);
    assert!(fx.app.settings_overlay.open, "去配置字体应打开设置面板");
    assert_eq!(fx.app.settings_overlay.section, SettingsSection::Fonts);
    assert!(!fx.app.font_guide_dismissed(), "去配置字体不得置关闭标记");
    assert!(!load_settings(&fx.paths.settings).unwrap().font_guide_dismissed);
    assert_eq!(
        text_node_count(&fx.ctx, "公文字体尚未配置"),
        1,
        "设置面板内不应重复渲染引导横幅（底层仍有一份）"
    );
    fx.close_settings();
    assert!(all_text_contains(&fx.ctx, "公文字体尚未配置"), "关闭设置后横幅仍在");
    assert!(fx.find_button("字体未配置").is_some());

    // 项目页：横幅出现。
    fx.app
        .open_project_from_library(&fx.paths.root)
        .expect("打开项目");
    fx.frame(6);
    assert_eq!(fx.app.screen, Screen::Project);
    assert!(all_text_contains(&fx.ctx, "公文字体尚未配置"), "项目页应显示引导横幅");
    assert!(all_text_contains(&fx.ctx, GUIDE_DESCRIPTION));
    assert!(fx.find_button("去配置字体").is_some());
    assert!(fx.find_button("字体未配置").is_some());

    // 写作页：横幅在主编辑区上方且不拦截编辑。
    fx.app
        .open_document_in_current_project(&fx.paths.doc_id)
        .expect("打开公文");
    fx.frame(6);
    assert_eq!(fx.app.screen, Screen::Writing);
    assert!(all_text_contains(&fx.ctx, "公文字体尚未配置"), "写作页应显示引导横幅");
    assert!(all_text_contains(&fx.ctx, GUIDE_DESCRIPTION));
    fx.click_editor();
    fx.type_text("改");
    fx.frame(2);
    assert!(
        fx.app.editor.as_ref().unwrap().draft.buffer.contains('改'),
        "横幅不是模态、不拦截编辑"
    );

    // 稍后：写 true 并隐藏横幅；常驻提示保留；当前公文与缓冲区不变。
    let buffer_before = fx.app.editor.as_ref().unwrap().draft.buffer.clone();
    fx.click_button("稍后");
    fx.frame(4);
    assert!(fx.app.font_guide_dismissed());
    assert_eq!(
        fx.app.editor.as_ref().unwrap().draft.buffer,
        buffer_before,
        "关闭横幅不改变当前公文与缓冲区"
    );
    assert!(
        !all_text_contains(&fx.ctx, "公文字体尚未配置"),
        "点稍后后横幅应隐藏"
    );
    assert!(fx.find_button("字体未配置").is_some(), "关闭横幅后常驻提示保留");
    let saved = load_settings(&fx.paths.settings).expect("读 ui.toml");
    assert!(saved.font_guide_dismissed, "稍后应把 font_guide_dismissed 写 true");
    let raw = std::fs::read_to_string(&fx.paths.settings).unwrap();
    assert!(raw.contains("font_guide_dismissed = true"), "{raw}");

    // 重启仍隐藏（横幅不出现），常驻提示仍在。
    let mut restarted = DnxApp::new(
        fx.paths.settings.clone(),
        fx.paths.fonts_toml.clone(),
        fx.paths.templates.clone(),
    );
    assert!(restarted.font_guide_dismissed());
    assert!(restarted.font_detection.is_idle(), "重启不自动探测");
    let (mut ctx2, mut target2) = new_context_and_target(restarted.cpui_theme());
    frame_n(&mut ctx2, &mut target2, &mut restarted, 6);
    assert!(!all_text_contains(&ctx2, "公文字体尚未配置"), "重启后横幅仍隐藏");
    assert!(button_node(&ctx2, "字体未配置").is_some(), "重启后常驻提示仍在");
}

// 9（§4.2.9）：成功保存字体后关闭标记重置；之后配置损坏，横幅再次出现；常驻提示始终保留；
// 重新检查字体不单独重置关闭标记。
#[test]
fn success_reset_brings_banner_back_on_next_failure_and_recheck_does_not_reset() {
    let mut fx = fixture("reset-guide", FontMode::Missing, Start::Writing, true);
    assert!(fx.app.font_guide_dismissed());
    assert!(!all_text_contains(&fx.ctx, "公文字体尚未配置"));
    assert!(fx.find_button("字体未配置").is_some());

    let data = strict_five(&fx.paths.font_a);
    fx.app.set_font_detection_for_test(Ok(data));
    fx.open_settings_fonts();
    fx.frame(3);
    fx.click_panel_button_scrolled("填入检测结果");
    fx.click_panel_button_scrolled("保存");
    fx.frame(6);
    assert!(fx.app.font_form.last_ok, "{:?}", fx.app.font_form.messages);
    assert!(fx.app.font_state.is_available());
    assert!(
        !load_settings(&fx.paths.settings).unwrap().font_guide_dismissed,
        "成功保存字体后应把关闭标记重置为 false"
    );
    fx.close_settings();
    assert!(!all_text_contains(&fx.ctx, "公文字体配置异常"));
    assert!(!all_text_contains(&fx.ctx, "公文字体尚未配置"));
    assert!(fx.find_button("字体配置异常").is_none());
    assert!(fx.find_button("字体未配置").is_none());

    // 之后配置损坏：横幅再次出现一次，常驻提示保留。
    std::fs::write(&fx.paths.fonts_toml, "这不是合法的 TOML [[[\n").unwrap();
    fx.app.recheck_fonts_status();
    fx.frame(6);
    assert!(!fx.app.font_state.is_available());
    assert!(!fx.app.font_guide_dismissed(), "重新检查不得重置关闭标记");
    assert!(
        all_text_contains(&fx.ctx, "公文字体配置异常"),
        "字体再次失效后横幅应再次出现"
    );
    let reason = match fx.app.font_state.issue() {
        Some(FontIssue::Invalid(reason)) => reason.clone(),
        other => panic!("配置损坏应为 Invalid：{other:?}"),
    };
    assert!(
        all_text_contains(&fx.ctx, reason.trim_end_matches(['。', '；', ';', '.'])),
        "配置异常横幅应补充原因：{reason}"
    );
    assert!(
        all_text_contains(&fx.ctx, GUIDE_DESCRIPTION),
        "配置异常横幅应有公共说明"
    );
    assert!(fx.find_button("字体配置异常").is_some(), "常驻提示始终保留");

    // 再点稍后关闭；随后重新检查字体不重置关闭标记、横幅保持隐藏、常驻提示仍在。
    fx.click_button("稍后");
    fx.frame(4);
    assert!(fx.app.font_guide_dismissed());
    assert!(load_settings(&fx.paths.settings).unwrap().font_guide_dismissed);
    assert!(!all_text_contains(&fx.ctx, "公文字体配置异常"));
    assert!(fx.find_button("字体配置异常").is_some());
    fx.app.recheck_fonts_status();
    fx.frame(5);
    assert!(!fx.app.font_state.is_available());
    assert!(fx.app.font_guide_dismissed(), "重新检查字体不得单独重置关闭标记");
    assert!(!all_text_contains(&fx.ctx, "公文字体配置异常"), "横幅应保持隐藏");
    assert!(fx.find_button("字体配置异常").is_some(), "常驻提示仍在");
}

// 10（§4.2.10）：ui.toml 合并：改主题、改默认模板、改 last_project 不丢 font_guide_dismissed；
// 字体保存重置也不覆盖其他键。
#[test]
fn ui_toml_merge_preserves_font_guide_dismissed_and_reset_keeps_other_keys() {
    let paths = prepare("ui-toml-merge", FontMode::Valid, false);
    save_settings(
        &paths.settings,
        &AppSettings {
            theme: ThemePreference::Light,
            font_guide_dismissed: true,
            default_template: Some("内部稿".to_owned()),
            last_project: Some(paths.root.to_string_lossy().into_owned()),
        },
    )
    .expect("写带关闭标记的 ui.toml");
    let mut fx = launch(paths, Start::Home);
    fx.app.set_font_detection_for_test(Ok(DetectionReport::default()));

    // 改主题：保留另外三个键。
    fx.app.open_settings_at(SettingsSection::General);
    fx.frame(5);
    fx.click_text("外观主题");
    fx.frame(4);
    let dark = nodes(&fx.ctx)
        .into_iter()
        .find(|n| n.name() == "深色")
        .expect("展开主题下拉后应有“深色”选项");
    fx.click_node(&dark);
    fx.frame(8);
    assert_eq!(fx.app.theme_preference(), ThemePreference::Dark);
    let saved = load_settings(&fx.paths.settings).expect("读 ui.toml");
    assert_eq!(saved.theme, ThemePreference::Dark);
    assert!(saved.font_guide_dismissed, "改主题不得丢 font_guide_dismissed");
    assert_eq!(saved.default_template.as_deref(), Some("内部稿"));
    assert_eq!(
        saved.last_project.as_deref(),
        Some(fx.paths.root.to_string_lossy().as_ref())
    );

    // 改默认模板：保留 font_guide_dismissed、theme 与 last_project。
    dnx_app::export::set_default_template(
        &fx.paths.templates,
        &fx.paths.settings,
        &TemplateChoice::Builtin,
    )
    .expect("改为内置默认模板");
    let saved = load_settings(&fx.paths.settings).expect("读 ui.toml");
    assert_eq!(saved.default_template, None);
    assert_eq!(saved.theme, ThemePreference::Dark);
    assert!(saved.font_guide_dismissed, "改默认模板不得丢 font_guide_dismissed");
    assert_eq!(
        saved.last_project.as_deref(),
        Some(fx.paths.root.to_string_lossy().as_ref())
    );
    fx.app.close_settings();
    fx.frame(3);

    // 改 last_project（打开项目）：保留其余键。
    fx.app
        .open_project_from_library(&fx.paths.root)
        .expect("打开项目");
    fx.frame(5);
    let saved = load_settings(&fx.paths.settings).expect("读 ui.toml");
    assert_eq!(
        saved.last_project.as_deref(),
        Some(fx.paths.root.to_string_lossy().as_ref())
    );
    assert!(saved.font_guide_dismissed, "改 last_project 不得丢 font_guide_dismissed");
    assert_eq!(saved.theme, ThemePreference::Dark);
    assert_eq!(saved.default_template, None);

    // 字体保存重置关闭标记：不覆盖 theme / default_template / last_project。
    fx.app.open_settings_at(SettingsSection::Fonts);
    fx.frame(5);
    fx.click_panel_button_scrolled("保存");
    fx.frame(6);
    assert!(fx.app.font_form.last_ok, "{:?}", fx.app.font_form.messages);
    let saved = load_settings(&fx.paths.settings).expect("读 ui.toml");
    assert!(!saved.font_guide_dismissed, "保存字体应把关闭标记重置为 false");
    assert_eq!(saved.theme, ThemePreference::Dark, "重置不得覆盖 theme");
    assert_eq!(saved.default_template, None, "重置不得覆盖 default_template");
    assert_eq!(
        saved.last_project.as_deref(),
        Some(fx.paths.root.to_string_lossy().as_ref()),
        "重置不得覆盖 last_project"
    );
}

// 11（§4.2.11）：字体有效无横幅；字体异常但已关闭时无横幅、有常驻提示；导出仍按 S5.8 阻塞。
#[test]
fn valid_fonts_have_no_banner_and_dismissed_invalid_fonts_still_block_export() {
    // 字体有效：无横幅、无常驻提示。
    let fx = fixture("valid-no-banner", FontMode::Valid, Start::Writing, false);
    assert!(fx.app.font_state.is_available());
    assert!(fx.app.editor_fonts.is_some());
    assert!(!all_text_contains(&fx.ctx, "公文字体尚未配置"));
    assert!(!all_text_contains(&fx.ctx, "公文字体配置异常"));
    assert!(fx.find_button("字体未配置").is_none());
    assert!(fx.find_button("字体配置异常").is_none());
    assert!(fx.find_button("去配置字体").is_none());
    assert!(fx.find_button("稍后").is_none());

    // 字体异常但已关闭：无横幅、有常驻提示；导出仍阻塞。
    let mut fx = fixture("invalid-dismissed", FontMode::Missing, Start::Writing, true);
    assert!(!fx.app.font_state.is_available());
    assert!(fx.app.font_guide_dismissed());
    assert!(!all_text_contains(&fx.ctx, "公文字体尚未配置"));
    assert!(!all_text_contains(&fx.ctx, GUIDE_DESCRIPTION));
    assert!(fx.find_button("字体未配置").is_some(), "常驻提示不因关闭横幅而消失");

    fx.click_button("导出");
    fx.frame(4);
    assert!(all_text_contains(&fx.ctx, "导出 docx"));
    let check = fx.app.export_ui.check.clone().expect("打开导出应已校验");
    assert!(check.font_blocked, "无字体仍应阻塞导出：{check:?}");
    assert!(!check.can_export);
    assert!(fx.find_button("确认导出").unwrap().disabled);
    assert!(
        all_text_contains(&fx.ctx, "字体未配置或配置异常：缺字检查未启用，已阻止导出"),
        "导出对话框应显示字体阻塞原因"
    );
    fx.click_button("取消");
    fx.frame(4);

    // 重新检查字体：不重置关闭标记，横幅保持隐藏，常驻提示仍在。
    fx.app.recheck_fonts_status();
    fx.frame(5);
    assert!(fx.app.font_guide_dismissed());
    assert!(!all_text_contains(&fx.ctx, "公文字体尚未配置"));
    assert!(fx.find_button("字体未配置").is_some());
}

// 12（§3.2）：探测失败显示原因并保留手动填写路径的完整能力（保存仍可成功）。
#[test]
fn detection_failure_shows_reason_and_manual_form_still_saves() {
    let mut fx = fixture("detect-failed", FontMode::Missing, Start::Home, false);
    fx.app
        .set_font_detection_for_test(Err("字体注册表不可读".to_owned()));
    fx.open_settings_fonts();
    fx.frame(4);
    assert!(
        all_text_contains(&fx.ctx, "本机字体检测不可用：字体注册表不可读"),
        "探测失败应显示原因"
    );
    assert!(fx.find_button("填入检测结果").is_none(), "失败时不应显示填入按钮");
    let redetect = fx.find_button("重新探测").expect("失败后仍可重新探测");
    assert!(!redetect.disabled);
    assert!(
        node_by_name(&fx.ctx, "小标宋字体路径").is_some(),
        "探测失败时手动字体表单仍完整可用"
    );

    // 手动填写五个必填路径仍可保存成功。
    for slot in [
        Slot::XiaoBiaoSong,
        Slot::FangSong,
        Slot::HeiTi,
        Slot::KaiTi,
        Slot::SongTi,
    ] {
        fx.app
            .font_form
            .set_path_text(slot, fx.paths.font_a.to_string_lossy().into_owned());
    }
    fx.click_panel_button_scrolled("保存");
    fx.frame(6);
    assert!(
        fx.app.font_form.last_ok,
        "探测失败不应阻断手动保存：{:?}",
        fx.app.font_form.messages
    );
    assert!(fx.app.font_state.is_available());
    assert!(fx.paths.fonts_toml.exists());
}

// 13（§3.4）：关闭标记写盘失败时内存状态仍生效、横幅隐藏、常驻提示保留，并显示非阻断提示。
#[test]
fn dismiss_write_failure_keeps_memory_state_and_shows_warning() {
    let mut fx = fixture("guide-write-fail", FontMode::Missing, Start::Home, false);
    // 把 ui.toml 换成同名目录，使关闭标记写盘必失败。
    std::fs::remove_file(&fx.paths.settings).unwrap();
    std::fs::create_dir(&fx.paths.settings).unwrap();
    assert!(all_text_contains(&fx.ctx, "公文字体尚未配置"));
    fx.click_button("稍后");
    fx.frame(5);
    assert!(fx.app.font_guide_dismissed(), "写盘失败时内存状态仍生效");
    assert!(
        !all_text_contains(&fx.ctx, "公文字体尚未配置"),
        "关闭后横幅应隐藏"
    );
    assert!(
        fx.find_button("字体未配置").is_some(),
        "写盘失败时常驻提示仍保留"
    );
    assert!(
        all_text_contains(&fx.ctx, "字体引导关闭状态未能保存"),
        "写盘失败应给出非阻断提示"
    );
    assert!(
        fx.app
            .font_guide_warning
            .as_deref()
            .is_some_and(|w| w.contains("字体引导关闭状态未能保存")),
        "应记录写盘失败提示：{:?}",
        fx.app.font_guide_warning
    );
    assert!(
        fx.app.sidebar_state.status_bar.contains("字体引导关闭状态未能保存"),
        "状态栏应镜像非阻断提示：{}",
        fx.app.sidebar_state.status_bar
    );
}

// 补充（真实窗口发现并修复）：后台探测完成后必须主动调用 Waker 请求下一帧，
// 否则空闲时界面停在“正在检测本机字体…”，直到下一次鼠标/键盘事件才刷新。
#[test]
fn detection_completion_wakes_frame_for_redraw() {
    let mut fx = fixture("wake", FontMode::Missing, Start::Home, false);
    let woken = Arc::new(AtomicBool::new(false));
    let flag = woken.clone();
    fx.app
        .set_frame_waker_for_test(cpui::Waker::new(move || flag.store(true, Ordering::SeqCst)));
    let calls = Arc::new(AtomicUsize::new(0));
    let c2 = calls.clone();
    fx.app.set_font_detector_for_test(move || {
        c2.fetch_add(1, Ordering::SeqCst);
        Ok(DetectionReport::default())
    });
    fx.app.start_font_detection();
    let deadline = std::time::Instant::now() + Duration::from_secs(2);
    while !woken.load(Ordering::SeqCst) && std::time::Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(
        woken.load(Ordering::SeqCst),
        "后台探测完成后应调用 Waker 请求重绘"
    );
    assert_eq!(calls.load(Ordering::SeqCst), 1, "探测入口只应调用一次");
    fx.app.poll_font_detection();
    assert!(!fx.app.font_detection.is_running(), "唤醒后下一帧应取到 Done");
}
