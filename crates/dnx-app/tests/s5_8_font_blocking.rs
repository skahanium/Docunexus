//! S5.8 离屏集成测试：字体非阻断与导出拦截。
//!
//! 覆盖：无/坏 fonts.toml 启动进入首页并显示常驻提示、三屏提示入口、
//! 无字体编辑保存提交回滚、设置页保存有效字体后的联动、删除字体文件重检后拦截导出
//! 但编辑与历史仍可用、导出对话框与历史版本另存的阻塞原因与去配置字体、
//! 字体正常时原有导出流程不回退、无字体时模板切换与属性变更仍触发重算。

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::OnceLock;
use std::time::{Duration, SystemTime};

use cpui::accesskit::Role;
use cpui::{Context, FontSet, Offscreen, Theme};
use dnx_app::export::TemplateChoice;
use dnx_app::fonts::FontIssue;
use dnx_app::library::{self, ProjectRegistry};
use dnx_app::project;
use dnx_app::settings::{AppSettings, save_settings};
use dnx_app::ui::font_form::Slot;
use dnx_app::ui::{DnxApp, Screen, SettingsSection};
use dnx_core::Spec;
use dnx_doc::{
    DocMeta, ProjectMeta, load_doc_meta, load_font_config, save_doc_meta, save_project_meta,
};
use dnx_font::{FontConfig, FontFaceIndices, LoadedFont, registered_names};

const W: f32 = 1280.0;
const H: f32 = 800.0;
const PANEL_W: f32 = 860.0;
const PANEL_H: f32 = 690.0;
const PANEL_MARGIN: f32 = 32.0;
const PANEL_PADDING: f32 = 24.0;
const CLEAN_BODY: &str = "# 测试公文\n\n各地区、各部门要认真贯彻执行本通知要求。\n";
const HEADING_SKIP_BODY: &str = "# 标题\n\n### 跳过\n\n正文一段。\n";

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
        let dir = std::env::temp_dir().join(format!("dnx-s5_8-{}-{seq}-{tag}", std::process::id()));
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

fn copy_fixture_font(dir: &Path) -> PathBuf {
    let source = find_cjk_font_file();
    let ext = source
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("ttf");
    let dest = dir.join(format!("fixture-font.{ext}"));
    std::fs::copy(source, &dest).expect("复制夹具字体文件");
    dest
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
    dnx_doc::save_font_config(fonts_toml, &config).expect("写 fonts.toml");
}

#[derive(Clone, Copy)]
enum FontMode {
    Valid,
    Missing,
    Corrupt,
}

#[derive(Clone, Copy)]
enum StartAt {
    Home,
    Writing,
}

fn body_path(root: &Path, doc_id: &str) -> PathBuf {
    root.join("docs").join(doc_id).join("正文.md")
}

fn attr_path(root: &Path, doc_id: &str) -> PathBuf {
    root.join("docs").join(doc_id).join("属性.toml")
}

struct Fixture {
    _dir: TempDir,
    root: PathBuf,
    doc_id: String,
    fonts_toml: PathBuf,
    font_file: Option<PathBuf>,
    app: DnxApp,
    ctx: Context,
    target: Offscreen,
}

fn open_fixture_with(
    tag: &str,
    font_mode: FontMode,
    start: StartAt,
    body: &str,
    register_project: bool,
) -> Fixture {
    let dir = TempDir::new(tag);
    let fonts_toml = dir.join("fonts.toml");
    let font_file = match font_mode {
        FontMode::Valid => {
            let copied = copy_fixture_font(&dir.0);
            write_valid_config(&fonts_toml, &copied);
            Some(copied)
        }
        FontMode::Missing => None,
        FontMode::Corrupt => {
            std::fs::write(&fonts_toml, "这不是合法的 TOML [[[\n").unwrap();
            None
        }
    };
    let settings = dir.join("ui.toml");
    save_settings(&settings, &AppSettings::default()).expect("写初始 ui.toml");
    let templates = dir.join("templates");
    std::fs::create_dir_all(&templates).unwrap();
    std::fs::write(templates.join("内部稿.toml"), "[page]\nmargin_top_mm = 40\n").unwrap();

    let root = dir.join("项目");
    project::create_project(&root, "字体测试项目", &settings).expect("建项目");
    save_project_meta(
        &root.join("project.toml"),
        &ProjectMeta {
            name: Some("字体测试项目".to_owned()),
            title: Some("项目默认标题".to_owned()),
            signature: Some("某某办公室".to_owned()),
            date: Some("2026年12月31日".to_owned()),
            description: None,
            tags: Vec::new(),
        },
    )
    .unwrap();
    let doc_id = project::create_document(&root, "测试公文", SystemTime::now()).expect("建公文");
    std::fs::write(body_path(&root, &doc_id), body).unwrap();
    save_doc_meta(
        &attr_path(&root, &doc_id),
        &DocMeta {
            doc_id: doc_id.clone(),
            title: Some("测试公文".to_owned()),
            signature: None,
            date: None,
        },
    )
    .unwrap();
    let mut registry = ProjectRegistry::default();
    if register_project {
        library::register(&mut registry, &root);
    }
    library::save_registry(&library::registry_path(&settings), &registry).expect("写登记表");

    let mut app = DnxApp::new(settings, fonts_toml.clone(), templates);
    let (mut ctx, mut target) = new_context_and_target(app.cpui_theme());
    match start {
        StartAt::Home => {}
        StartAt::Writing => {
            app.open_project_from_library(&root).expect("打开项目");
            app.open_document_in_current_project(&doc_id).expect("打开公文");
        }
    }
    frame_n(&mut ctx, &mut target, &mut app, 6);
    let expected = match start {
        StartAt::Home => Screen::Home,
        StartAt::Writing => Screen::Writing,
    };
    assert_eq!(app.screen, expected, "夹具应停在预期屏幕");
    if matches!(start, StartAt::Writing) {
        assert!(app.editor.is_some(), "写作页应有编辑会话");
    }
    Fixture {
        _dir: dir,
        root,
        doc_id,
        fonts_toml,
        font_file,
        app,
        ctx,
        target,
    }
}

