//! S5.5 离屏集成测试：C 方向写作页外框（64px 窄图标栏 + 写作顶栏 + 纸面编辑区）、左侧滑出
//! （公文列表 / 结构大纲）、文档属性悬浮面板；S5.7 起旧抽屉删除，设置由全局悬浮面板承载。
//! 交互走真实导航与可访问性节点点击；旧测试迁移见 s4_1/s4_2/s4_3/s4_4/s4_5/s4_6/s4_7。

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime};

use cpui::accesskit::Role;
use cpui::{Context, FontSet, Key, Offscreen, Theme};
use dnx_app::autosave::SaveState;
use dnx_app::project;
use dnx_app::ui::editor_screen::{LeftPanel, WritingUi};
use dnx_app::ui::{AppStage, DnxApp, Screen, SettingsSection};
use dnx_doc::{ProjectMeta, save_project_meta};
use dnx_font::{FontConfig, FontFaceIndices, LoadedFont, registered_names};

const A_BODY: &str = r"# 第一条

正文一。

## 第二条

正文二。

### 第三条

正文三。
";
const B_BODY: &str = r"# 乙标题

乙正文。
";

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

fn names(ctx: &Context) -> Vec<String> {
    nodes(ctx)
        .into_iter()
        .flat_map(|node| [node.label, node.value])
        .filter(|name| !name.is_empty())
        .collect()
}

/// 按名字精确找一个节点：按钮 / 复选框 / 输入框的名字在 label，纯文本节点的名字在 value。
fn node_by_name(ctx: &Context, name: &str) -> Option<NodeView> {
    nodes(ctx)
        .into_iter()
        .find(|node| node.label == name || node.value == name)
}

fn find_exact_text_rect(ctx: &Context, exact: &str) -> Option<(f32, f32, f32, f32)> {
    node_by_name(ctx, exact).map(|node| (node.x, node.y, node.x + node.w, node.y + node.h))
}

fn count_exact_name(ctx: &Context, name: &str) -> usize {
    nodes(ctx)
        .into_iter()
        .filter(|node| node.label == name || node.value == name)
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

fn click_text(ctx: &mut Context, target: &mut Offscreen, app: &mut DnxApp, exact: &str) {
    let rect = find_exact_text_rect(ctx, exact).unwrap_or_else(|| {
        panic!(
            "可访问性树里应能找到 `{exact}`；现有名字：{:?}",
            names(ctx)
        )
    });
    click_at(
        ctx,
        target,
        app,
        (rect.0 + rect.2) / 2.0,
        (rect.1 + rect.3) / 2.0,
    );
}

/// 按从上到下的顺序返回属性页三个“在本文档中指定”复选框（标题、署名、成文日期）。
fn attribute_checkboxes(ctx: &Context) -> Vec<NodeView> {
    let mut boxes: Vec<NodeView> = nodes(ctx)
        .into_iter()
        .filter(|node| node.role == Role::CheckBox && node.label == "在本文档中指定")
        .collect();
    boxes.sort_by(|a, b| a.y.partial_cmp(&b.y).unwrap());
    boxes
}

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let seq = SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("dnx-s5_5-{}-{seq}-{tag}", std::process::id()));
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

/// 字体测试环境契约：扫描系统与用户字体目录，按能力动态挑覆盖常用汉字且注册名匹配的字体。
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
    _dir: TempDir,
    root: PathBuf,
    ids: Vec<String>,
    app: DnxApp,
    ctx: Context,
    target: Offscreen,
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
        _dir: dir,
        root,
        ids,
        app,
        ctx,
        target,
    }
}

impl Fixture {
    fn id_a(&self) -> String {
        self.ids[0].clone()
    }

    fn id_b(&self) -> String {
        self.ids[1].clone()
    }

    fn buffer(&self) -> String {
        self.app.editor.as_ref().expect("编辑会话").draft.buffer.clone()
    }

    fn body_file(&self, doc_id: &str) -> PathBuf {
        body_path(&self.root, doc_id)
    }

    fn attr_file(&self, doc_id: &str) -> PathBuf {
        attr_path(&self.root, doc_id)
    }

    fn click_node(&mut self, node: &NodeView) {
        let (x, y) = node.center();
        click_at(&mut self.ctx, &mut self.target, &mut self.app, x, y);
    }

    fn click(&mut self, exact: &str) {
        click_text(&mut self.ctx, &mut self.target, &mut self.app, exact);
    }

    /// 窄图标栏按钮：按可访问性名字定位，并要求节点在左侧 64px 以内。
    fn click_narrow(&mut self, name: &str) {
        let node = nodes(&self.ctx)
            .into_iter()
            .find(|node| node.name() == name && node.x < 64.0)
            .unwrap_or_else(|| panic!("窄图标栏应有按钮 `{name}`；现有名字：{:?}", names(&self.ctx)));
        self.click_node(&node);
        frame_n(&mut self.ctx, &mut self.target, &mut self.app, 4);
    }

