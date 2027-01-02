//! S5.6 离屏集成测试：写作页右侧历史栏与历史悬浮面板（差异/全文、回滚、标签、
//! 写锁、清除历史、另存为 docx）、旧抽屉历史标签移除与状态重置。

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime};

use cpui::accesskit::{Role, Toggled};
use cpui::{Context, FontSet, Key, Offscreen, Theme};
use dnx_app::project;
use dnx_app::ui::history_panel::HistoryPanelTab;
use dnx_app::ui::{AppStage, DnxApp, Screen, SettingsSection};
use dnx_doc::{ProjectMeta, save_project_meta};
use dnx_font::{FontConfig, FontFaceIndices, LoadedFont, registered_names};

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
    checked: Option<bool>,
}

impl NodeView {
    fn center(&self) -> (f32, f32) {
        (self.x + self.w / 2.0, self.y + self.h / 2.0)
    }

    fn name(&self) -> &str {
        if self.label.is_empty() {
            &self.value
        } else {
            &self.label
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
                checked: node.toggled().map(|toggled| toggled == Toggled::True),
            })
        })
        .collect()
}

fn names(ctx: &Context) -> Vec<String> {
    nodes(ctx)
        .into_iter()
        .flat_map(|node| [node.label, node.value])
        .filter(|name| !name.is_empty())
        .collect()
}

fn node_by_name(ctx: &Context, name: &str) -> Option<NodeView> {
    nodes(ctx)
        .into_iter()
        .find(|node| node.label == name || node.value == name)
}

fn texts_starting_with(ctx: &Context, prefix: &str) -> Vec<String> {
    nodes(ctx)
        .into_iter()
        .map(|node| node.name().to_owned())
        .filter(|name| name.starts_with(prefix))
        .collect()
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

/// 点击名字匹配的按钮角色节点（避免点到同名文本）。
fn click_button(ctx: &mut Context, target: &mut Offscreen, app: &mut DnxApp, exact: &str) {
    let node = nodes(ctx)
        .into_iter()
        .find(|node| node.role == Role::Button && node.name() == exact)
        .unwrap_or_else(|| {
            let buttons: Vec<String> = nodes(ctx)
                .into_iter()
                .filter(|node| node.role == Role::Button)
                .map(|node| node.name().to_owned())
                .filter(|name| !name.is_empty())
                .collect();
            panic!("可访问性树里应能找到按钮 {exact}；现有按钮：{buttons:?}");
        });
    let (x, y) = node.center();
    click_at(ctx, target, app, x, y);
}

/// 点击名字匹配的第 index 个按钮角色节点（按从上到下排序；标签行的“删除”用）。
fn click_button_nth(
    ctx: &mut Context,
    target: &mut Offscreen,
    app: &mut DnxApp,
    exact: &str,
    index: usize,
) {
    let mut matches: Vec<NodeView> = nodes(ctx)
        .into_iter()
        .filter(|node| node.role == Role::Button && node.name() == exact)
        .collect();
    matches.sort_by(|a, b| a.y.partial_cmp(&b.y).unwrap());
    let node = matches
        .get(index)
        .unwrap_or_else(|| panic!("应能找到第 {index} 个按钮 {exact}；现有数量 {}", matches.len()))
        .clone();
    let (x, y) = node.center();
    click_at(ctx, target, app, x, y);
}

/// 在指定横向范围内的同名节点里点击（区分历史栏与面板左列）。
fn click_text_in_x(
    ctx: &mut Context,
    target: &mut Offscreen,
    app: &mut DnxApp,
    exact: &str,
    min_x: f32,
    max_x: f32,
) {
    let node = nodes(ctx)
        .into_iter()
        .find(|node| node.name() == exact && node.x >= min_x && node.x <= max_x)
        .unwrap_or_else(|| {
            panic!(
                "横向范围 {min_x}..{max_x} 内应能找到 {exact}；现有名字：{:?}",
                names(ctx)
            )
        });
    let (x, y) = node.center();
    click_at(ctx, target, app, x, y);
}

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let seq = SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("dnx-s5_6-{}-{seq}-{tag}", std::process::id()));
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

fn project_defaults() -> ProjectMeta {
    ProjectMeta {
        name: Some("测试项目".to_owned()),
        title: Some("项目默认标题".to_owned()),
        signature: Some("某某办公室".to_owned()),
        date: None,
        description: None,
        tags: Vec::new(),
    }
}