fn open_fixture(tag: &str, font_mode: FontMode, start: StartAt, body: &str) -> Fixture {
    open_fixture_with(tag, font_mode, start, body, true)
}

impl Fixture {
    fn work_dir(&self) -> &Path {
        &self._dir.0
    }

    fn body_file(&self) -> PathBuf {
        body_path(&self.root, &self.doc_id)
    }

    fn attr_file(&self) -> PathBuf {
        attr_path(&self.root, &self.doc_id)
    }

    fn commits(&self) -> usize {
        self.app.history_snapshot.commits.len()
    }

    fn frame(&mut self, n: usize) {
        frame_n(&mut self.ctx, &mut self.target, &mut self.app, n);
    }

    fn click_at(&mut self, x: f32, y: f32) {
        click_at(&mut self.ctx, &mut self.target, &mut self.app, x, y);
        self.frame(3);
    }

    fn find_button(&self, name: &str) -> Option<NodeView> {
        nodes(&self.ctx)
            .into_iter()
            .find(|node| node.role == Role::Button && node.name() == name)
    }

    fn button_or_panic(&self, name: &str) -> NodeView {
        self.find_button(name).unwrap_or_else(|| {
            let buttons: Vec<String> = nodes(&self.ctx)
                .into_iter()
                .filter(|node| node.role == Role::Button)
                .map(|node| node.name().to_owned())
                .collect();
            panic!("应能找到按钮 {name}；现有按钮：{buttons:?}")
        })
    }

    fn click_button(&mut self, name: &str) {
        let node = self.button_or_panic(name);
        assert!(!node.disabled, "按钮 {name} 不应被禁用");
        let (x, y) = node.center();
        self.click_at(x, y);
    }

    /// 点击最上层（无障碍树靠后）的同名按钮：S5.9 起底层屏幕的首次引导横幅也有
    /// “去配置字体”，需要点击导出对话框 / 历史面板里的同名按钮。
    fn click_last_button(&mut self, name: &str) {
        let node = nodes(&self.ctx)
            .into_iter()
            .rev()
            .find(|node| node.role == Role::Button && node.name() == name)
            .unwrap_or_else(|| panic!("应能找到按钮 {name}"));
        assert!(!node.disabled, "按钮 {name} 不应被禁用");
        let (x, y) = node.center();
        self.click_at(x, y);
    }

    fn click_text_in_x(&mut self, exact: &str, min_x: f32, max_x: f32) {
        let node = nodes(&self.ctx)
            .into_iter()
            .find(|node| node.name() == exact && node.x >= min_x && node.x <= max_x)
            .unwrap_or_else(|| {
                let names: Vec<String> = nodes(&self.ctx)
                    .into_iter()
                    .map(|node| node.name().to_owned())
                    .filter(|name| !name.is_empty())
                    .collect();
                panic!("横向范围 {min_x}..{max_x} 内应能找到 {exact}；现有名字：{names:?}");
            });
        let (x, y) = node.center();
        self.click_at(x, y);
    }

    fn click_editor(&mut self) {
        click_at(&mut self.ctx, &mut self.target, &mut self.app, 600.0, 620.0);
        self.frame(2);
    }

    fn type_text(&mut self, text: &str) {
        self.ctx.input.text.push_str(text);
        self.ctx.frame(&mut self.target, &mut self.app);
        self.ctx.input.text.clear();
        self.frame(2);
    }

    fn wait_save_frame(&mut self) {
        std::thread::sleep(Duration::from_millis(450));
        self.frame(3);
    }

    fn commit_via_ui(&mut self, message: Option<&str>) {
        self.click_button("提交");
        self.frame(4);
        if let Some(message) = message {
            self.type_text(message);
            assert_eq!(self.app.history_ui.commit_message, message);
        }
        self.click_button("确认提交");
        self.frame(6);
    }

    fn open_history_sidebar(&mut self) {
        if !self.app.writing_ui.history_sidebar_open {
            self.click_button("历史");
            self.frame(4);
        }
        assert!(
            self.app.writing_ui.history_sidebar_open,
            "顶栏“历史”应展开右侧历史栏"
        );
        assert!(!self.app.settings_overlay.open);
    }

    fn open_history_panel(&mut self, message: &str) {
        self.open_history_sidebar();
        self.click_text_in_x(message, W - 310.0, W);
        self.frame(4);
        assert!(
            self.app.writing_ui.history_panel_open,
            "点击历史栏提交应打开历史悬浮面板"
        );
    }