    /// 写作顶栏按钮：按可访问性名字定位，要求节点在顶栏区域（x >= 64 且 y < 48）。
    fn click_topbar(&mut self, name: &str) {
        let node = nodes(&self.ctx)
            .into_iter()
            .find(|node| node.name() == name && node.x >= 64.0 && node.y < 48.0)
            .unwrap_or_else(|| panic!("写作顶栏应有按钮 `{name}`；现有名字：{:?}", names(&self.ctx)));
        self.click_node(&node);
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
    }

    fn press_key(&mut self, key: Key) {
        self.ctx.input.keys.push(key);
        self.ctx.frame(&mut self.target, &mut self.app);
        self.ctx.input.keys.clear();
        frame_n(&mut self.ctx, &mut self.target, &mut self.app, 2);
    }

    fn open_attributes(&mut self) {
        self.click("属性");
        frame_n(&mut self.ctx, &mut self.target, &mut self.app, 4);
    }

    fn wait_save(&mut self) {
        std::thread::sleep(Duration::from_millis(500));
        frame_n(&mut self.ctx, &mut self.target, &mut self.app, 3);
    }
}

// 1：WritingUi 默认关闭（含历史栏/面板）；进入一份公文时设置悬浮面板默认关闭。
#[test]
fn writing_ui_defaults_and_enter_document_resets_transient_state() {
    let fresh = WritingUi::default();
    assert_eq!(fresh.left_panel, None);
    assert!(!fresh.properties_open);

    let mut fx = open_fixture("defaults", &[("A文档", A_BODY), ("B文档", B_BODY)]);
    assert_eq!(fx.app.writing_ui.left_panel, None);
    assert!(!fx.app.writing_ui.properties_open);
    assert!(!fx.app.settings_overlay.open, "进入公文时设置悬浮面板默认关闭");

    // 人为打开滑出、属性、历史栏/面板与设置面板后，再进入另一份公文：全部回到默认关闭。
    let id_b = fx.id_b();
    fx.app.writing_ui.left_panel = Some(LeftPanel::Docs);
    fx.app.writing_ui.properties_open = true;
    fx.app.writing_ui.history_sidebar_open = true;
    fx.app.writing_ui.history_panel_open = true;
    fx.app.writing_ui.history_panel_tab = dnx_app::ui::history_panel::HistoryPanelTab::Full;
    fx.app.writing_ui.full_text = Some("旧全文".to_owned());
    fx.app.writing_ui.full_text_error = Some("旧错误".to_owned());
    fx.app.open_settings_at(SettingsSection::General);
    assert!(fx.app.settings_overlay.open);
    fx.app
        .open_document_in_current_project(&id_b)
        .expect("进入另一份公文");
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 6);
    assert_eq!(fx.app.screen, Screen::Writing);
    assert_eq!(fx.app.editor.as_ref().unwrap().doc_id, id_b);
    assert_eq!(fx.app.writing_ui.left_panel, None);
    assert!(!fx.app.writing_ui.properties_open);
    assert!(!fx.app.writing_ui.history_sidebar_open, "切换公文时历史栏收起");
    assert!(!fx.app.writing_ui.history_panel_open, "切换公文时历史面板关闭");
    assert_eq!(
        fx.app.writing_ui.history_panel_tab,
        dnx_app::ui::history_panel::HistoryPanelTab::Diff,
        "详情页回到默认差异"
    );
    assert!(fx.app.writing_ui.full_text.is_none() && fx.app.writing_ui.full_text_error.is_none());
    assert!(
        !fx.app.settings_overlay.open,
        "进入公文时设置悬浮面板默认关闭"
    );
}

// 2：返回项目页、切换公文前先 flush；保存失败停留当前页、公文不变、草稿不丢并显示原因。
#[test]
fn back_and_switch_flush_failure_stays_with_reason_and_keeps_draft() {
    let mut fx = open_fixture("flush-fail", &[("A文档", A_BODY), ("B文档", B_BODY)]);
    let id_a = fx.id_a();
    let id_b = fx.id_b();
    fx.click_editor();
    fx.type_text("改");
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 2);
    let draft = fx.buffer();
    assert!(draft.contains('改') && draft != A_BODY, "应产生未落盘草稿");

    // 删除当前公文目录，令后续 flush 写盘失败。
    std::fs::remove_dir_all(fx.root.join("docs").join(&id_a)).unwrap();

    // 返回项目页失败：停留在写作页，当前公文与草稿不变，显示保存失败原因。
    fx.click_topbar("返回项目页");
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 4);
    assert_eq!(fx.app.screen, Screen::Writing, "flush 失败不得离开写作页");
    assert_eq!(fx.app.editor.as_ref().unwrap().doc_id, id_a);
    assert_eq!(fx.buffer(), draft, "失败时不得丢弃正文草稿");
    assert!(
        fx.app.sidebar_state.status_bar.contains("保存失败")
            && fx.app.sidebar_state.status_bar.contains("未返回项目页"),
        "应记录失败原因：{}",
        fx.app.sidebar_state.status_bar
    );
    assert!(all_text_contains(&fx.ctx, "保存失败"), "界面应显示保存失败");

    // 通过滑出面板切换公文失败：不切换、不丢草稿、不关闭面板并显示原因。
    fx.click_narrow("打开公文列表");
    assert_eq!(fx.app.writing_ui.left_panel, Some(LeftPanel::Docs));
    fx.click("B文档");
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 6);
    assert_eq!(fx.app.screen, Screen::Writing);
    assert_eq!(
        fx.app.editor.as_ref().unwrap().doc_id,
        id_a,
        "flush 失败不得切换公文"
    );
    assert_ne!(fx.app.editor.as_ref().unwrap().doc_id, id_b);
    assert_eq!(fx.buffer(), draft, "切换失败不得丢弃正文草稿");
    assert!(
        fx.app.sidebar_state.status_bar.contains("未切换公文"),
        "应记录未切换原因：{}",
        fx.app.sidebar_state.status_bar
    );
    assert_eq!(
        fx.app.writing_ui.left_panel,
        Some(LeftPanel::Docs),
        "切换失败时滑出面板保持打开"
    );
    assert!(all_text_contains(&fx.ctx, "保存失败"));
}