/// 字体测试环境契约：扫描系统与用户字体目录，动态挑覆盖中文且家族名在系统注册显示名里的字体。
fn write_valid_fonts(dir: &TempDir) -> PathBuf {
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

fn attr_path(root: &Path, doc_id: &str) -> PathBuf {
    root.join("docs").join(doc_id).join("属性.toml")
}

struct Fixture {
    dir: TempDir,
    root: PathBuf,
    ids: Vec<String>,
    app: DnxApp,
    ctx: Context,
    target: Offscreen,
    width: f32,
    height: f32,
}

fn open_fixture(tag: &str, docs: &[(&str, &str)]) -> Fixture {
    open_fixture_sized(tag, docs, 1280.0, 800.0)
}

fn open_fixture_sized(tag: &str, docs: &[(&str, &str)], width: f32, height: f32) -> Fixture {
    let dir = TempDir::new(tag);
    let fonts_toml = write_valid_fonts(&dir);
    let settings = dir.join("ui.toml");
    let root = dir.join("项目");
    project::create_project(&root, "测试项目", &settings).expect("建项目");
    save_project_meta(&root.join("project.toml"), &project_defaults()).expect("写项目默认属性");
    let mut ids = Vec::new();
    for (title, body) in docs {
        let id = project::create_document(&root, title, SystemTime::now()).expect("建公文");
        std::fs::write(body_path(&root, &id), body).unwrap();
        ids.push(id);
    }
    let mut app = DnxApp::new(settings, fonts_toml, dir.join("templates"));
    assert_eq!(app.stage, AppStage::Shell);
    let (mut ctx, mut target) = new_context_and_target_sized(app.cpui_theme(), width, height);
    app.open_project_from_library(&root).expect("打开项目");
    let first = ids[0].clone();
    app.open_document_in_current_project(&first).expect("打开第一份公文");
    frame_n(&mut ctx, &mut target, &mut app, 6);
    assert_eq!(app.screen, Screen::Writing, "打开公文后应进入写作页");
    Fixture {
        dir,
        root,
        ids,
        app,
        ctx,
        target,
        width,
        height,
    }
}

impl Fixture {
    fn id(&self, index: usize) -> String {
        self.ids[index].clone()
    }

    fn buffer(&self) -> String {
        self.app.editor.as_ref().expect("编辑会话").draft.buffer.clone()
    }

    fn body_file(&self, index: usize) -> PathBuf {
        body_path(&self.root, &self.ids[index])
    }

    fn attr_file(&self, index: usize) -> PathBuf {
        attr_path(&self.root, &self.ids[index])
    }

    fn lock_file(&self) -> PathBuf {
        self.root.join(".dnx").join("lock")
    }

    fn commits(&self) -> usize {
        self.app.history_snapshot.commits.len()
    }

    fn button(&self, name: &str) -> Option<NodeView> {
        nodes(&self.ctx)
            .into_iter()
            .find(|node| node.role == Role::Button && node.name() == name)
    }

    fn button_or_panic(&self, name: &str) -> NodeView {
        self.button(name).unwrap_or_else(|| {
            let buttons: Vec<String> = nodes(&self.ctx)
                .into_iter()
                .filter(|node| node.role == Role::Button)
                .map(|node| node.name().to_owned())
                .filter(|name| !name.is_empty())
                .collect();
            panic!("应能找到按钮 {name}；现有按钮：{buttons:?}")
        })
    }

    fn click_button(&mut self, name: &str) {
        click_button(&mut self.ctx, &mut self.target, &mut self.app, name);
    }

    fn click_button_nth(&mut self, name: &str, index: usize) {
        click_button_nth(&mut self.ctx, &mut self.target, &mut self.app, name, index);
    }

    fn click_topbar(&mut self, name: &str) {
        let node = nodes(&self.ctx)
            .into_iter()
            .find(|node| node.name() == name && node.x >= 64.0 && node.y < 48.0)
            .unwrap_or_else(|| {
                panic!("写作顶栏应有按钮 {name}；现有名字：{:?}", names(&self.ctx))
            });
        let (x, y) = node.center();
        click_at(&mut self.ctx, &mut self.target, &mut self.app, x, y);
        frame_n(&mut self.ctx, &mut self.target, &mut self.app, 4);
    }

    fn click_narrow(&mut self, name: &str) {
        let node = nodes(&self.ctx)
            .into_iter()
            .find(|node| node.name() == name && node.x < 64.0)
            .unwrap_or_else(|| {
                panic!("窄图标栏应有按钮 {name}；现有名字：{:?}", names(&self.ctx))
            });
        let (x, y) = node.center();
        click_at(&mut self.ctx, &mut self.target, &mut self.app, x, y);
        frame_n(&mut self.ctx, &mut self.target, &mut self.app, 4);
    }

    fn click_editor(&mut self) {
        click_at(&mut self.ctx, &mut self.target, &mut self.app, 600.0, 620.0);
        frame_n(&mut self.ctx, &mut self.target, &mut self.app, 2);
    }

    fn type_text(&mut self, text: &str) {
        self.ctx.input.text.push_str(text);
        self.ctx.frame(&mut self.target, &mut self.app);
        self.ctx.input.text.clear();
        frame_n(&mut self.ctx, &mut self.target, &mut self.app, 2);
    }

    fn press_key(&mut self, key: Key) {
        self.ctx.input.keys.push(key);
        self.ctx.frame(&mut self.target, &mut self.app);
        self.ctx.input.keys.clear();
        frame_n(&mut self.ctx, &mut self.target, &mut self.app, 2);
    }

    fn commit_via_ui(&mut self, message: Option<&str>) {
        click_button(&mut self.ctx, &mut self.target, &mut self.app, "提交");
        frame_n(&mut self.ctx, &mut self.target, &mut self.app, 4);
        if let Some(message) = message {
            self.type_text(message);
            assert_eq!(self.app.history_ui.commit_message, message);
        }
        click_button(&mut self.ctx, &mut self.target, &mut self.app, "确认提交");
        frame_n(&mut self.ctx, &mut self.target, &mut self.app, 6);
    }

    fn wait_save(&mut self) {
        std::thread::sleep(Duration::from_millis(450));
        frame_n(&mut self.ctx, &mut self.target, &mut self.app, 3);
    }

    fn open_sidebar(&mut self) {
        if !self.app.writing_ui.history_sidebar_open {
            self.click_topbar("历史");
        }
        assert!(
            self.app.writing_ui.history_sidebar_open,
            "顶栏“历史”应展开右侧历史栏"
        );
        assert!(
            !self.app.settings_overlay.open,
            "顶栏“历史”不应打开设置悬浮面板"
        );
    }

    /// 在右侧历史栏点击一条提交（只命中历史栏区域），打开历史悬浮面板。
    fn open_panel(&mut self, message: &str) {
        self.open_sidebar();
        click_text_in_x(
            &mut self.ctx,
            &mut self.target,
            &mut self.app,
            message,
            self.width - 310.0,
            self.width,
        );
        frame_n(&mut self.ctx, &mut self.target, &mut self.app, 4);
        assert!(
            self.app.writing_ui.history_panel_open,
            "点击历史栏提交应打开历史悬浮面板"
        );
    }

    /// 在历史面板左列点击一条提交。
    fn click_panel_message(&mut self, message: &str) {
        let panel_left = (self.width - 860.0) / 2.0;
        click_text_in_x(
            &mut self.ctx,
            &mut self.target,
            &mut self.app,
            message,
            panel_left - 5.0,
            panel_left + 250.0,
        );
        frame_n(&mut self.ctx, &mut self.target, &mut self.app, 4);
    }

    fn tag_input(&mut self) {
        let input = node_by_name(&self.ctx, "标签名").expect("应能找到标签名输入框");
        let (x, y) = input.center();
        click_at(&mut self.ctx, &mut self.target, &mut self.app, x, y);
        frame_n(&mut self.ctx, &mut self.target, &mut self.app, 2);
    }
}

fn edit_buffer(fx: &mut Fixture, body: &str) {
    let session = fx.app.editor.as_mut().expect("编辑会话");
    session.draft.buffer = body.to_owned();
    session.draft.touch();
    session.mark_dirty(Instant::now());
}

// 1（§4.5、§4.12）：默认历史栏收起、面板关闭；顶栏“历史”开关历史栏且不打开设置面板；
// 设置面板没有旧“历史”抽屉标签。
#[test]
fn sidebar_defaults_closed_and_topbar_history_toggles_without_legacy_drawer() {
    let mut fx = open_fixture("defaults", &[("甲公文", "甲正文\n"), ("乙公文", "乙正文\n")]);
    assert!(!fx.app.writing_ui.history_sidebar_open, "进入公文时历史栏默认收起");
    assert!(!fx.app.writing_ui.history_panel_open, "进入公文时历史面板关闭");
    assert_eq!(fx.app.writing_ui.history_panel_tab, HistoryPanelTab::Diff);
    assert!(fx.app.writing_ui.full_text.is_none() && fx.app.writing_ui.full_text_error.is_none());
    assert!(!fx.app.settings_overlay.open, "进入公文时设置悬浮面板关闭");

    // 顶栏“历史”展开历史栏；宽约 300、贴右，不打开旧抽屉。
    fx.click_topbar("历史");
    assert!(fx.app.writing_ui.history_sidebar_open);
    assert!(!fx.app.writing_ui.history_panel_open);
    assert!(!fx.app.settings_overlay.open);
    let collapse = fx.button_or_panic("收起历史栏");
    assert!(
        collapse.x >= fx.width - 300.0 && collapse.x + collapse.w <= fx.width,
        "历史栏应贴右且约 300 宽：{collapse:?}"
    );
    assert!(
        nodes(&fx.ctx)
            .into_iter()
            .any(|node| node.name() == "提交总数：0" && node.x >= fx.width - 300.0),
        "历史栏应显示当前公文提交总数"
    );

    // 再点顶栏“历史”收起。
    fx.click_topbar("历史");
    assert!(!fx.app.writing_ui.history_sidebar_open, "顶栏“历史”为开关，再点收起");

    // 窄栏齿轮打开设置悬浮面板（默认常规子页）：旧设置抽屉与历史标签不应以任何形式出现。
    fx.click_narrow("设置");
    assert!(fx.app.settings_overlay.open, "齿轮应打开设置悬浮面板");
    assert_eq!(fx.app.settings_overlay.section, SettingsSection::General);
    assert!(
        all_text_contains(&fx.ctx, "外观主题"),
        "设置面板常规子页应有设置内容"
    );
    let history_nodes: Vec<NodeView> = nodes(&fx.ctx)
        .into_iter()
        .filter(|node| node.name() == "历史")
        .collect();
    assert_eq!(
        history_nodes.len(),
        1,
        "设置面板不再有旧历史标签，只剩写作顶栏“历史”按钮：{history_nodes:?}"
    );
    assert!(history_nodes[0].y < 48.0 && history_nodes[0].x >= 64.0);

    // 面板打开时遮罩覆盖主界面：点顶栏“历史”不穿透，只关闭设置面板且不展开历史栏。
    fx.click_topbar("历史");
    assert!(
        !fx.app.writing_ui.history_sidebar_open,
        "遮罩阻止顶栏历史点击"
    );
    assert!(!fx.app.settings_overlay.open, "点击遮罩关闭设置面板");

    // 再开设置面板，按 Esc 关闭设置面板；关闭后历史栏状态仍保持原样。
    fx.click_narrow("设置");
    assert!(fx.app.settings_overlay.open);
    fx.press_key(Key::Escape);
    assert!(!fx.app.settings_overlay.open, "Esc 应关闭设置面板");
    assert!(!fx.app.writing_ui.history_sidebar_open);
}

// 2（§4.6）：历史栏只显示当前公文的提交列表（新的在前、空说明占位、标签）；
// 不出现其他公文历史、属性/设置内容与操作入口。
#[test]
fn sidebar_lists_only_current_doc_commits_and_hides_other_entries() {
    let mut fx = open_fixture(
        "lists",
        &[("甲公文", "甲正文\n"), ("乙公文", "乙正文\n"), ("丙公文", "丙正文\n")],
    );
    fx.click_editor();
    fx.type_text("甲");
    fx.commit_via_ui(None);
    fx.click_editor();
    fx.type_text("乙");
    fx.commit_via_ui(Some("第二版"));
    fx.click_editor();
    fx.type_text("丙");
    fx.commit_via_ui(Some("第三版"));
    assert_eq!(fx.commits(), 3);

    // 在面板里给最新提交打标签，然后关闭面板回到历史栏。
    fx.open_panel("第三版");
    fx.tag_input();
    fx.type_text("v1.0");
    fx.click_button("打标签");
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 6);
    let tags = fx.app.history_snapshot.tags.clone();
    assert_eq!(tags.len(), 1, "应创建一个标签：{tags:?}");
    assert_eq!(tags[0].name, "v1.0");
    assert!(all_text_contains(&fx.ctx, "已创建标签 v1.0"));
    fx.click_button("关闭历史面板");
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 4);
    assert!(fx.app.writing_ui.history_sidebar_open && !fx.app.writing_ui.history_panel_open);

    // 丙公文提交另一条历史：切到它提交。
    fx.app.open_document_in_current_project(&fx.id(2)).expect("切到丙公文");
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 6);
    assert!(
        !fx.app.writing_ui.history_sidebar_open && !fx.app.writing_ui.history_panel_open,
        "切换公文后历史栏收起、面板关闭"
    );
    fx.click_editor();
    fx.type_text("丁");
    fx.commit_via_ui(Some("丙提交"));
    assert_eq!(fx.commits(), 1);

    // 乙公文没有提交：显示“还没有提交过”，不混入别家历史。
    fx.app.open_document_in_current_project(&fx.id(1)).expect("切到乙公文");
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 6);
    fx.open_sidebar();
    assert!(all_text_contains(&fx.ctx, "提交总数：0"));
    assert!(all_text_contains(&fx.ctx, "还没有提交过"));
    assert!(!all_text_contains(&fx.ctx, "第三版"));
    assert!(!all_text_contains(&fx.ctx, "丙提交"));

    // 回到甲公文：显示 3 条提交（新的在前）、空说明占位与标签；无别家历史。
    fx.app.open_document_in_current_project(&fx.id(0)).expect("切回甲公文");
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 6);
    assert!(!fx.app.writing_ui.history_sidebar_open, "切回甲公文历史栏仍默认收起");
    fx.open_sidebar();
    assert!(all_text_contains(&fx.ctx, "提交总数：3"));
    assert!(all_text_contains(&fx.ctx, "第三版"));
    assert!(all_text_contains(&fx.ctx, "第二版"));
    assert!(all_text_contains(&fx.ctx, "未填写说明"), "空说明显示占位");
    assert!(all_text_contains(&fx.ctx, "v1.0"), "历史栏提交行应显示标签");
    assert!(!all_text_contains(&fx.ctx, "丙提交"), "不应出现其他公文的历史");
    assert!(fx.app.history_ui.diff.is_none() && fx.app.history_ui.selected.is_none());

    // 新 → 旧顺序：第三版在上、第二版居中、未填写说明最下。
    let sidebar_y = |fx: &Fixture, text: &str| -> f32 {
        nodes(&fx.ctx)
            .into_iter()
            .find(|node| node.name() == text && node.x >= fx.width - 300.0)
            .unwrap_or_else(|| panic!("历史栏应显示 {text}；现有名字：{:?}", names(&fx.ctx)))
            .y
    };
    let y3 = sidebar_y(&fx, "第三版");
    let y2 = sidebar_y(&fx, "第二版");
    let y1 = sidebar_y(&fx, "未填写说明");
    assert!(y3 < y2 && y2 < y1, "提交列表应新的在前：{y3} {y2} {y1}");

    // 历史栏只读：没有属性/设置/模板内容，也没有差异/回滚/清除历史/另存入口。
    for forbidden in ["在本文档中指定", "文档属性", "外观主题", "保存模板"] {
        assert!(!all_text_contains(&fx.ctx, forbidden), "历史栏不应出现 {forbidden}");
    }
    for forbidden_button in ["清除历史…", "回滚到此版本", "另存为 docx", "差异", "全文"] {
        assert!(
            fx.button(forbidden_button).is_none(),
            "历史栏不应提供按钮 {forbidden_button}"
        );
    }
}