    fn open_export_dialog(&mut self) {
        self.click_button("导出");
        self.frame(4);
        assert!(
            all_text_contains(&self.ctx, "导出 docx"),
            "点击导出应打开导出对话框"
        );
    }

    fn gear_node(&self) -> Option<NodeView> {
        nodes(&self.ctx)
            .into_iter()
            .find(|n| n.role == Role::Button && n.name() == "设置" && n.x < 80.0 && n.y > H - 130.0)
    }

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
        assert!(
            !self.app.settings_overlay.open,
            "关闭按钮应关闭设置悬浮面板"
        );
    }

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
            (left + PANEL_W).min(W - PANEL_MARGIN),
            (top + PANEL_H).min(H - PANEL_MARGIN),
        )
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
            "滚动内容区后仍找不到可点击按钮 {name}；现有按钮：{:?}",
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

// 1（§4.2）：无 fonts.toml 启动：进入首页，不出现门禁，不要求填写字体，顶栏显示常驻提示。
#[test]
fn missing_fonts_starts_home_without_gate_and_shows_not_configured_badge() {
    let fx = open_fixture("missing-home", FontMode::Missing, StartAt::Home, CLEAN_BODY);
    assert_eq!(fx.app.screen, Screen::Home, "缺失字体配置仍进入首页");
    assert!(
        matches!(fx.app.font_state.issue(), Some(FontIssue::NotConfigured)),
        "无 fonts.toml 应记录 NotConfigured：{:?}",
        fx.app.font_state.issue()
    );
    assert!(fx.app.font_state.fonts().is_none());
    assert!(!all_text_contains(&fx.ctx, "配置公文字体"), "不再出现字体门禁页");
    assert!(!all_text_contains(&fx.ctx, "保存并继续"), "不再要求先填写字体");
    assert!(node_by_name(&fx.ctx, "小标宋字体路径").is_none(), "首页不应直接展开字体表单");
    assert!(fx.find_button("字体未配置").is_some(), "首页顶栏应显示常驻“字体未配置”提示");
}

// 2（§4.2）：损坏 fonts.toml 启动：进入首页，提示“字体配置异常”；不弹门禁。
#[test]
fn corrupt_fonts_starts_home_with_invalid_badge_without_gate() {
    let mut fx = open_fixture("corrupt-home", FontMode::Corrupt, StartAt::Home, CLEAN_BODY);
    assert_eq!(fx.app.screen, Screen::Home, "损坏字体配置仍进入首页");
    {
        let issue = fx.app.font_state.issue();
        match issue {
            Some(FontIssue::Invalid(message)) => assert!(!message.is_empty(), "异常原因不应为空"),
            other => panic!("坏 fonts.toml 应记录 Invalid：{other:?}"),
        }
    }
    assert!(fx.app.font_state.fonts().is_none());
    assert!(!all_text_contains(&fx.ctx, "配置公文字体"));
    assert!(!all_text_contains(&fx.ctx, "保存并继续"));
    assert!(fx.find_button("字体配置异常").is_some(), "首页顶栏应显示“字体配置异常”提示");

    fx.click_button("字体配置异常");
    fx.frame(5);
    assert!(fx.app.settings_overlay.open);
    assert_eq!(fx.app.settings_overlay.section, SettingsSection::Fonts);
    assert!(all_text_contains(&fx.ctx, "字体验证状态："));
    assert!(!all_text_contains(&fx.ctx, "字体验证状态：通过"));
}

// 3（§4.2）：无字体状态下打开公文：编辑区存在；输入、保存（正文与属性）、提交、回滚全部成功，
// 文件/ref 确实更新；状态栏含“缺字检查未启用”，不含“无校验问题”。
#[test]
fn writing_edit_save_commit_rollback_work_without_fonts_and_status_never_lies() {
    let mut fx = open_fixture("no-font-write", FontMode::Missing, StartAt::Writing, CLEAN_BODY);
    assert!(fx.app.editor.is_some(), "无字体时仍应打开编辑会话");
    assert!(all_text_contains(&fx.ctx, "字体未配置：缺字检查未启用"));
    assert!(!all_text_contains(&fx.ctx, "无校验问题"), "不得谎报无校验问题");

    // 正文输入与自动保存。
    fx.click_editor();
    fx.type_text("补充内容");
    fx.wait_save_frame();
    assert!(
        std::fs::read_to_string(fx.body_file()).unwrap().contains("补充内容"),
        "正文输入后应自动保存到磁盘"
    );

    // 属性修改与保存。
    {
        let session = fx.app.editor.as_mut().unwrap();
        session.doc_meta.title = Some("改后标题".to_owned());
        session.mark_meta_dirty(std::time::Instant::now());
    }
    fx.app.flush().expect("无字体时属性保存应成功");
    fx.frame(3);
    let saved_meta = load_doc_meta(&fx.attr_file()).expect("读回属性.toml");
    assert_eq!(saved_meta.title.as_deref(), Some("改后标题"));
    assert!(std::fs::read_to_string(fx.attr_file()).unwrap().contains("改后标题"));

    // 提交第一版。
    fx.commit_via_ui(Some("第一版"));
    assert_eq!(fx.commits(), 1, "无字体时应能提交");
    assert!(
        fx.app.repo.as_ref().unwrap().head(&fx.doc_id).unwrap().is_some(),
        "提交后应更新 HEAD ref"
    );
    let v1_body = std::fs::read(fx.body_file()).unwrap();

    // 第二版。
    fx.click_editor();
    fx.type_text("第二版改动");
    fx.wait_save_frame();
    fx.commit_via_ui(Some("第二版"));
    assert_eq!(fx.commits(), 2);

    // 留一点未提交改动后回滚到第一版（先确认再覆盖）。
    fx.click_editor();
    fx.type_text("未提交改动");
    fx.wait_save_frame();
    assert_ne!(std::fs::read(fx.body_file()).unwrap(), v1_body);
    fx.open_history_panel("第一版");
    fx.click_button("回滚到此版本");
    fx.frame(4);
    assert!(
        all_text_contains(&fx.ctx, "工作区有未提交的改动"),
        "有未提交改动时应先确认"
    );
    fx.click_button("回滚并覆盖");
    fx.frame(6);
    assert!(!fx.app.writing_ui.history_panel_open, "回滚成功应关闭历史面板");
    assert_eq!(
        std::fs::read(fx.body_file()).unwrap(),
        v1_body,
        "正文应逐字节回到第一版"
    );
    assert!(fx.app.repo.as_ref().unwrap().head(&fx.doc_id).unwrap().is_some());
    assert!(
        fx.app.history_ui.message.as_deref().is_some_and(|m| m.contains("已回滚到")),
        "应显示回滚结果：{:?}",
        fx.app.history_ui.message
    );
    assert!(all_text_contains(&fx.ctx, "字体未配置：缺字检查未启用"));
    assert!(!all_text_contains(&fx.ctx, "无校验问题"));
}