// 3：关闭属性面板（× / 遮罩）与关闭滑出面板不会取消未到期的属性防抖，也不丢草稿。
#[test]
fn closing_panels_keeps_pending_attribute_debounce_and_draft() {
    let mut fx = open_fixture("debounce", &[("A文档", A_BODY), ("B文档", B_BODY)]);
    let id_a = fx.id_a();
    let attr = fx.attr_file(&id_a);

    // 打开属性面板 → 勾选署名（预填项目默认）→ 追加文字 → 立即点 × 关闭。
    fx.open_attributes();
    let boxes = attribute_checkboxes(&fx.ctx);
    assert_eq!(boxes.len(), 3);
    fx.click_node(&boxes[1]);
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 4);
    let input = node_by_name(&fx.ctx, "署名（文档级）").expect("署名输入框");
    assert_eq!(input.value, "某某办公室");
    assert!(!input.disabled);
    fx.click_node(&input);
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 2);
    fx.press_key(Key::End);
    fx.type_text("甲");
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 2);
    assert!(matches!(
        fx.app.editor.as_ref().unwrap().meta_save_state(),
        SaveState::Pending { .. }
    ));
    fx.click("关闭文档属性");
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 4);
    assert!(!fx.app.writing_ui.properties_open, "点 × 应关闭属性面板");
    assert_eq!(
        fx.app.editor.as_ref().unwrap().doc_meta.signature.as_deref(),
        Some("某某办公室甲"),
        "关闭面板不丢弃属性草稿"
    );
    assert!(
        matches!(
            fx.app.editor.as_ref().unwrap().meta_save_state(),
            SaveState::Pending { .. }
        ),
        "关闭面板不取消未到期的属性防抖"
    );
    fx.wait_save();
    let text = std::fs::read_to_string(&attr).expect("读属性文件");
    assert!(
        text.contains("signature = \"某某办公室甲\""),
        "关闭面板后到点仍应落盘：{text}"
    );
    assert_eq!(
        fx.app.editor.as_ref().unwrap().meta_save_state(),
        &SaveState::Clean
    );

    // 再次打开属性面板编辑，点击遮罩关闭：草稿保留、防抖继续、第二次保存留 .bak。
    fx.open_attributes();
    let input = node_by_name(&fx.ctx, "署名（文档级）").expect("署名输入框");
    fx.click_node(&input);
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 2);
    fx.press_key(Key::End);
    fx.type_text("乙");
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 2);
    click_at(&mut fx.ctx, &mut fx.target, &mut fx.app, 20.0, 20.0);
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 4);
    assert!(!fx.app.writing_ui.properties_open, "点击遮罩应关闭属性面板");
    assert_eq!(
        fx.app.editor.as_ref().unwrap().doc_meta.signature.as_deref(),
        Some("某某办公室甲乙")
    );
    fx.wait_save();
    let text = std::fs::read_to_string(&attr).expect("读属性文件");
    assert!(text.contains("signature = \"某某办公室甲乙\""), "{text}");
    let bak = attr.with_extension("toml.bak");
    assert!(bak.is_file(), "第二次保存应留 属性.toml.bak");
    let bak_text = std::fs::read_to_string(&bak).expect("读 .bak");
    assert!(
        bak_text.contains("signature = \"某某办公室甲\""),
        ".bak 应保留上一次内容：{bak_text}"
    );

    // 编辑属性后关闭属性面板，再打开并 Esc 关闭滑出面板：防抖仍继续。
    fx.open_attributes();
    let input = node_by_name(&fx.ctx, "署名（文档级）").expect("署名输入框");
    fx.click_node(&input);
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 2);
    fx.press_key(Key::End);
    fx.type_text("丙");
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 2);
    fx.click("关闭文档属性");
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 4);
    fx.click_narrow("打开公文列表");
    assert_eq!(fx.app.writing_ui.left_panel, Some(LeftPanel::Docs));
    fx.press_key(Key::Escape);
    assert_eq!(fx.app.writing_ui.left_panel, None, "Esc 应关闭滑出面板");
    assert_eq!(
        fx.app.editor.as_ref().unwrap().doc_meta.signature.as_deref(),
        Some("某某办公室甲乙丙")
    );
    fx.wait_save();
    let text = std::fs::read_to_string(&attr).expect("读属性文件");
    assert!(text.contains("signature = \"某某办公室甲乙丙\""), "{text}");
    assert_eq!(fx.buffer(), A_BODY, "属性编辑不扰动正文草稿");
}