// 3（§4.7）：点击提交打开面板默认差异（前缀/底色/属性变化）；切全文显示历史正文；
// 切换提交后差异与全文都更新，并重置全文缓存；面板约 860×600。
#[test]
fn panel_shows_diff_and_full_text_and_switching_commits_updates_both() {
    let mut fx = open_fixture("diff-full", &[("甲公文", "第一行\n第二行\n")]);
    let v1_body = "第一行\n第二行\n甲\n".to_owned();
    edit_buffer(&mut fx, &v1_body);
    fx.wait_save();
    fx.commit_via_ui(Some("第一版"));
    assert_eq!(fx.commits(), 1);
    assert_eq!(std::fs::read_to_string(fx.body_file(0)).unwrap(), v1_body);

    let v2_body = "第一行\n第二行改\n第三行\n".to_owned();
    edit_buffer(&mut fx, &v2_body);
    {
        let session = fx.app.editor.as_mut().unwrap();
        session.doc_meta.signature = Some(String::new());
        session.mark_meta_dirty(Instant::now());
    }
    fx.wait_save();
    fx.commit_via_ui(Some("第二版"));
    assert_eq!(fx.commits(), 2);
    let newest = fx.app.history_snapshot.commits[0].id;
    let older = fx.app.history_snapshot.commits[1].id;

    fx.open_panel("第二版");
    assert_eq!(fx.app.history_ui.selected, Some(newest));
    assert_eq!(fx.app.writing_ui.history_panel_tab, HistoryPanelTab::Diff, "默认差异页");
    assert!(fx.app.history_ui.diff.is_some() && fx.app.history_ui.diff_error.is_none());
    assert!(
        fx.app.writing_ui.full_text.is_none() && fx.app.writing_ui.full_text_error.is_none(),
        "差异页不读取历史正文"
    );
    let inserted = texts_starting_with(&fx.ctx, "+ ");
    let deleted = texts_starting_with(&fx.ctx, "- ");
    assert!(
        inserted.iter().any(|line| line.contains("第二行改")),
        "应显示新增行前缀：{inserted:?}"
    );
    assert!(
        inserted.iter().any(|line| line.contains("第三行")),
        "应显示新增行前缀：{inserted:?}"
    );
    assert!(
        deleted.iter().any(|line| line.contains("第二行")),
        "应显示删除行前缀：{deleted:?}"
    );
    assert!(
        all_text_contains(&fx.ctx, "署名：缺键 → 显式空串"),
        "属性变化应区分缺键与显式空串"
    );

    // 面板几何：约 860×600 居中（1280×800 → 左 210、右 1070、上 124、下 724）。
    let close = fx.button_or_panic("关闭历史面板");
    assert!(
        close.x >= 1000.0 && close.x + close.w <= 1075.0 && close.y >= 110.0 && close.y <= 180.0,
        "关闭按钮应在面板右上角：{close:?}"
    );
    let diff_btn = fx.button_or_panic("差异");
    assert!(diff_btn.x >= 465.0 && diff_btn.x <= 495.0, "差异页按钮应在右列起点：{diff_btn:?}");
    let clear = fx.button_or_panic("清除历史…");
    assert!(
        clear.x >= 470.0 && clear.x + clear.w <= 1060.0 && clear.y >= 600.0 && clear.y + clear.h <= 726.0,
        "清除历史按钮应在面板底部：{clear:?}"
    );
    let doc_id_nodes: Vec<NodeView> = nodes(&fx.ctx)
        .into_iter()
        .filter(|node| node.value.starts_with("doc-id：") && node.x >= 205.0 && node.x <= 260.0)
        .collect();
    assert_eq!(doc_id_nodes.len(), 1, "面板左列应显示 doc-id：{doc_id_nodes:?}");

    // 切到全文：只读显示该提交历史正文 markdown 原文，不显示差异行。
    fx.click_button("全文");
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 4);
    assert_eq!(fx.app.writing_ui.history_panel_tab, HistoryPanelTab::Full);
    assert_eq!(
        fx.app.writing_ui.full_text.as_deref(),
        Some(v2_body.as_str()),
        "全文应是选中提交的历史正文原文"
    );
    assert!(fx.app.writing_ui.full_text_error.is_none());
    assert!(!all_text_contains(&fx.ctx, "正在读取全文…"));
    assert!(
        texts_starting_with(&fx.ctx, "+ ").is_empty(),
        "全文页不应再渲染差异行"
    );
    assert!(
        nodes(&fx.ctx)
            .iter()
            .any(|node| node.value.contains("第二行改") && node.value.contains("第三行")),
        "面板内应显示历史正文原文"
    );

    // 在全文页切换提交：重载 diff、重置并加载新提交全文。
    fx.click_panel_message("第一版");
    assert_eq!(fx.app.history_ui.selected, Some(older));
    assert_eq!(fx.app.writing_ui.history_panel_tab, HistoryPanelTab::Full);
    assert_eq!(
        fx.app.writing_ui.full_text.as_deref(),
        Some(v1_body.as_str()),
        "切换提交后全文应更新为该提交正文"
    );
    assert!(fx.app.writing_ui.full_text_error.is_none());
    assert!(
        fx.app.history_ui.diff.is_some(),
        "切换提交后差异缓存应重载（即使当前在全文页）"
    );
    assert!(
        nodes(&fx.ctx)
            .iter()
            .any(|node| node.value.contains("第二行") && node.value.contains("甲")),
        "面板内应显示第一版历史正文"
    );

    // 切回差异：首个提交全部算新增。
    fx.click_button("差异");
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 4);
    assert_eq!(fx.app.writing_ui.history_panel_tab, HistoryPanelTab::Diff);
    let first_commit_lines = texts_starting_with(&fx.ctx, "+ ");
    assert!(
        first_commit_lines.iter().any(|line| line == "+ 第一行"),
        "首个提交的行应全部算新增：{first_commit_lines:?}"
    );

    // 在差异页切换提交：重置全文缓存、重载 diff。
    fx.click_panel_message("第二版");
    assert_eq!(fx.app.history_ui.selected, Some(newest));
    assert_eq!(fx.app.writing_ui.history_panel_tab, HistoryPanelTab::Diff);
    assert!(
        fx.app.writing_ui.full_text.is_none() && fx.app.writing_ui.full_text_error.is_none(),
        "切换提交应重置全文缓存"
    );
    let lines = texts_starting_with(&fx.ctx, "+ ");
    assert!(
        lines.iter().any(|line| line.contains("第二行改")),
        "切换提交后差异应更新：{lines:?}"
    );
}