// 4（§4.2）：无字体状态下设置 → 字体页保存一个有效配置：FontState 变为可用，编辑器重算，
// 导出通过；顶栏提示消失。
#[test]
fn saving_valid_fonts_from_settings_page_activates_fonts_recomputes_and_unblocks_export() {
    let font_path = find_cjk_font_file().to_string_lossy().into_owned();
    let mut fx = open_fixture("save-fonts", FontMode::Missing, StartAt::Writing, CLEAN_BODY);
    assert!(fx.app.editor.is_some());

    fx.click_button("字体未配置");
    fx.frame(5);
    assert!(fx.app.settings_overlay.open);
    assert_eq!(fx.app.settings_overlay.section, SettingsSection::Fonts);
    assert!(all_text_contains(&fx.ctx, "字体验证状态：未配置"));

    for slot in [
        Slot::XiaoBiaoSong,
        Slot::FangSong,
        Slot::HeiTi,
        Slot::KaiTi,
        Slot::SongTi,
    ] {
        fx.app.font_form.set_path_text(slot, font_path.clone());
    }
    fx.frame(2);
    let count_before = fx.app.editor.as_ref().unwrap().draft.compute_count;
    fx.click_panel_button_scrolled("保存");
    fx.frame(8);

    assert!(fx.fonts_toml.exists(), "验证通过应写出 fonts.toml");
    assert!(load_font_config(&fx.fonts_toml).is_ok());
    assert!(fx.app.font_state.is_available(), "保存有效字体后状态应变为可用");
    assert!(
        fx.app.font_form.last_ok,
        "表单应记录保存成功：{:?}",
        fx.app.font_form.messages
    );
    assert!(all_text_contains(&fx.ctx, "字体验证状态：通过"), "字体子页应显示通过");

    fx.close_settings_via_button();
    fx.frame(4);
    assert!(!fx.app.settings_overlay.open);
    assert!(fx.find_button("字体未配置").is_none(), "字体可用后顶栏提示应消失");
    assert!(fx.find_button("字体配置异常").is_none());
    assert!(fx.app.editor_fonts.is_some(), "字体可用后编辑区应持有效字体集");
    let count_after = fx.app.editor.as_ref().unwrap().draft.compute_count;
    assert!(
        count_after > count_before,
        "保存有效字体后编辑器应重算：{count_before} -> {count_after}"
    );
    let session = fx.app.editor.as_ref().unwrap();
    assert!(session.draft.diagnostics.is_empty(), "干净公文不应有诊断：{:?}", session.draft.diagnostics);
    assert!(all_text_contains(&fx.ctx, "无校验问题"));
    assert!(!all_text_contains(&fx.ctx, "缺字检查未启用"));

    // 导出恢复：对话框不再有字体阻塞与“去配置字体”，确认导出可用。
    fx.open_export_dialog();
    let check = fx.app.export_ui.check.clone().expect("打开导出应已校验");
    assert!(check.can_export, "字体保存后应可导出：{check:?}");
    assert!(!check.font_blocked);
    assert!(fx.app.export_ui.check_error.is_none());
    assert!(all_text_contains(&fx.ctx, "校验通过，可以导出。"));
    assert!(fx.find_button("去配置字体").is_none(), "字体正常时不应出现去配置字体按钮");
    assert!(!fx.button_or_panic("确认导出").disabled);
    fx.click_button("取消");
    fx.frame(4);
}