// 4：写作页为 C 方向外框：窄图标栏 + 写作顶栏 + 纸面编辑区；无常驻左栏、旧抽屉默认关闭。
#[test]
fn writing_page_renders_c_frame_without_persistent_sidebar_or_drawer() {
    let fx = open_fixture("frame", &[("A文档", A_BODY), ("B文档", B_BODY)]);

    // 窄图标栏：三个 40×40 图标按钮都在左侧 64px 内。
    for name in ["打开公文列表", "打开结构大纲", "设置"] {
        let node = node_by_name(&fx.ctx, name)
            .unwrap_or_else(|| panic!("窄图标栏应有 `{name}`；现有名字：{:?}", names(&fx.ctx)));
        assert!(node.x >= 0.0 && node.x + node.w <= 64.5, "{name} 应在 64px 窄栏内：x={} w={}", node.x, node.w);
        assert!((node.h - 40.0).abs() <= 1.0, "{name} 应为 40px 按钮：h={}", node.h);
    }

    // 写作顶栏 48：返回项目页、项目名与生效标题、保存状态、属性/历史/提交/导出。
    let back = node_by_name(&fx.ctx, "返回项目页").expect("顶栏返回项目页按钮");
    assert!(back.y + back.h <= 48.5, "返回项目页应在 48px 顶栏内");
    assert!(all_text_contains(&fx.ctx, "测试项目"), "顶栏应显示项目名");
    assert!(all_text_contains(&fx.ctx, "A文档"), "顶栏应显示当前生效标题");
    assert!(all_text_contains(&fx.ctx, "已保存"), "顶栏应显示保存状态");
    for name in ["属性", "历史", "提交", "导出"] {
        let node = node_by_name(&fx.ctx, name)
            .unwrap_or_else(|| panic!("顶栏应有 `{name}`；现有名字：{:?}", names(&fx.ctx)));
        assert!(node.y + node.h <= 48.5, "{name} 应在顶栏内");
    }

    // 旧“抽屉”入口已移除；旧抽屉不再存在，设置悬浮面板默认关闭且不常驻显示。
    assert!(node_by_name(&fx.ctx, "抽屉").is_none(), "不再有旧“抽屉”按钮");
    assert!(node_by_name(&fx.ctx, "关闭抽屉").is_none());
    assert!(!fx.app.settings_overlay.open, "设置悬浮面板默认关闭");
    assert!(!all_text_contains(&fx.ctx, "外观主题"), "默认不显示设置面板内容");

    // 不常驻显示左侧公文列表与结构大纲。
    assert_eq!(fx.app.writing_ui.left_panel, None);
    assert!(!all_text_contains(&fx.ctx, "B文档"), "默认不显示公文列表");
    assert!(node_by_name(&fx.ctx, "结构大纲").is_none(), "默认不显示大纲面板");
    assert!(node_by_name(&fx.ctx, "关闭滑出面板").is_none());
    assert!(!fx.app.writing_ui.properties_open);
    assert!(node_by_name(&fx.ctx, "关闭文档属性").is_none());

    // 纸面编辑区：居中阅读列，最大宽度由 EDITOR_READING_WIDTH（820）约束。
    let editor = nodes(&fx.ctx)
        .into_iter()
        .find(|node| node.role == Role::MultilineTextInput)
        .expect("写作页应有编辑区 textarea");
    assert!(editor.x >= 64.0 && editor.x + editor.w <= 1280.0, "编辑区应在窄栏右侧");
    assert!(editor.w <= 820.0 + 1.0, "阅读列最大宽度 820：w={}", editor.w);
    assert!(editor.h > 100.0, "编辑区应占据主体高度");
}

// 3.4：最小窗口（960×600）下纸面阅读列收缩、不横向溢出；展开右侧历史栏后阅读列继续收缩。
#[test]
fn writing_paper_column_shrinks_at_min_window_and_with_history_sidebar_open() {
    let mut fx = open_fixture_sized(
        "narrow",
        &[("A文档", A_BODY), ("B文档", B_BODY)],
        960.0,
        600.0,
    );
    let editor_node = |fx: &Fixture| {
        nodes(&fx.ctx)
            .into_iter()
            .find(|node| node.role == Role::MultilineTextInput)
            .expect("写作页应有编辑区 textarea")
    };
    let editor = editor_node(&fx);
    assert!(editor.x >= 64.0, "编辑区应在窄栏右侧：x={}", editor.x);
    assert!(
        editor.x + editor.w <= 960.0 + 0.5,
        "最小窗口下编辑区不得横向溢出：right={}",
        editor.x + editor.w
    );
    assert!(editor.w <= 820.0 + 1.0, "阅读列最大宽度 820：w={}", editor.w);
    assert!(editor.h > 100.0, "最小窗口下编辑区仍占据主体高度：h={}", editor.h);

    // 展开 300 宽右侧历史栏后，编辑区在剩余宽度内收缩而不是横向溢出。
    fx.click_topbar("历史");
    assert!(fx.app.writing_ui.history_sidebar_open, "顶栏历史应展开右侧历史栏");
    assert!(!fx.app.settings_overlay.open, "顶栏历史不再打开设置悬浮面板");
    let editor = editor_node(&fx);
    assert!(
        editor.w < 820.0 - 100.0,
        "带历史栏的窄窗口中阅读列应明显收缩：w={}",
        editor.w
    );
    assert!(editor.x >= 64.0, "收缩后仍从窄栏右侧开始：x={}", editor.x);
    assert!(
        editor.x + editor.w <= 960.0 - 300.0 + 0.5,
        "编辑区不得越过右侧 300 宽历史栏：right={}",
        editor.x + editor.w
    );
}

