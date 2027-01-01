//! S4.5 离屏集成测试：属性页字段行（继承 / 勾选预填 / 不可编辑）、属性防抖保存与保存后
//! 重新校验、属性保存不破坏编辑器撤销历史、设置抽屉项目分区与项目名刷新、空标题错误态。

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime};

use cpui::accesskit::Role;
use cpui::{Context, FontSet, Key, Offscreen, Theme};
use dnx_app::autosave::SaveState;
use dnx_app::project;
use dnx_app::ui::sidebar::UNTITLED_DOC_LABEL;
use dnx_app::ui::{AppStage, DnxApp, Screen};
use dnx_core::FontRole;
use dnx_doc::{ProjectMeta, load_doc_meta, save_project_meta};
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
    disabled: bool,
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
                disabled: node.is_disabled(),
            })
        })
        .collect()
}

/// 按名字精确找一个节点：按钮 / 复选框 / 输入框的名字在 `label`，纯文本节点的名字在 `value`。
fn node_by_name(ctx: &Context, name: &str) -> Option<NodeView> {
    nodes(ctx)
        .into_iter()
        .find(|node| node.label == name || node.value == name)
}

fn find_exact_text_rect(ctx: &Context, exact: &str) -> Option<(f32, f32, f32, f32)> {
    node_by_name(ctx, exact).map(|node| (node.x, node.y, node.x + node.w, node.y + node.h))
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
        let names: Vec<String> = nodes(ctx)
            .into_iter()
            .flat_map(|node| [node.label, node.value])
            .filter(|name| !name.is_empty())
            .collect();
        panic!("可访问性树里应能找到 `{exact}`；现有名字：{names:?}");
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
        let dir = std::env::temp_dir().join(format!("dnx-s4_5-{}-{seq}-{tag}", std::process::id()));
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
    doc_id: String,
    app: DnxApp,
    ctx: Context,
    target: Offscreen,
}

fn open_fixture(tag: &str, body: &str, project_meta: ProjectMeta) -> Fixture {
    let dir = TempDir::new(tag);
    let fonts_toml = write_valid_fonts(&dir);
    let settings = dir.join("ui.toml");
    let root = dir.join("项目");
    project::create_project(&root, "测试项目", &settings).expect("建项目");
    save_project_meta(&root.join("project.toml"), &project_meta).expect("写项目默认属性");
    let doc_id = project::create_document(&root, "测试公文", SystemTime::now()).expect("建公文");
    std::fs::write(body_path(&root, &doc_id), body).unwrap();

    let mut app = DnxApp::new(settings, fonts_toml, dir.join("templates"));
    assert_eq!(app.stage, AppStage::Shell);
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
    assert!(app.editor.is_some(), "打开项目后应加载公文到编辑会话");
    assert_eq!(app.editor.as_ref().unwrap().doc_id, doc_id);
    Fixture {
        _dir: dir,
        root,
        doc_id,
        app,
        ctx,
        target,
    }
}

impl Fixture {
    fn buffer(&self) -> String {
        self.app.editor.as_ref().expect("编辑会话").draft.buffer.clone()
    }

    fn attr_file(&self) -> PathBuf {
        attr_path(&self.root, &self.doc_id)
    }

    fn project_toml(&self) -> PathBuf {
        self.root.join("project.toml")
    }

    /// S5.5：文档属性改为顶栏“属性”按钮打开的悬浮面板。
    fn open_attributes(&mut self) {
        click_text(&mut self.ctx, &mut self.target, &mut self.app, "属性");
        frame_n(&mut self.ctx, &mut self.target, &mut self.app, 4);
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
    }

    fn click_node(&mut self, node: &NodeView) {
        let (x, y) = node.center();
        click_at(&mut self.ctx, &mut self.target, &mut self.app, x, y);
    }