// 5（§4.2）：删除字体文件后点“重新检查字体”：状态变为异常，编辑器重算且导出被拒；
// 编辑/保存/提交/回滚仍可用。
#[test]
fn deleting_font_file_then_recheck_marks_invalid_blocks_export_but_editing_and_history_still_work() {
    let mut fx = open_fixture("font-gone", FontMode::Valid, StartAt::Writing, CLEAN_BODY);
    assert!(fx.app.font_state.is_available());
    let font_file = fx.font_file.clone().expect("有效字体夹具应复制字体文件");
    let count_before = fx.app.editor.as_ref().unwrap().draft.compute_count;
    std::fs::remove_file(&font_file).expect("删除夹具字体文件");

    fx.open_settings_via_gear();
    fx.click_nav("字体");
    assert_eq!(fx.app.settings_overlay.section, SettingsSection::Fonts);
    fx.click_panel_button_scrolled("重新检查字体");
    fx.frame(6);
    assert!(!fx.app.font_state.is_available(), "删除字体文件后重检应变为不可用");
    {
        let issue = fx.app.font_state.issue();
        match issue {
            Some(FontIssue::Invalid(message)) => assert!(!message.is_empty()),
            other => panic!("字体文件缺失应记录 Invalid：{other:?}"),
        }
    }
    assert!(all_text_contains(&fx.ctx, "字体验证状态："));
    assert!(!all_text_contains(&fx.ctx, "字体验证状态：通过"));

    fx.close_settings_via_button();
    fx.frame(4);
    assert!(fx.find_button("字体配置异常").is_some(), "写作页顶栏应显示字体配置异常");
    assert!(fx.find_button("字体未配置").is_none());
    assert!(fx.app.editor_fonts.is_none(), "失效后不得继续使用旧字体集");
    let count_after = fx.app.editor.as_ref().unwrap().draft.compute_count;
    assert!(
        count_after > count_before,
        "重新检查后编辑器应重算：{count_before} -> {count_after}"
    );
    assert!(all_text_contains(&fx.ctx, "字体配置异常：缺字检查未启用"));
    assert!(!all_text_contains(&fx.ctx, "无校验问题"));

    // 导出被拒。
    fx.open_export_dialog();
    let check = fx.app.export_ui.check.clone().expect("打开导出应已校验");
    assert!(check.font_blocked, "字体配置异常应阻止导出");
    assert!(!check.can_export);
    assert!(fx.app.export_ui.check_error.is_none());
    assert!(fx.find_button("去配置字体").is_some());
    assert!(fx.button_or_panic("确认导出").disabled, "字体阻塞时确认导出应禁用");
    fx.click_button("取消");
    fx.frame(4);
    assert!(fx.find_button("确认导出").is_none(), "取消应关闭导出对话框");

    // 编辑、保存、提交、回滚仍可用。
    fx.click_editor();
    fx.type_text("仍可编辑");
    fx.wait_save_frame();
    assert!(
        std::fs::read_to_string(fx.body_file()).unwrap().contains("仍可编辑"),
        "字体失效时正文仍可保存"
    );
    {
        let session = fx.app.editor.as_mut().unwrap();
        session.doc_meta.title = Some("异常时改标题".to_owned());
        session.mark_meta_dirty(std::time::Instant::now());
    }
    fx.app.flush().expect("字体失效时属性仍可保存");
    fx.frame(3);
    assert_eq!(
        load_doc_meta(&fx.attr_file()).unwrap().title.as_deref(),
        Some("异常时改标题")
    );

    fx.commit_via_ui(Some("异常版本一"));
    assert_eq!(fx.commits(), 1);
    assert!(fx.app.repo.as_ref().unwrap().head(&fx.doc_id).unwrap().is_some());
    let v1_body = std::fs::read(fx.body_file()).unwrap();

    fx.click_editor();
    fx.type_text("第二版改动");
    fx.wait_save_frame();
    fx.commit_via_ui(Some("异常版本二"));
    assert_eq!(fx.commits(), 2);

    fx.click_editor();
    fx.type_text("未提交改动");
    fx.wait_save_frame();
    fx.open_history_panel("异常版本一");
    fx.click_button("回滚到此版本");
    fx.frame(4);
    fx.click_button("回滚并覆盖");
    fx.frame(6);
    assert!(!fx.app.writing_ui.history_panel_open);
    assert_eq!(std::fs::read(fx.body_file()).unwrap(), v1_body);
    assert!(fx.app.repo.as_ref().unwrap().head(&fx.doc_id).unwrap().is_some());
    assert!(fx.app.history_ui.message.as_deref().is_some_and(|m| m.contains("已回滚到")));
    assert!(all_text_contains(&fx.ctx, "字体配置异常：缺字检查未启用"));
    assert!(!all_text_contains(&fx.ctx, "无校验问题"));
}