// 4（§4.8）：全文读取失败时面板显示原因，不崩溃；差异页仍可切回并使用缓存。
#[test]
fn full_text_read_failure_shows_reason_and_diff_stays_usable() {
    let mut fx = open_fixture("full-fail", &[("甲公文", "原始正文\n")]);
    fx.click_editor();
    fx.type_text("甲");
    fx.commit_via_ui(Some("首版"));
    assert_eq!(fx.commits(), 1);
    let blob = fx.app.history_snapshot.commits[0].commit.blob;

    fx.open_panel("首版");
    assert!(fx.app.history_ui.diff.is_some() && fx.app.history_ui.diff_error.is_none());
    assert!(
        texts_starting_with(&fx.ctx, "+ ").iter().any(|line| line.contains("原始正文")),
        "差异页应可正常显示"
    );

    // 篡改正文对象文件（内容与 ID 哈希不符）。
    let hex = blob.to_hex();
    let blob_path = fx
        .root
        .join(".dnx")
        .join("objects")
        .join("blob")
        .join(&hex[..2])
        .join(&hex[2..]);
    std::fs::write(&blob_path, b"tampered bytes").unwrap();

    fx.click_button("全文");
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 4);
    let err = fx
        .app
        .writing_ui
        .full_text_error
        .clone()
        .expect("全文读取应失败并记录原因");
    assert!(fx.app.writing_ui.full_text.is_none());
    assert_eq!(fx.app.writing_ui.history_panel_tab, HistoryPanelTab::Full);
    assert!(err.contains("已损坏"), "库层原因应原样保留：{err}");
    assert!(all_text_contains(&fx.ctx, "读取历史全文失败："));
    assert!(all_text_contains(&fx.ctx, &err), "面板应显示库层错误原因");
    assert!(!all_text_contains(&fx.ctx, "正在读取全文…"));
    assert!(fx.app.writing_ui.history_panel_open, "全文失败不关闭面板");

    // 切回差异：使用已缓存的 diff，不重新读损坏对象。
    fx.click_button("差异");
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 4);
    assert_eq!(fx.app.writing_ui.history_panel_tab, HistoryPanelTab::Diff);
    assert!(fx.app.history_ui.diff.is_some() && fx.app.history_ui.diff_error.is_none());
    assert!(
        texts_starting_with(&fx.ctx, "+ ").iter().any(|line| line.contains("原始正文")),
        "差异页仍应可切换并显示缓存内容"
    );
    assert!(fx.app.writing_ui.history_panel_open);
}