// 5：左侧滑出：公文列表、结构大纲、切换公文与关闭路径（再次点图标 / 遮罩 / 关闭按钮 / Esc）。
#[test]
fn slide_panels_show_docs_outline_switch_and_close_paths() {
    let mut fx = open_fixture("slide", &[("A文档", A_BODY), ("B文档", B_BODY)]);
    let id_b = fx.id_b();

    // 点窄栏“公文”：出现左侧滑出公文列表；再次点击同一按钮收起。
    fx.click_narrow("打开公文列表");
    assert_eq!(fx.app.writing_ui.left_panel, Some(LeftPanel::Docs));
    assert!(node_by_name(&fx.ctx, "公文").is_some(), "滑出面板应有标题");
    assert!(node_by_name(&fx.ctx, "关闭滑出面板").is_some());
    assert!(all_text_contains(&fx.ctx, "B文档"), "公文列表应含另一份公文");
    fx.click_narrow("打开公文列表");
    assert_eq!(fx.app.writing_ui.left_panel, None, "再次点击同一图标应收起");

    // 点击遮罩（面板右侧编辑区）关闭滑出面板。
    fx.click_narrow("打开公文列表");
    assert_eq!(fx.app.writing_ui.left_panel, Some(LeftPanel::Docs));
    click_at(&mut fx.ctx, &mut fx.target, &mut fx.app, 700.0, 400.0);
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 4);
    assert_eq!(fx.app.writing_ui.left_panel, None, "点击遮罩应关闭滑出面板");

    // 点窄栏“大纲”：出现结构大纲；点击第三项跳转并关闭面板。
    fx.click_narrow("打开结构大纲");
    assert_eq!(fx.app.writing_ui.left_panel, Some(LeftPanel::Outline));
    assert!(node_by_name(&fx.ctx, "结构大纲").is_some());
    let (third, third_label) = {
        let session = fx.app.editor.as_ref().expect("编辑会话");
        let third = session.draft.outline[2].clone();
        let label = format!("{}{}", third.number, third.title);
        (third, label)
    };
    let rect = find_exact_text_rect(&fx.ctx, &third_label)
        .unwrap_or_else(|| panic!("大纲面板应显示第三项 `{third_label}`"));
    click_at(
        &mut fx.ctx,
        &mut fx.target,
        &mut fx.app,
        (rect.0 + rect.2) / 2.0,
        (rect.1 + rect.3) / 2.0,
    );
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 6);
    assert_eq!(fx.app.writing_ui.left_panel, None, "点击大纲跳转后应关闭面板");
    let selection = fx
        .app
        .editor
        .as_ref()
        .expect("编辑会话")
        .selection
        .clone()
        .expect("点击大纲后应有文本选区");
    assert_eq!(selection.start, third.span.start);
    assert_eq!(selection.end, third.span.end);

    // Esc 关闭滑出面板。
    fx.click_narrow("打开公文列表");
    assert_eq!(fx.app.writing_ui.left_panel, Some(LeftPanel::Docs));
    fx.press_key(Key::Escape);
    assert_eq!(fx.app.writing_ui.left_panel, None, "Esc 应关闭滑出面板");

    // 面板右上角关闭按钮。
    fx.click_narrow("打开公文列表");
    assert_eq!(fx.app.writing_ui.left_panel, Some(LeftPanel::Docs));
    fx.click("关闭滑出面板");
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 4);
    assert_eq!(fx.app.writing_ui.left_panel, None);

    // 在公文列表点击另一份公文：切换成功并关闭滑出面板。
    fx.click_narrow("打开公文列表");
    fx.click("B文档");
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 6);
    assert_eq!(fx.app.editor.as_ref().unwrap().doc_id, id_b);
    assert_eq!(fx.buffer(), B_BODY);
    assert_eq!(fx.app.writing_ui.left_panel, None, "切换成功后滑出面板关闭");
    assert!(all_text_contains(&fx.ctx, "B文档"));
    assert!(!all_text_contains(&fx.ctx, "A文档"), "切换后不再显示旧公文内容");
}