    fn wait_save_frame(&mut self) {
        std::thread::sleep(Duration::from_millis(450));
        frame_n(&mut self.ctx, &mut self.target, &mut self.app, 3);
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

#[test]
fn inherited_signature_shows_caption_disabled_input_and_prefills_when_checked() {
    let mut fx = open_fixture("inherited", "正文", project_defaults());
    fx.open_attributes();

    assert!(
        all_text_contains(&fx.ctx, "继承自项目默认：某某办公室"),
        "未勾选署名应显示继承自项目默认的值"
    );
    let input = node_by_name(&fx.ctx, "署名（文档级）").expect("应能找到署名输入框");
    assert_eq!(input.role, Role::TextInput);
    assert!(input.disabled, "未勾选时署名输入框不可编辑");
    assert_eq!(input.value, "", "未勾选时输入框不显示文档级值");

    let boxes = attribute_checkboxes(&fx.ctx);
    assert_eq!(boxes.len(), 3, "三个属性字段各有一个复选框");
    fx.click_node(&boxes[1]);
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 4);

    let session = fx.app.editor.as_ref().unwrap();
    assert_eq!(
        session.doc_meta.signature.as_deref(),
        Some("某某办公室"),
        "勾选后预填当前生效值"
    );
    let input = node_by_name(&fx.ctx, "署名（文档级）").expect("应能找到署名输入框");
    assert!(!input.disabled, "勾选后输入框可编辑");
    assert_eq!(input.value, "某某办公室", "输入框预填继承的值");
    assert!(
        !all_text_contains(&fx.ctx, "继承自项目默认：某某办公室"),
        "勾选后不再显示继承说明"
    );
    assert!(matches!(
        session.meta_save_state(),
        SaveState::Pending { .. }
    ));
}

#[test]
fn editing_date_saves_after_debounce_and_recomputes_validation_with_missing_char_warning() {
    let mut fx = open_fixture("date-save", "# 标题\n\n正文", project_defaults());
    fx.open_attributes();

    // 缺字字符：测试字体未覆盖的扩展 B 区字符（逐码点找，不依赖具体字体）。
    let fonts = fx.app.fonts.as_ref().expect("字体集已加载");
    let missing = (0x20000u32..=0x2A6DFu32)
        .filter_map(char::from_u32)
        .find(|ch| !fonts.font(FontRole::FangSong).covers(*ch))
        .expect("测试字体应存在未覆盖的扩展 B 字符");
    let date = format!("2026年{missing}日");

    let boxes = attribute_checkboxes(&fx.ctx);
    fx.click_node(&boxes[2]);
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 4);
    let input = node_by_name(&fx.ctx, "成文日期（文档级）").expect("应能找到成文日期输入框");
    assert!(!input.disabled, "勾选后成文日期输入框可编辑");
    fx.click_node(&input);
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 2);
    fx.type_text(&date);
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 3);

    {
        let session = fx.app.editor.as_ref().unwrap();
        assert_eq!(session.doc_meta.date.as_deref(), Some(date.as_str()));
        assert!(
            matches!(session.meta_save_state(), SaveState::Pending { .. }),
            "输入后进入待保存"
        );
        assert!(
            session.draft.diagnostics.iter().all(|d| !d.message.contains("成文日期：")),
            "落盘前生效属性尚未变化，不应出现日期缺字诊断"
        );
    }
    let before_compute = fx.app.editor.as_ref().unwrap().draft.compute_count;

    fx.wait_save_frame();

    let text = std::fs::read_to_string(fx.attr_file()).unwrap();
    assert!(
        text.contains(&format!("date = \"{date}\"")),
        "磁盘上的 属性.toml 应含输入的 date：{text}"
    );
    let session = fx.app.editor.as_ref().unwrap();
    assert_eq!(
        load_doc_meta(&fx.attr_file()).unwrap().date.as_deref(),
        Some(date.as_str())
    );
    assert_eq!(session.meta_save_state(), &SaveState::Clean);
    assert_eq!(session.meta.date.as_deref(), Some(date.as_str()), "生效属性已重新合并");
    assert!(
        session.draft.compute_count > before_compute,
        "属性保存后应强制重算缓存一次"
    );
    assert!(
        session
            .draft
            .diagnostics
            .iter()
            .any(|d| d.message.starts_with("成文日期：") && d.message.contains("缺字")),
        "校验应报日期缺字警告：{:?}",
        session.draft.diagnostics
    );
    // S5.5：属性面板是模态悬浮层，先关闭再核对写作页状态栏与保存状态。
    click_text(&mut fx.ctx, &mut fx.target, &mut fx.app, "关闭文档属性");
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 4);
    assert!(!fx.app.writing_ui.properties_open, "点 × 应关闭属性面板");
    assert!(
        all_text_contains(&fx.ctx, "成文日期：") && all_text_contains(&fx.ctx, "缺字"),
        "状态栏应显示缺字诊断"
    );
    assert!(
        fx.attr_file().with_extension("toml.bak").exists(),
        "覆盖保存前应留 属性.toml.bak"
    );
    assert!(all_text_contains(&fx.ctx, "已保存"));
}