// 5（§4.5、§4.6）：面板关闭路径（X / Esc / 遮罩）只关面板不关历史栏；
// 顶栏“历史”在面板打开时再次点击同时收起历史栏与面板。
#[test]
fn panel_close_paths_keep_sidebar_and_topbar_collapse_closes_panel() {
    let mut fx = open_fixture("close-paths", &[("甲公文", "正文\n")]);
    fx.click_editor();
    fx.type_text("甲");
    fx.commit_via_ui(Some("首版"));

    // X 关闭。
    fx.open_panel("首版");
    fx.click_button("关闭历史面板");
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 4);
    assert!(!fx.app.writing_ui.history_panel_open, "点 X 应关闭历史面板");
    assert!(fx.app.writing_ui.history_sidebar_open, "关闭面板不关闭历史栏");

    // Esc 关闭：全文页也回到默认差异。
    fx.open_panel("首版");
    fx.click_button("全文");
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 4);
    assert_eq!(fx.app.writing_ui.history_panel_tab, HistoryPanelTab::Full);
    fx.press_key(Key::Escape);
    assert!(!fx.app.writing_ui.history_panel_open, "Esc 应关闭历史面板");
    assert!(fx.app.writing_ui.history_sidebar_open, "Esc 关闭面板不关闭历史栏");
    assert_eq!(fx.app.writing_ui.history_panel_tab, HistoryPanelTab::Diff);

    // 点遮罩（面板左侧空白）关闭。
    fx.open_panel("首版");
    click_at(&mut fx.ctx, &mut fx.target, &mut fx.app, 100.0, 400.0);
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 4);
    assert!(!fx.app.writing_ui.history_panel_open, "点遮罩应关闭历史面板");
    assert!(fx.app.writing_ui.history_sidebar_open, "点遮罩不关闭历史栏");

    // 面板打开时点顶栏“历史”：历史栏收起并一并关闭面板。
    fx.open_panel("首版");
    fx.click_topbar("历史");
    assert!(!fx.app.writing_ui.history_sidebar_open, "顶栏“历史”应收起历史栏");
    assert!(!fx.app.writing_ui.history_panel_open, "收起历史栏应一并关闭历史面板");
}