// 6：顶栏“属性”打开悬浮面板；编辑到点写盘并留 .bak；旧抽屉无“属性”标签。
#[test]
fn attribute_hover_panel_edits_saves_with_bak_and_drawer_has_no_meta_tab() {
    let mut fx = open_fixture("attr-panel", &[("A文档", A_BODY), ("B文档", B_BODY)]);
    let id_a = fx.id_a();
    let attr = fx.attr_file(&id_a);

    fx.click_topbar("属性");
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 4);
    assert!(fx.app.writing_ui.properties_open);
    assert!(all_text_contains(&fx.ctx, "文档属性"), "应出现文档属性悬浮面板");
    for label in [
        "标题（文档级）",
        "署名（文档级）",
        "成文日期（文档级）",
        "doc-id：",
    ] {
        assert!(
            all_text_contains(&fx.ctx, label),
            "属性面板应显示 `{label}`；现有名字：{:?}",
            names(&fx.ctx)
        );
    }
    assert!(
        all_text_contains(&fx.ctx, "继承自项目默认：某某办公室"),
        "未勾选的署名应显示继承自项目默认"
    );
    let boxes = attribute_checkboxes(&fx.ctx);
    assert_eq!(boxes.len(), 3, "三个属性字段各有一个复选框");
    fx.click_node(&boxes[1]);
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 4);
    let input = node_by_name(&fx.ctx, "署名（文档级）").expect("署名输入框");
    assert!(!input.disabled);
    assert_eq!(input.value, "某某办公室");
    fx.click_node(&input);
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 2);
    fx.press_key(Key::End);
    fx.type_text("（改）");
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 2);
    fx.wait_save();
    let text = std::fs::read_to_string(&attr).expect("读属性文件");
    assert!(
        text.contains("signature = \"某某办公室（改）\""),
        "属性面板编辑应防抖写入 属性.toml：{text}"
    );
    assert_eq!(
        fx.app.editor.as_ref().unwrap().meta_save_state(),
        &SaveState::Clean
    );
    assert!(fx.app.writing_ui.properties_open, "保存后属性面板仍打开");

    // 再次编辑并保存：留 .bak。
    let input = node_by_name(&fx.ctx, "署名（文档级）").expect("署名输入框");
    fx.click_node(&input);
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 2);
    fx.press_key(Key::End);
    fx.type_text("二");
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 2);
    fx.wait_save();
    let text = std::fs::read_to_string(&attr).expect("读属性文件");
    assert!(text.contains("signature = \"某某办公室（改）二\""), "{text}");
    let bak = attr.with_extension("toml.bak");
    assert!(bak.is_file(), "覆盖保存应留 属性.toml.bak");
    let bak_text = std::fs::read_to_string(&bak).expect("读 .bak");
    assert!(
        bak_text.contains("signature = \"某某办公室（改）\""),
        ".bak 应保留上一次内容：{bak_text}"
    );

    // Esc 关闭属性面板；草稿与正文缓冲区仍保留。
    fx.press_key(Key::Escape);
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 4);
    assert!(!fx.app.writing_ui.properties_open, "Esc 应关闭属性面板");
    assert!(!all_text_contains(&fx.ctx, "文档属性"));
    assert_eq!(fx.buffer(), A_BODY);

    // 右侧历史栏（S5.6）：精确文本“属性”只剩顶栏按钮 1 个。
    fx.click_topbar("历史");
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 4);
    assert!(fx.app.writing_ui.history_sidebar_open, "顶栏历史应展开右侧历史栏");
    assert!(!fx.app.settings_overlay.open, "顶栏历史不打开设置悬浮面板");
    assert_eq!(
        count_exact_name(&fx.ctx, "属性"),
        1,
        "历史栏中不应出现“属性”；现有名字：{:?}",
        names(&fx.ctx)
    );
    let only_attr = node_by_name(&fx.ctx, "属性").expect("顶栏属性按钮");
    assert!(only_attr.y < 48.0, "唯一的“属性”入口应是写作顶栏按钮");
}

// 7：顶栏“历史”展开右侧历史栏（S5.6）；底部齿轮打开设置悬浮面板（S5.7）。
#[test]
fn history_sidebar_and_settings_drawer_transition_entries() {
    let mut fx = open_fixture("legacy-drawer", &[("A文档", A_BODY), ("B文档", B_BODY)]);

    // 顶栏“历史”开关：展开右侧历史栏，不打开设置面板；再点收起。
    fx.click_topbar("历史");
    assert!(fx.app.writing_ui.history_sidebar_open, "顶栏历史应展开右侧历史栏");
    assert!(!fx.app.settings_overlay.open, "顶栏历史不打开设置悬浮面板");
    assert!(
        all_text_contains(&fx.ctx, "还没有提交过"),
        "历史栏应显示历史内容；现有名字：{:?}",
        names(&fx.ctx)
    );
    // 再点顶栏“历史”收起历史栏。
    fx.click_topbar("历史");
    assert!(!fx.app.writing_ui.history_sidebar_open, "顶栏历史为开关，再点收起");

    // 窄栏底部齿轮：打开设置悬浮面板（默认常规子页），旧设置抽屉已删除。
    fx.click_narrow("设置");
    assert!(fx.app.settings_overlay.open, "齿轮应打开设置悬浮面板");
    assert_eq!(fx.app.settings_overlay.section, SettingsSection::General);
    assert_eq!(fx.app.screen, Screen::Writing, "打开设置不切换屏幕");
    assert!(
        all_text_contains(&fx.ctx, "外观主题"),
        "设置面板常规子页应显示设置内容"
    );
    assert!(
        node_by_name(&fx.ctx, "关闭设置面板").is_some(),
        "设置面板应有自己的关闭按钮"
    );

    // 遮罩覆盖主界面：面板打开时点顶栏“历史”不穿透到写作页，只点击遮罩关闭面板。
    fx.click_topbar("历史");
    assert!(
        !fx.app.writing_ui.history_sidebar_open,
        "面板打开时遮罩阻止顶栏点击"
    );
    assert!(!fx.app.settings_overlay.open, "点击遮罩关闭设置面板");

    // 再开设置面板，用关闭按钮关闭。
    fx.click_narrow("设置");
    assert!(fx.app.settings_overlay.open);
    fx.click("关闭设置面板");
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 4);
    assert!(!fx.app.settings_overlay.open, "关闭按钮应关闭设置面板");
}