#[test]
fn attribute_save_keeps_editor_undo_history() {
    let mut fx = open_fixture("undo", "初始正文", project_defaults());
    // 输入正文（一个撤销步）
    click_at(&mut fx.ctx, &mut fx.target, &mut fx.app, 600.0, 620.0);
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 2);
    fx.type_text("改动");
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 2);
    assert_eq!(fx.buffer(), "初始正文改动");

    // 打开属性悬浮面板，勾选成文日期并输入文字，等待到点保存属性
    fx.open_attributes();
    let boxes = attribute_checkboxes(&fx.ctx);
    fx.click_node(&boxes[2]);
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 4);
    let input = node_by_name(&fx.ctx, "成文日期（文档级）").expect("应能找到成文日期输入框");
    fx.click_node(&input);
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 2);
    fx.type_text("2026年1月1日");
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 3);
    fx.wait_save_frame();
    assert!(
        std::fs::read_to_string(fx.attr_file())
            .unwrap()
            .contains("date = \"2026年1月1日\"")
    );
    assert_eq!(fx.app.editor.as_ref().unwrap().meta_save_state(), &SaveState::Clean);

    // S5.5：属性面板是模态悬浮层，先点 × 关闭，再回编辑器让正文获得焦点，
    // 注入 Undo：正文回退到输入之前，撤销历史仍在（C-49）。
    click_text(&mut fx.ctx, &mut fx.target, &mut fx.app, "关闭文档属性");
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 4);
    assert!(!fx.app.writing_ui.properties_open, "点 × 应关闭属性面板");
    let textarea = node_by_name(&fx.ctx, "初始正文改动")
        .or_else(|| {
            nodes(&fx.ctx)
                .into_iter()
                .find(|n| n.role == Role::MultilineTextInput)
        })
        .expect("应能找到编辑区");
    fx.click_node(&textarea);
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 3);
    fx.press_key(Key::Undo);
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 4);
    assert_eq!(
        fx.buffer(),
        "初始正文",
        "属性保存后编辑器的撤销历史仍在，Undo 应回退正文输入"
    );
    // 属性草稿不受 Undo 影响。
    assert_eq!(
        fx.app.editor.as_ref().unwrap().doc_meta.date.as_deref(),
        Some("2026年1月1日")
    );
}