// 6（§4.9）：面板内回滚：有未提交改动先确认；取消内容不变、面板保留；
// 成功关闭面板、刷新历史栏并重载编辑区。
#[test]
fn rollback_from_panel_confirm_cancel_and_success() {
    let mut fx = open_fixture("rollback-panel", &[("甲公文", "第一版正文\n")]);
    fx.click_editor();
    fx.type_text("甲");
    fx.commit_via_ui(Some("第一版"));
    assert_eq!(fx.commits(), 1);
    let v1_body = std::fs::read(fx.body_file(0)).unwrap();

    fx.click_editor();
    fx.type_text("未提交的改动");
    fx.wait_save();
    let dirty_body = std::fs::read(fx.body_file(0)).unwrap();
    assert_ne!(dirty_body, v1_body, "工作区应与最新提交不同");

    fx.open_panel("第一版");
    fx.click_button("回滚到此版本");
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 4);
    assert!(
        all_text_contains(&fx.ctx, "工作区有未提交的改动"),
        "有未提交改动时回滚应先确认"
    );

    // 取消：面板保留、待回滚清掉、工作区不变。
    fx.click_button("取消");
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 4);
    assert!(fx.app.writing_ui.history_panel_open, "取消回滚不应关闭历史面板");
    assert!(fx.app.writing_ui.history_sidebar_open, "取消回滚不应关闭历史栏");
    assert!(fx.app.history_ui.pending_rollback.is_none(), "取消后应清掉待回滚提交");
    assert_eq!(std::fs::read(fx.body_file(0)).unwrap(), dirty_body, "取消后工作区不变");
    assert_eq!(fx.commits(), 1);

    // 确认回滚：关闭面板、保留历史栏、重载编辑区、无待保存防抖。
    fx.click_button("回滚到此版本");
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 4);
    fx.click_button("回滚并覆盖");
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 6);
    assert!(!fx.app.writing_ui.history_panel_open, "回滚成功应关闭历史面板");
    assert!(fx.app.writing_ui.history_sidebar_open, "回滚成功保留历史栏");
    assert_eq!(fx.commits(), 1, "回滚不改 ref");
    let session = fx.app.editor.as_ref().expect("回滚后应仍有编辑会话");
    assert_eq!(session.draft.buffer.as_bytes(), v1_body.as_slice());
    assert_eq!(session.draft.buffer, fx.buffer());
    assert_eq!(
        std::fs::read(fx.body_file(0)).unwrap(),
        v1_body,
        "磁盘与目标版本逐字节一致"
    );
    assert!(
        session.due().is_none() && session.meta_due().is_none(),
        "回滚后不应有未到期的防抖"
    );
    assert!(all_text_contains(&fx.ctx, "提交总数：1"), "历史栏应刷新");
    assert!(all_text_contains(&fx.ctx, "已回滚到"), "应显示回滚结果");
}

// 7（§4.10）：面板内标签创建/删除、写锁对话框（取消与移除锁后重试）。
#[test]
fn tagging_lock_dialog_and_deleting_tag_inside_panel() {
    let mut fx = open_fixture("tags-lock", &[("甲公文", "正文\n")]);
    fx.click_editor();
    fx.type_text("甲");
    fx.commit_via_ui(Some("带标签的提交"));
    fx.open_panel("带标签的提交");

    // 创建标签 v1.0。
    fx.tag_input();
    fx.type_text("v1.0");
    fx.click_button("打标签");
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 6);
    let tags = fx.app.history_snapshot.tags.clone();
    assert_eq!(tags.len(), 1, "应创建一个标签：{tags:?}");
    assert_eq!(tags[0].name, "v1.0");
    assert!(all_text_contains(&fx.ctx, "已创建标签 v1.0"));
    assert!(fx.app.writing_ui.history_panel_open && fx.app.writing_ui.history_sidebar_open);

    // 写锁挡住打标签：出现写锁对话框，显示进程号；取消后锁与标签都不变。
    std::fs::write(fx.lock_file(), "pid=4242\ntimestamp=1700000000\n").unwrap();
    fx.tag_input();
    fx.type_text("v2");
    fx.click_button("打标签");
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 4);
    assert!(all_text_contains(&fx.ctx, "版本库正被另一个写操作占用"));
    assert!(all_text_contains(&fx.ctx, "进程号：4242"));
    assert!(fx.lock_file().is_file(), "库层不自动删锁");
    assert_eq!(fx.app.history_snapshot.tags.len(), 1, "被锁挡住时标签不变");
    fx.click_button("取消");
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 4);
    assert!(fx.lock_file().is_file());
    assert_eq!(fx.app.history_snapshot.tags.len(), 1);
    assert!(fx.app.writing_ui.history_panel_open, "取消写锁对话框后历史面板仍打开");

    // 再次打标签 → 移除遗留的锁并重试（二次确认）→ 标签创建成功、锁被移除。
    fx.click_button("打标签");
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 4);
    fx.click_button("移除遗留的锁并重试");
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 4);
    assert!(all_text_contains(&fx.ctx, "确认没有其他 Docunexus 窗口正在写这个项目？"));
    fx.click_button("移除锁并重试");
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 6);
    assert!(!fx.lock_file().exists(), "锁文件应被移除");
    let tags = fx.app.history_snapshot.tags.clone();
    assert_eq!(tags.len(), 2, "移除锁后应重做打标签并成功：{tags:?}");
    assert!(tags.iter().any(|tag| tag.name == "v2"));

    // 删除标签前确认并写明后果；确认后只删标签不动提交。
    fx.click_button_nth("删除", 0);
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 4);
    assert!(all_text_contains(&fx.ctx, "删除标签「v1.0」？"));
    assert!(
        all_text_contains(&fx.ctx, "只有它引用的历史会在下一次清除历史或 GC 时被清掉"),
        "确认文字应写明删标签的后果"
    );
    fx.click_button("删除标签");
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 6);
    let tags = fx.app.history_snapshot.tags.clone();
    assert_eq!(tags.len(), 1, "标签应被删除：{tags:?}");
    assert_eq!(tags[0].name, "v2");
    assert_eq!(fx.commits(), 1, "删标签不动提交");
    assert!(fx.app.writing_ui.history_panel_open);
}