// 8：顶栏“提交”“导出”仍打开原有对话框并完成既定流程；自动保存与保存状态不回退。
#[test]
fn topbar_commit_export_dialogs_and_autosave_states_still_work() {
    let mut fx = open_fixture("dialogs", &[("A文档", A_BODY)]);
    let id_a = fx.id_a();

    // 正文输入 → 顶栏“保存中…” → 防抖落盘 → “已保存”。
    fx.click_editor();
    fx.type_text("改动");
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 3);
    assert!(
        all_text_contains(&fx.ctx, "保存中…"),
        "未到点应显示保存中…；现有名字：{:?}",
        names(&fx.ctx)
    );
    fx.wait_save();
    assert!(all_text_contains(&fx.ctx, "已保存"));
    let disk = std::fs::read_to_string(fx.body_file(&id_a)).expect("读正文");
    assert!(disk.contains("改动"), "自动保存应写盘：{disk}");

    // 顶栏“提交” → 提交说明对话框 → 确认提交。
    fx.click_topbar("提交");
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 4);
    assert!(
        all_text_contains(&fx.ctx, "提交说明（可留空）"),
        "提交应打开原有提交说明对话框"
    );
    fx.type_text("S5.5 提交");
    assert_eq!(fx.app.history_ui.commit_message, "S5.5 提交");
    fx.click("确认提交");
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 6);
    assert_eq!(fx.app.history_snapshot.commits.len(), 1, "确认提交后应有 1 条提交");
    assert!(
        !fx.app.commit_button_state().0,
        "提交后无改动时提交按钮禁用"
    );

    // 顶栏“导出” → 原有导出对话框（Esc 关闭）。
    fx.click_topbar("导出");
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 4);
    assert!(all_text_contains(&fx.ctx, "导出 docx"), "应打开导出对话框");
    assert!(node_by_name(&fx.ctx, "确认导出").is_some());
    fx.press_key(Key::Escape);
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 4);
    assert!(node_by_name(&fx.ctx, "确认导出").is_none(), "Esc 应关闭导出对话框");
    assert!(all_text_contains(&fx.ctx, "已保存"));
}

// 9：从项目页返回再进入公文后，写作页外框、滑出面板与属性面板都回到默认关闭状态。
#[test]
fn back_to_project_then_enter_document_resets_frame_state() {
    let mut fx = open_fixture("reset", &[("A文档", A_BODY), ("B文档", B_BODY)]);
    let id_a = fx.id_a();

    // 打开公文滑出面板、右侧历史栏与设置悬浮面板后，按 Esc 先关设置面板（滑出与历史栏
    // 保持不变），再通过顶栏返回项目页：状态全部收起。
    fx.click_narrow("打开公文列表");
    assert_eq!(fx.app.writing_ui.left_panel, Some(LeftPanel::Docs));
    fx.click_topbar("历史");
    assert!(fx.app.writing_ui.history_sidebar_open);
    fx.click_narrow("设置");
    assert!(fx.app.settings_overlay.open);
    fx.press_key(Key::Escape);
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 4);
    assert!(!fx.app.settings_overlay.open, "Esc 应关闭设置悬浮面板");
    assert_eq!(
        fx.app.writing_ui.left_panel,
        Some(LeftPanel::Docs),
        "关闭设置面板不改变滑出面板状态"
    );
    assert!(
        fx.app.writing_ui.history_sidebar_open,
        "关闭设置面板不改变历史栏状态"
    );
    fx.click_topbar("返回项目页");
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 6);
    assert_eq!(fx.app.screen, Screen::Project, "应返回项目页");
    assert_eq!(fx.app.writing_ui.left_panel, None);
    assert!(!fx.app.writing_ui.properties_open);
    assert!(!fx.app.writing_ui.history_sidebar_open);
    assert!(!fx.app.settings_overlay.open);
    assert!(all_text_contains(&fx.ctx, "A文档"), "项目页应列出公文");

    // 从项目页重新打开公文：外框默认关闭，无常驻左栏、无属性面板。
    fx.click("A文档");
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 6);
    assert_eq!(fx.app.screen, Screen::Writing);
    assert_eq!(fx.app.editor.as_ref().unwrap().doc_id, id_a);
    assert_eq!(fx.app.writing_ui.left_panel, None);
    assert!(!fx.app.writing_ui.properties_open);
    assert!(!fx.app.settings_overlay.open);
    assert!(node_by_name(&fx.ctx, "关闭文档属性").is_none());
    assert!(!all_text_contains(&fx.ctx, "文档属性"));
    assert!(node_by_name(&fx.ctx, "关闭滑出面板").is_none());

    // 属性面板、历史栏/面板打开时离开写作页，重置后再次进入也不残留。
    fx.app.writing_ui.properties_open = true;
    fx.app.writing_ui.left_panel = Some(LeftPanel::Docs);
    fx.app.writing_ui.history_sidebar_open = true;
    fx.app.writing_ui.history_panel_open = true;
    fx.app.writing_ui.full_text = Some("旧全文".to_owned());
    fx.app.open_settings_at(SettingsSection::General);
    fx.app.back_to_project().expect("干净状态返回项目页");
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 4);
    assert_eq!(fx.app.screen, Screen::Project);
    assert_eq!(fx.app.writing_ui.left_panel, None);
    assert!(!fx.app.writing_ui.properties_open);
    assert!(!fx.app.writing_ui.history_sidebar_open);
    assert!(!fx.app.writing_ui.history_panel_open);
    assert!(fx.app.writing_ui.full_text.is_none());
    assert!(!fx.app.settings_overlay.open);
    fx.click("A文档");
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 6);
    assert_eq!(fx.app.screen, Screen::Writing);
    assert!(!fx.app.writing_ui.properties_open);
    assert!(!all_text_contains(&fx.ctx, "文档属性"));
    assert!(!fx.app.writing_ui.history_sidebar_open);
    assert!(!fx.app.settings_overlay.open);
}