// 6（§4.2）：无字体点击导出：导出对话框显示字体阻塞原因与其他错误、“去配置字体”按钮；
// 不弹保存框；点击按钮关闭对话框并打开设置 → 字体；目标文件不存在。
#[test]
fn export_dialog_without_fonts_lists_font_block_and_other_errors_and_opens_font_settings() {
    let mut fx = open_fixture(
        "blocked-export",
        FontMode::Missing,
        StartAt::Writing,
        HEADING_SKIP_BODY,
    );
    fx.open_export_dialog();
    let check = fx.app.export_ui.check.clone().expect("打开导出应已校验（不是 Err）");
    assert!(fx.app.export_ui.check_error.is_none());
    assert!(check.font_blocked, "无 fonts.toml 应标记字体阻塞");
    assert!(!check.can_export);
    assert!(check.error_count >= 1, "标题跳级等非字体错误仍应报出：{check:?}");
    assert!(
        check.views.iter().any(|v| v.message.contains("标题从 # 直接跳到 ###")),
        "应保留标题跳级错误：{:?}",
        check.views
    );
    assert!(
        check.views.iter().any(|v| v.message.contains("字体配置缺失")),
        "应列出字体阻塞原因：{:?}",
        check.views
    );
    for view in &check.views {
        assert!(
            all_text_contains(&fx.ctx, &view.message),
            "导出对话框应一次列出：{}",
            view.message
        );
    }
    assert!(all_text_contains(&fx.ctx, "字体未配置或配置异常：缺字检查未启用，已阻止导出"));
    assert!(all_text_contains(&fx.ctx, "请到设置 → 字体配置"));
    assert!(fx.find_button("去配置字体").is_some(), "应提供去配置字体按钮");
    assert!(fx.button_or_panic("确认导出").disabled, "字体阻塞时确认导出应禁用");
    assert!(fx.app.export_ui.save_default_name.is_none(), "字体阻塞不得弹保存路径对话框");

    fx.click_last_button("去配置字体");
    fx.frame(5);
    assert!(fx.app.settings_overlay.open);
    assert_eq!(fx.app.settings_overlay.section, SettingsSection::Fonts);
    assert!(!all_text_contains(&fx.ctx, "导出 docx"), "导出对话框应已关闭");
    // S5.9：导出对话框自己的“去配置字体”随对话框关闭；底层写作页的首次引导横幅
    // 仍提供同名按钮（加法项，被设置面板遮住）。
    let remaining = nodes(&fx.ctx)
        .into_iter()
        .filter(|node| node.role == Role::Button && node.name() == "去配置字体")
        .count();
    assert_eq!(remaining, 1, "应只剩底层引导横幅的“去配置字体”按钮");
    assert!(fx.find_button("确认导出").is_none());

    // 防御路径：直接回调导出保存也拒绝且不写目标文件。
    fx.app.close_settings();
    fx.frame(3);
    let out_dir = fx.work_dir().join("输出");
    std::fs::create_dir_all(&out_dir).unwrap();
    let target = out_dir.join("不应写出.docx");
    fx.app.handle_export_save_result(&target);
    fx.frame(4);
    assert!(!target.exists(), "字体阻塞时不得写出目标文件");
    assert!(
        fx.app.export_ui.message.as_deref().is_some_and(|m| m.contains("校验未通过")),
        "应提示校验未通过：{:?}",
        fx.app.export_ui.message
    );
    let docx: Vec<String> = std::fs::read_dir(&out_dir)
        .unwrap()
        .filter_map(|e| e.ok())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.ends_with(".docx"))
        .collect();
    assert!(docx.is_empty(), "输出目录不应出现 docx：{docx:?}");
}

// 7（§4.2）：无字体点击历史版本“另存为 docx”：不弹保存框；历史面板显示原因与
// “去配置字体”；点击后打开设置 → 字体。
#[test]
fn history_version_export_without_fonts_is_blocked_with_reason_and_opens_font_settings() {
    let mut fx = open_fixture("blocked-version", FontMode::Missing, StartAt::Writing, CLEAN_BODY);
    fx.click_editor();
    fx.type_text("甲");
    fx.commit_via_ui(Some("v1"));
    assert_eq!(fx.commits(), 1);
    fx.open_history_panel("v1");

    let out_dir = fx.work_dir().join("输出");
    std::fs::create_dir_all(&out_dir).unwrap();
    let target = out_dir.join("不应写出.docx");

    fx.click_button("另存为 docx");
    fx.frame(6);
    assert!(fx.app.writing_ui.history_panel_open, "被拒时历史面板保持打开");
    let message = fx.app.history_ui.message.clone().unwrap_or_default();
    assert!(message.contains("字体配置缺失"), "应显示字体阻塞原因：{message}");
    assert!(
        fx.app.history_ui.export_font_block.as_deref().is_some_and(|r| r.contains("字体配置缺失")),
        "历史面板应记录字体阻塞"
    );
    assert!(fx.app.export_ui.save_default_name.is_none(), "字体阻塞不得弹保存路径对话框");
    assert!(all_text_contains(&fx.ctx, "字体配置不可用，无法另存历史版本。"));
    assert!(fx.find_button("去配置字体").is_some());

    // 没有等待保存对话框：直接回调也不会写出文件。
    fx.app.handle_version_save_result(&target);
    fx.frame(3);
    assert!(!target.exists(), "被拒时不得写出目标文件");
    assert!(fx.app.writing_ui.history_panel_open);

    fx.click_last_button("去配置字体");
    fx.frame(5);
    assert!(!fx.app.writing_ui.history_panel_open, "去配置字体应关闭历史面板");
    assert!(fx.app.writing_ui.history_sidebar_open, "历史栏保留");
    assert!(fx.app.settings_overlay.open);
    assert_eq!(fx.app.settings_overlay.section, SettingsSection::Fonts);
    assert_eq!(fx.app.settings_overlay.return_screen, Screen::Writing);
    assert!(fx.app.history_ui.export_font_block.is_none(), "打开设置后清掉字体阻塞状态");
}