// 8（§4.10）：清除历史两次确认与复选框默认未勾选；不勾选时公文仍在、历史为空；
// 勾选同时删除工作区时直接回到项目页并刷新公文列表。
#[test]
fn clear_history_confirmations_checkbox_and_delete_workspace_returns_to_project() {
    let mut fx = open_fixture("purge-panel", &[("甲公文", "甲正文\n"), ("乙公文", "乙正文\n")]);
    fx.click_editor();
    fx.type_text("甲");
    fx.commit_via_ui(Some("甲提交"));
    fx.open_panel("甲提交");

    // 第一次确认取消：历史、工作区、面板都不变。
    fx.click_button("清除历史…");
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 4);
    assert!(all_text_contains(&fx.ctx, "彻底清除这份公文的全部历史？"));
    fx.click_button("取消");
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 4);
    assert!(fx.app.writing_ui.history_panel_open, "取消确认后历史面板仍打开");
    assert_eq!(fx.commits(), 1);
    assert!(fx.body_file(0).is_file());

    // 第二次确认：复选框默认未勾选；取消后历史仍在。
    fx.click_button("清除历史…");
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 4);
    fx.click_button("继续");
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 4);
    let checkbox = node_by_name(
        &fx.ctx,
        "同时删除工作区里的当前公文目录（含正文、属性与资源）",
    )
    .expect("第二次确认应带“同时删除工作区”复选框");
    assert_eq!(checkbox.role, Role::CheckBox);
    assert_eq!(checkbox.checked, Some(false), "复选框默认未勾选");
    assert!(!fx.app.history_ui.purge_delete_workspace);
    fx.click_button("取消");
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 4);
    assert!(fx.app.writing_ui.history_panel_open);
    assert_eq!(fx.commits(), 1);
    assert!(fx.body_file(0).is_file());

    // 两次确认且不勾选：关闭面板、保留历史栏、历史为空、公文仍在。
    fx.click_button("清除历史…");
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 4);
    fx.click_button("继续");
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 4);
    fx.click_button("确认清除");
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 6);
    assert_eq!(fx.commits(), 0, "历史应为空");
    assert!(!fx.app.writing_ui.history_panel_open, "清除历史成功应关闭面板");
    assert!(fx.app.writing_ui.history_sidebar_open, "清除历史成功保留历史栏");
    assert!(all_text_contains(&fx.ctx, "还没有提交过"));
    assert!(fx.app.editor.is_some(), "未勾选删除工作区时公文仍在");
    assert_eq!(fx.app.screen, Screen::Writing);
    assert!(fx.body_file(0).is_file() && fx.attr_file(0).is_file());

    // 换到乙公文：提交后清除历史并勾选同时删除工作区 → 直接回到项目页并刷新列表。
    fx.app.open_document_in_current_project(&fx.id(1)).expect("切到乙公文");
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 6);
    assert!(!fx.app.writing_ui.history_sidebar_open && !fx.app.writing_ui.history_panel_open);
    fx.click_editor();
    fx.type_text("乙");
    fx.commit_via_ui(Some("乙提交"));
    fx.open_panel("乙提交");
    fx.click_button("清除历史…");
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 4);
    fx.click_button("继续");
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 4);
    let checkbox = node_by_name(
        &fx.ctx,
        "同时删除工作区里的当前公文目录（含正文、属性与资源）",
    )
    .expect("应能找到“同时删除工作区”复选框");
    let (x, y) = checkbox.center();
    click_at(&mut fx.ctx, &mut fx.target, &mut fx.app, x, y);
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 3);
    assert!(fx.app.history_ui.purge_delete_workspace, "复选框应被勾选");
    fx.click_button("确认清除");
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 8);
    assert!(!fx.root.join("docs").join(fx.id(1)).exists(), "公文目录应已删除");
    assert!(fx.app.editor.is_none(), "应回到“没有打开公文”");
    assert!(fx.app.sidebar_state.selected_doc.is_none());
    assert_eq!(fx.app.screen, Screen::Project, "清除并删除工作区后应直接回到项目页");
    assert!(!fx.app.writing_ui.history_sidebar_open && !fx.app.writing_ui.history_panel_open);
    assert_eq!(fx.commits(), 0, "历史为空");
    assert!(all_text_contains(&fx.ctx, "甲公文"), "项目页应仍有另一份公文");
    assert!(!all_text_contains(&fx.ctx, "乙公文"), "已删除公文不应再出现在列表");
    assert!(!all_text_contains(&fx.ctx, "这个项目还没有公文"));
}

// 9（§4.10）：面板内“另存为 docx”入口仍工作。
#[test]
fn save_as_docx_entry_from_panel_still_works() {
    let mut fx = open_fixture("export-version", &[("甲公文", "# 标题\n\n正文一段。\n")]);
    fx.click_editor();
    fx.type_text("甲");
    fx.commit_via_ui(Some("v1"));
    assert_eq!(fx.commits(), 1);

    fx.open_panel("v1");
    fx.click_button("另存为 docx");
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 4);

    let out_dir = fx.dir.join("输出");
    std::fs::create_dir_all(&out_dir).expect("建输出目录");
    let target = out_dir.join("v1.docx");
    fx.app.handle_version_save_result(&target);
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 6);
    assert!(target.is_file(), "应写出 docx");
    assert!(
        fx.app
            .history_ui
            .message
            .as_deref()
            .is_some_and(|message| message.contains("已导出")),
        "历史界面应显示导出结果：{:?}",
        fx.app.history_ui.message
    );
}

// 10（§4.11）：切换公文时历史面板关闭、历史栏收起、缓存重置；
// 面板打开时 flush 失败则不切公文并保留面板状态。
#[test]
fn switching_document_resets_panel_sidebar_and_cache_and_flush_failure_keeps_panel() {
    let mut fx = open_fixture(
        "switch-panel",
        &[("甲公文", "第一行\n甲正文\n"), ("乙公文", "乙正文\n")],
    );
    fx.click_editor();
    fx.type_text("甲");
    fx.commit_via_ui(Some("甲提交"));
    fx.open_panel("甲提交");
    fx.click_button("全文");
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 4);
    assert!(fx.app.writing_ui.full_text.is_some());
    assert_eq!(fx.app.writing_ui.history_panel_tab, HistoryPanelTab::Full);
    let selected = fx.app.history_ui.selected;
    assert!(selected.is_some());

    // 切换公文成功：面板关闭、历史栏收起、选中与 diff/全文缓存全部重置、旧抽屉关闭。
    fx.app.open_document_in_current_project(&fx.id(1)).expect("切换公文");
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 6);
    assert_eq!(fx.app.screen, Screen::Writing);
    assert_eq!(fx.app.editor.as_ref().unwrap().doc_id, fx.id(1));
    assert!(!fx.app.writing_ui.history_sidebar_open, "切换公文后历史栏收起");
    assert!(!fx.app.writing_ui.history_panel_open, "切换公文后历史面板关闭");
    assert_eq!(fx.app.writing_ui.history_panel_tab, HistoryPanelTab::Diff);
    assert!(
        fx.app.writing_ui.full_text.is_none() && fx.app.writing_ui.full_text_error.is_none(),
        "切换公文后全文缓存清空"
    );
    assert!(fx.app.history_ui.selected.is_none());
    assert!(fx.app.history_ui.diff.is_none() && fx.app.history_ui.diff_error.is_none());
    assert!(!fx.app.settings_overlay.open);

    // 回到甲公文并打开面板 + 全文缓存；让工作区有未落盘改动后删除当前公文目录模拟 flush 失败。
    fx.app.open_document_in_current_project(&fx.id(0)).expect("切回甲公文");
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 6);
    fx.open_panel("甲提交");
    fx.click_button("全文");
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 4);
    assert!(fx.app.writing_ui.full_text.is_some());
    let selected_before = fx.app.history_ui.selected;
    let full_text_before = fx.app.writing_ui.full_text.clone();
    {
        let session = fx.app.editor.as_mut().unwrap();
        session.draft.buffer.push_str("未落盘");
        session.draft.touch();
        session.mark_dirty(Instant::now());
    }
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 2);
    let draft = fx.buffer();
    std::fs::remove_dir_all(fx.root.join("docs").join(fx.id(0))).unwrap();

    let result = fx.app.open_document_in_current_project(&fx.id(1));
    assert!(result.is_err(), "flush 失败应拒绝切换公文");
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 6);
    assert_eq!(fx.app.screen, Screen::Writing);
    assert_eq!(fx.app.editor.as_ref().unwrap().doc_id, fx.id(0), "仍停留当前公文");
    assert_eq!(fx.buffer(), draft, "切换失败不得丢弃草稿");
    assert!(fx.app.writing_ui.history_sidebar_open, "失败时保留历史栏展开状态");
    assert!(fx.app.writing_ui.history_panel_open, "失败时保留历史面板状态");
    assert_eq!(fx.app.history_ui.selected, selected_before, "失败时保留选中提交");
    assert_eq!(fx.app.writing_ui.history_panel_tab, HistoryPanelTab::Full, "失败时保留详情页");
    assert_eq!(fx.app.writing_ui.full_text, full_text_before, "失败时保留全文缓存");
}