#[test]
fn project_settings_dialog_saves_defaults_refreshes_project_name_and_inherited_caption() {
    let mut fx = open_fixture("project-settings", "正文", project_defaults());
    // S5.4：项目级属性入口迁到项目页顶部“项目设置”，旧设置抽屉不再有项目分区。
    fx.app.back_to_project().expect("返回项目页");
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 6);
    assert_eq!(fx.app.screen, Screen::Project);
    click_text(&mut fx.ctx, &mut fx.target, &mut fx.app, "项目设置");
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 4);
    for label in ["项目名称", "说明", "标签", "默认标题", "默认署名", "默认成文日期"] {
        assert!(
            all_text_contains(&fx.ctx, label),
            "项目设置对话框应显示 `{label}`"
        );
    }

    // 修改默认署名
    let signature_input = node_by_name(&fx.ctx, "默认署名").expect("默认署名输入框");
    assert_eq!(signature_input.role, Role::TextInput);
    fx.click_node(&signature_input);
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 2);
    fx.press_key(Key::End);
    fx.type_text("（新）");
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 3);
    assert!(
        matches!(
            fx.app.project_attrs.as_ref().unwrap().save_state(),
            SaveState::Pending { .. }
        ),
        "修改项目默认后进入防抖待保存"
    );
    fx.wait_save_frame();
    let project_text = std::fs::read_to_string(fx.project_toml()).unwrap();
    assert!(
        project_text.contains("signature = \"某某办公室（新）\""),
        "{project_text}"
    );
    assert!(
        fx.project_toml().with_extension("toml.bak").exists(),
        "保存项目属性前留 project.toml.bak"
    );
    assert_eq!(
        fx.app.project_attrs.as_ref().unwrap().save_state(),
        &SaveState::Clean
    );

    // 关闭项目设置，从项目页重新打开该公文，切回属性页：应显示新的项目默认值。
    click_text(&mut fx.ctx, &mut fx.target, &mut fx.app, "关闭");
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 4);
    assert!(!fx.app.project_page.settings_open, "关闭前 flush 成功后对话框关闭");
    click_text(&mut fx.ctx, &mut fx.target, &mut fx.app, "测试公文");
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 6);
    assert_eq!(fx.app.screen, Screen::Writing);
    fx.open_attributes();
    assert!(
        all_text_contains(&fx.ctx, "继承自项目默认：某某办公室（新）"),
        "项目默认保存后属性页继承说明应更新"
    );

    // 返回项目页修改项目名称：保存后项目页与外壳项目名刷新。
    fx.app.back_to_project().expect("返回项目页");
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 6);
    click_text(&mut fx.ctx, &mut fx.target, &mut fx.app, "项目设置");
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 4);
    let name_input = node_by_name(&fx.ctx, "项目名称").expect("项目名称输入框");
    fx.click_node(&name_input);
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 2);
    fx.press_key(Key::End);
    fx.type_text("改名");
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 3);
    fx.wait_save_frame();
    assert_eq!(fx.app.workspace.as_ref().unwrap().name, "测试项目改名");
    assert_eq!(fx.app.shell.project_name.as_deref(), Some("测试项目改名"));
    assert!(
        all_text_contains(&fx.ctx, "测试项目改名"),
        "项目页头部项目名应刷新"
    );
    assert!(
        std::fs::read_to_string(fx.project_toml())
            .unwrap()
            .contains("name = \"测试项目改名\"")
    );
}

#[test]
fn empty_effective_title_shows_error_caption_but_still_saves_meta() {
    let mut fx = open_fixture("empty-title", "正文", project_defaults());
    fx.open_attributes();
    // 清空文档级标题（有效标题 = 文档级空串，不再回落项目默认）。
    let session = fx.app.editor.as_mut().unwrap();
    session.doc_meta.title = Some(String::new());
    session.mark_meta_dirty(Instant::now());
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 4);

    assert!(
        all_text_contains(&fx.ctx, "标题为空，导出时会被拒绝"),
        "有效标题为空时输入框下方应显示错误说明"
    );
    fx.wait_save_frame();
    let text = std::fs::read_to_string(fx.attr_file()).unwrap();
    assert!(
        text.contains("title = \"\""),
        "字段不完整不阻止保存：应照常写出 title = \"\"：{text}"
    );
    assert_eq!(
        load_doc_meta(&fx.attr_file()).unwrap().title,
        Some(String::new())
    );
    assert_eq!(
        fx.app.editor.as_ref().unwrap().meta_save_state(),
        &SaveState::Clean
    );
    assert!(
        all_text_contains(&fx.ctx, "标题为空，导出时会被拒绝"),
        "保存后错误说明仍在"
    );
}