// §3.4 防御检查：弹保存框期间字体配置失效，拿到目标路径后仍拒绝且不写目标文件。
#[test]
fn version_save_defensive_check_blocks_when_fonts_invalidated_during_save_dialog() {
    let mut fx = open_fixture("version-defensive", FontMode::Valid, StartAt::Writing, CLEAN_BODY);
    let repo = fx.app.repo.clone().expect("打开项目后应有版本库句柄");
    let doc_dir = fx.root.join("docs").join(&fx.doc_id);
    repo.commit(&fx.doc_id, &doc_dir, "v1").expect("提交 v1");
    fx.app.refresh_history();
    fx.frame(4);
    assert_eq!(fx.commits(), 1);

    fx.open_history_panel("v1");
    fx.click_button("另存为 docx");
    fx.frame(6);
    assert!(
        fx.app.export_ui.save_default_name.as_deref().is_some_and(|n| n.ends_with(".docx")),
        "字体正常时点击另存应进入保存对话框：{:?}",
        fx.app.export_ui.save_default_name
    );

    std::fs::remove_file(&fx.fonts_toml).expect("删除 fonts.toml");
    let out_dir = fx.work_dir().join("输出");
    std::fs::create_dir_all(&out_dir).unwrap();
    let target = out_dir.join("v1.docx");
    fx.app.handle_version_save_result(&target);
    fx.frame(4);
    assert!(!target.exists(), "防御检查拒绝时不得写出文件");
    assert!(
        fx.app.history_ui.message.as_deref().is_some_and(|m| m.contains("字体配置缺失")),
        "防御拒绝应写明原因：{:?}",
        fx.app.history_ui.message
    );
    assert!(fx.app.history_ui.export_font_block.is_some());
    assert!(fx.app.sidebar_state.status_bar.contains("字体配置不可用，未另存历史版本"));
    assert!(!fx.app.export_ui.missing_items_open);
    assert!(fx.app.writing_ui.history_panel_open, "防御拒绝时历史面板保持打开");
    assert!(all_text_contains(&fx.ctx, "去配置字体"));
    let docx: Vec<String> = std::fs::read_dir(&out_dir)
        .unwrap()
        .filter_map(|e| e.ok())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.ends_with(".docx"))
        .collect();
    assert!(docx.is_empty(), "输出目录不应出现 docx：{docx:?}");
}

// 8（§4.2）：字体正常时导出对话框不出现字体阻塞按钮，原有模板/诊断/写盘流程不回退。
#[test]
fn valid_fonts_export_dialog_has_no_font_block_and_normal_export_still_works() {
    let mut fx = open_fixture("normal-export", FontMode::Valid, StartAt::Writing, CLEAN_BODY);
    assert!(fx.app.font_state.is_available());
    fx.open_export_dialog();
    let check = fx.app.export_ui.check.clone().expect("打开导出应已校验");
    assert!(check.can_export, "{check:?}");
    assert!(!check.font_blocked);
    assert!(check.template_errors.is_empty());
    assert_eq!(check.template, "标准公文");
    assert!(all_text_contains(&fx.ctx, "校验通过，可以导出。"));
    assert!(fx.find_button("去配置字体").is_none());
    assert!(!fx.button_or_panic("确认导出").disabled);

    fx.click_button("取消");
    fx.frame(4);
    assert!(fx.find_button("确认导出").is_none(), "取消应关闭导出对话框");

    fx.open_export_dialog();
    fx.click_button("确认导出");
    fx.frame(4);
    assert!(
        fx.app.export_ui.save_default_name.as_deref().is_some_and(|n| n.ends_with(".docx")),
        "确认导出后应准备保存对话框"
    );
    let out_dir = fx.work_dir().join("输出");
    std::fs::create_dir_all(&out_dir).unwrap();
    let target = out_dir.join("正常导出.docx");
    fx.app.handle_export_save_result(&target);
    fx.frame(6);
    assert!(target.is_file(), "应写出 docx");
    assert!(std::fs::metadata(&target).unwrap().len() > 0);
    let target_text = target.display().to_string();
    assert_eq!(
        fx.app.export_ui.exported_path.as_deref(),
        Some(target_text.as_str())
    );
    assert!(fx.app.export_ui.missing_items_open, "导出成功后应弹待补要素清单");
    assert!(all_text_contains(&fx.ctx, "知道了"));
    assert!(all_text_contains(&fx.ctx, "不写进 docx"));
    assert!(fx.app.sidebar_state.status_bar.contains("已导出"));
}