// 3.7：进入写作页缺少当前公文/编辑会话时显示简短空态，不显示可编辑的假输入框。
#[test]
fn writing_page_without_editor_shows_empty_state_and_returns_to_project() {
    let mut fx = open_fixture("empty", &[("A文档", A_BODY)]);
    fx.app.back_to_project().expect("返回项目页");
    assert_eq!(fx.app.screen, Screen::Project);
    // 测试专用：绕过真实入口直接停在写作页且没有编辑会话。
    fx.app.screen = Screen::Writing;
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 4);
    assert_eq!(fx.app.screen, Screen::Writing);
    assert!(
        all_text_contains(&fx.ctx, "没有可编辑的公文"),
        "缺编辑会话应显示简短空态"
    );
    assert!(all_text_contains(&fx.ctx, "请返回项目页选择一份公文。"));
    assert!(
        nodes(&fx.ctx)
            .iter()
            .all(|node| node.role != Role::MultilineTextInput),
        "空态不得显示可编辑的假输入框"
    );
    let back = node_by_name(&fx.ctx, "返回项目页").expect("空态应有返回项目页按钮");
    fx.click_node(&back);
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 6);
    assert_eq!(fx.app.screen, Screen::Project, "点返回项目页应回项目页");
    assert!(!all_text_contains(&fx.ctx, "没有可编辑的公文"));
}

// Esc 优先级：只关最上层（属性面板 → 滑出面板 → 其他）；遮罩关闭同理。
#[test]
fn escape_closes_only_topmost_layer_property_then_slide() {
    let mut fx = open_fixture("esc-priority", &[("A文档", A_BODY), ("B文档", B_BODY)]);
    fx.click_narrow("打开公文列表");
    assert_eq!(fx.app.writing_ui.left_panel, Some(LeftPanel::Docs));
    fx.click_topbar("属性");
    assert!(fx.app.writing_ui.properties_open, "属性面板应打开");
    assert_eq!(fx.app.writing_ui.left_panel, Some(LeftPanel::Docs));

    // 第一下 Esc 只关属性面板，滑出面板保留。
    fx.press_key(Key::Escape);
    assert!(!fx.app.writing_ui.properties_open, "Esc 应关闭属性面板");
    assert_eq!(
        fx.app.writing_ui.left_panel,
        Some(LeftPanel::Docs),
        "Esc 不应同时关闭滑出面板"
    );
    // 第二下 Esc 才关滑出面板。
    fx.press_key(Key::Escape);
    assert_eq!(fx.app.writing_ui.left_panel, None, "第二下 Esc 关闭滑出面板");

    // 点击属性面板遮罩：也只关属性面板，底层滑出面板保留。
    fx.click_narrow("打开公文列表");
    assert_eq!(fx.app.writing_ui.left_panel, Some(LeftPanel::Docs));
    fx.click_topbar("属性");
    assert!(fx.app.writing_ui.properties_open);
    click_at(&mut fx.ctx, &mut fx.target, &mut fx.app, 20.0, 20.0);
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 4);
    assert!(!fx.app.writing_ui.properties_open, "遮罩应关闭属性面板");
    assert_eq!(
        fx.app.writing_ui.left_panel,
        Some(LeftPanel::Docs),
        "遮罩关闭属性面板不应关闭底层滑出面板"
    );
    fx.press_key(Key::Escape);
    assert_eq!(fx.app.writing_ui.left_panel, None);
}