#[test]
fn cleared_title_stays_openable_and_listed_after_switching_documents() {
    let dir = TempDir::new("title-reopen");
    let fonts_toml = write_valid_fonts(&dir);
    let settings = dir.join("ui.toml");
    let root = dir.join("项目");
    project::create_project(&root, "标题项目", &settings).unwrap();
    save_project_meta(&root.join("project.toml"), &project_defaults()).unwrap();
    let id_a = project::create_document(&root, "A文档", SystemTime::now()).unwrap();
    let id_b = project::create_document(&root, "B文档", SystemTime::now()).unwrap();
    std::fs::write(body_path(&root, &id_a), "甲正文").unwrap();
    std::fs::write(body_path(&root, &id_b), "乙正文").unwrap();

    let mut app = DnxApp::new(settings, fonts_toml, dir.join("templates"));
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
    assert_eq!(app.editor.as_ref().unwrap().doc_id, id_a);

    // 清空文档级标题并等自动保存落盘（字段不完整不阻止保存）。
    {
        let session = app.editor.as_mut().unwrap();
        session.doc_meta.title = Some(String::new());
        session.mark_meta_dirty(Instant::now());
    }
    std::thread::sleep(Duration::from_millis(450));
    frame_n(&mut ctx, &mut target, &mut app, 3);
    assert!(
        std::fs::read_to_string(attr_path(&root, &id_a))
            .unwrap()
            .contains("title = \"\""),
        "清空标题应照常写盘"
    );

    // 切到 B 再切回 A：清空标题的公文必须仍能打开，否则作者没有入口把标题补回来。
    // S5.5：公文列表改为窄栏“公文”打开的左侧滑出面板。
    click_text(&mut ctx, &mut target, &mut app, "打开公文列表");
    frame_n(&mut ctx, &mut target, &mut app, 4);
    click_text(&mut ctx, &mut target, &mut app, "B文档");
    frame_n(&mut ctx, &mut target, &mut app, 6);
    assert_eq!(app.editor.as_ref().unwrap().doc_id, id_b);
    assert!(
        app.writing_ui.left_panel.is_none(),
        "切换公文成功后滑出面板应关闭"
    );

    click_text(&mut ctx, &mut target, &mut app, "打开公文列表");
    frame_n(&mut ctx, &mut target, &mut app, 4);
    assert!(
        all_text_contains(&ctx, UNTITLED_DOC_LABEL),
        "公文列表应把空标题公文显示为占位文案而不是损坏条目"
    );
    click_text(&mut ctx, &mut target, &mut app, UNTITLED_DOC_LABEL);
    frame_n(&mut ctx, &mut target, &mut app, 6);
    let session = app
        .editor
        .as_ref()
        .expect("清空标题的公文应仍能在应用里打开");
    assert_eq!(session.doc_id, id_a);
    assert_eq!(session.meta.title, "");
    assert_eq!(session.doc_meta.title, Some(String::new()));
    assert!(
        !app.sidebar_state.status_bar.contains("打开公文失败"),
        "不应报打开失败：{}",
        app.sidebar_state.status_bar
    );

    // 属性面板仍给出错误说明，作者可以在这里把标题补回来。
    click_text(&mut ctx, &mut target, &mut app, "属性");
    frame_n(&mut ctx, &mut target, &mut app, 4);
    assert!(all_text_contains(&ctx, "标题为空，导出时会被拒绝"));
}

#[test]
fn whitespace_only_title_is_not_reported_as_export_rejected() {
    let mut fx = open_fixture("whitespace-title", "正文", project_defaults());
    fx.open_attributes();
    {
        let session = fx.app.editor.as_mut().unwrap();
        session.doc_meta.title = Some("   ".to_owned());
        session.mark_meta_dirty(Instant::now());
    }
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 4);
    assert!(
        !all_text_contains(&fx.ctx, "标题为空，导出时会被拒绝"),
        "管线层只拒绝空串标题，纯空白标题不应谎报导出被拒"
    );
}