// 11（§4.11）：提交成功刷新历史列表但不自动展开历史栏；面板原本打开时提交后仍刷新。
#[test]
fn commit_refreshes_history_list_without_auto_opening_sidebar() {
    let mut fx = open_fixture(
        "commit-refresh",
        &[("甲公文", "甲正文\n"), ("乙公文", "乙正文\n")],
    );
    fx.click_editor();
    fx.type_text("甲");
    fx.commit_via_ui(Some("第一次"));
    assert_eq!(fx.commits(), 1);
    assert!(!fx.app.writing_ui.history_sidebar_open, "提交成功不自动展开历史栏");
    assert!(!fx.app.writing_ui.history_panel_open);

    fx.click_editor();
    fx.type_text("乙");
    fx.commit_via_ui(Some("第二次"));
    assert_eq!(fx.commits(), 2, "提交成功后历史列表应刷新");
    assert!(!fx.app.writing_ui.history_sidebar_open, "再次提交仍不自动展开历史栏");
    fx.open_sidebar();
    assert!(all_text_contains(&fx.ctx, "提交总数：2"));
    assert!(all_text_contains(&fx.ctx, "第二次") && all_text_contains(&fx.ctx, "第一次"));

    // 面板原本打开时提交：面板保留、列表刷新出新提交，当前选中仍保留。
    let second_id = fx.app.history_snapshot.commits[0].id;
    fx.open_panel("第二次");
    assert_eq!(fx.app.history_ui.selected, Some(second_id));
    {
        let session = fx.app.editor.as_mut().unwrap();
        session.draft.buffer.push('丙');
        session.draft.touch();
        session.mark_dirty(Instant::now());
    }
    // 先渲染一帧让顶栏提交按钮反映刚改动的草稿状态（实际界面中编辑后每帧都会重算）。
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 2);
    fx.click_topbar("提交");
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 4);
    assert!(
        all_text_contains(&fx.ctx, "提交说明（可留空）"),
        "面板打开时顶栏“提交”仍应打开提交对话框"
    );
    fx.type_text("面板开着提交");
    assert_eq!(fx.app.history_ui.commit_message, "面板开着提交");
    fx.click_button("确认提交");
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 6);
    assert_eq!(fx.commits(), 3, "面板打开时提交也应刷新列表");
    assert!(fx.app.writing_ui.history_sidebar_open, "提交后面板原本打开则历史栏保持展开");
    assert!(fx.app.writing_ui.history_panel_open, "提交后面板原本打开则仍打开");
    assert_eq!(fx.app.history_ui.selected, Some(second_id), "选中提交保持有效");
    assert!(all_text_contains(&fx.ctx, "提交总数：3"));
    assert!(all_text_contains(&fx.ctx, "面板开着提交"), "列表应刷新出新提交");
}

// 12（§4.5、§4.7）：最小窗口 960×600 下历史栏 300 宽、面板与操作不溢出。
#[test]
fn sidebar_and_panel_fit_at_min_window() {
    let mut fx = open_fixture_sized("min-window", &[("甲公文", "正文\n")], 960.0, 600.0);
    let repo = fx.app.repo.clone().expect("打开项目后应有版本库句柄");
    let doc_id = fx.id(0);
    let doc_dir = fx.root.join("docs").join(&doc_id);
    repo.commit(&doc_id, &doc_dir, "首版").expect("提交 v1");
    fx.app.refresh_history();
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 4);
    assert_eq!(fx.commits(), 1);

    fx.open_sidebar();
    let collapse = fx.button_or_panic("收起历史栏");
    assert!(
        collapse.x >= 960.0 - 300.0 && collapse.x + collapse.w <= 960.0,
        "最小窗口下历史栏仍贴右约 300 宽：{collapse:?}"
    );

    click_text_in_x(
        &mut fx.ctx,
        &mut fx.target,
        &mut fx.app,
        "首版",
        960.0 - 310.0,
        960.0,
    );
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 4);
    assert!(fx.app.writing_ui.history_panel_open, "最小窗口下点击提交仍打开面板");

    let close = fx.button_or_panic("关闭历史面板");
    assert!(
        close.x >= 0.0
            && close.x + close.w <= fx.width
            && close.y >= 0.0
            && close.y < fx.height,
        "最小窗口下面板关闭按钮不应溢出：{close:?}"
    );
    let diff_btn = fx.button_or_panic("差异");
    assert!(
        diff_btn.x >= 0.0
            && diff_btn.x + diff_btn.w <= fx.width
            && diff_btn.y < fx.height,
        "差异按钮不应溢出：{diff_btn:?}"
    );
    let clear = fx.button_or_panic("清除历史…");
    assert!(
        clear.x >= 0.0
            && clear.x + clear.w <= fx.width
            && clear.y >= 0.0
            && clear.y + clear.h <= fx.height,
        "清除历史按钮不应溢出：{clear:?}"
    );
    let rollback = fx.button_or_panic("回滚到此版本");
    assert!(
        rollback.x >= 0.0
            && rollback.x + rollback.w <= fx.width
            && rollback.y >= 0.0
            && rollback.y + rollback.h <= fx.height,
        "回滚按钮不应溢出：{rollback:?}"
    );
}