// 9（§4.2）：常驻提示从首页、项目页、写作页都能打开设置 → 字体。
#[test]
fn font_badge_opens_font_settings_from_home_project_and_writing_screens() {
    let mut fx = open_fixture("badge-three", FontMode::Missing, StartAt::Home, CLEAN_BODY);
    assert_eq!(fx.app.screen, Screen::Home);
    fx.click_button("字体未配置");
    fx.frame(5);
    assert!(fx.app.settings_overlay.open);
    assert_eq!(fx.app.settings_overlay.section, SettingsSection::Fonts);
    assert_eq!(fx.app.settings_overlay.return_screen, Screen::Home);
    fx.close_settings_via_button();

    fx.app.open_project_from_library(&fx.root).expect("打开项目");
    fx.frame(6);
    assert_eq!(fx.app.screen, Screen::Project);
    assert!(fx.find_button("字体未配置").is_some(), "项目页应有常驻字体提示");
    fx.click_button("字体未配置");
    fx.frame(5);
    assert!(fx.app.settings_overlay.open);
    assert_eq!(fx.app.settings_overlay.section, SettingsSection::Fonts);
    assert_eq!(fx.app.settings_overlay.return_screen, Screen::Project);
    fx.close_settings_via_button();

    fx.app.open_document_in_current_project(&fx.doc_id).expect("打开公文");
    fx.frame(6);
    assert_eq!(fx.app.screen, Screen::Writing);
    assert!(fx.find_button("字体未配置").is_some(), "写作页应有常驻字体提示");
    fx.click_button("字体未配置");
    fx.frame(5);
    assert!(fx.app.settings_overlay.open);
    assert_eq!(fx.app.settings_overlay.section, SettingsSection::Fonts);
    assert_eq!(fx.app.settings_overlay.return_screen, Screen::Writing);
    fx.close_settings_via_button();
}

// 9（§4.2）：没有项目/公文时，首页的常驻提示也不消失且能打开设置 → 字体。
#[test]
fn empty_home_without_projects_still_shows_font_badge() {
    let mut fx = open_fixture_with("empty-home", FontMode::Missing, StartAt::Home, CLEAN_BODY, false);
    assert_eq!(fx.app.screen, Screen::Home);
    assert!(all_text_contains(&fx.ctx, "还没有项目"), "空登记表应显示空态");
    assert!(fx.find_button("字体未配置").is_some(), "没有项目时也应显示常驻提示");
    fx.click_button("字体未配置");
    fx.frame(5);
    assert!(fx.app.settings_overlay.open);
    assert_eq!(fx.app.settings_overlay.section, SettingsSection::Fonts);
    assert_eq!(fx.app.settings_overlay.return_screen, Screen::Home);
}

// 10（§4.2）：无字体时编辑器/状态栏仍响应模板切换与属性变更（重算发生，非字体校验保持）。
#[test]
fn template_switch_and_meta_change_without_fonts_recompute_and_keep_non_font_validation() {
    let mut fx = open_fixture(
        "no-font-recompute",
        FontMode::Missing,
        StartAt::Writing,
        HEADING_SKIP_BODY,
    );
    let has_heading_skip = |fx: &Fixture| {
        fx.app
            .editor
            .as_ref()
            .unwrap()
            .draft
            .diagnostics
            .iter()
            .any(|d| d.message.contains("标题从 # 直接跳到 ###"))
    };
    assert!(has_heading_skip(&fx), "初始应有标题跳级错误");
    assert!(all_text_contains(&fx.ctx, "字体未配置：缺字检查未启用 · 错误 1"));
    assert!(!all_text_contains(&fx.ctx, "无校验问题"));

    // 模板切换：回落到标准参数、无字体集，仍强制重算并保留非字体校验。
    let before_switch = fx.app.editor.as_ref().unwrap().draft.compute_count;
    fx.app.current_template = TemplateChoice::Named("内部稿".to_owned());
    fx.app.apply_template_selection();
    fx.frame(3);
    assert_eq!(fx.app.editor_spec, Spec::standard(), "无字体时模板切换仍用标准参数");
    assert!(fx.app.editor_fonts.is_none(), "无字体时不得引入替代字体集");
    assert_eq!(
        fx.app.editor.as_ref().unwrap().draft.spec,
        Spec::standard(),
        "草稿应使用标准参数"
    );
    assert!(
        fx.app.editor.as_ref().unwrap().draft.compute_count > before_switch,
        "模板切换应强制重算"
    );
    assert!(has_heading_skip(&fx), "模板切换后标题跳级错误应保留");
    assert!(all_text_contains(&fx.ctx, "字体未配置：缺字检查未启用"));
    assert!(!all_text_contains(&fx.ctx, "无校验问题"));

    // 属性变更：保存后重新合并生效属性并重算，非字体校验保持。
    let before_meta = fx.app.editor.as_ref().unwrap().draft.compute_count;
    {
        let session = fx.app.editor.as_mut().unwrap();
        session.doc_meta.date = Some("2027年1月1日".to_owned());
        session.mark_meta_dirty(std::time::Instant::now());
    }
    fx.app.flush().expect("无字体时属性变更应可保存");
    fx.frame(3);
    assert!(
        std::fs::read_to_string(fx.attr_file()).unwrap().contains("2027年1月1日"),
        "属性变更应写入属性.toml"
    );
    let session = fx.app.editor.as_ref().unwrap();
    assert_eq!(session.meta.date.as_deref(), Some("2027年1月1日"));
    assert!(
        session.draft.compute_count > before_meta,
        "属性变更后应重算：{before_meta} -> {}",
        session.draft.compute_count
    );
    assert!(has_heading_skip(&fx), "属性变更后标题跳级错误应保留");
    assert_eq!(fx.app.editor_spec, Spec::standard());
    assert!(fx.app.editor_fonts.is_none());
    assert!(all_text_contains(&fx.ctx, "字体未配置：缺字检查未启用"));
    assert!(!all_text_contains(&fx.ctx, "无校验问题"));
}
