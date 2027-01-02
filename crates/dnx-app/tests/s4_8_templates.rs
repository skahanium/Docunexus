//! S4.8 离屏集成测试：字段编辑器白名单控件数量、越界值拒绝保存且文件不变、
//! 切换当前选中模板后实时校验按新模板重算（缺字色带出现）、
//! 新建 → 改字段 → 保存 → 设为默认 → 导出对话框默认选中，以及重命名 / 另存为 / 删除入口。

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::SystemTime;

use cpui::accesskit::Role;
use cpui::{Context, FontSet, Offscreen, Theme};
use dnx_app::export::TemplateChoice;
use dnx_app::project;
use dnx_app::settings::{AppSettings, ThemePreference, load_settings, save_settings};
use dnx_app::ui::SettingsSection;
use dnx_app::ui::theme::Tokens;
use dnx_app::ui::{AppStage, DnxApp, editor};
use dnx_doc::{
    TEMPLATE_RANGES, load_template, save_project_meta, validate_template,
};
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

fn click_named(ctx: &mut Context, target: &mut Offscreen, app: &mut DnxApp, name: &str) {
    let node = node_by_name(ctx, name).unwrap_or_else(|| {
        let names: Vec<String> = nodes(ctx)
            .into_iter()
            .filter(|n| n.role == Role::Button || n.role == Role::TextInput)
            .map(|n| format!("{:?}:{}", n.role, n.name()))
            .collect();
        panic!("可访问性树里应能找到 `{name}`；现有控件：{names:?}");
    });
    assert!(!node.disabled, "`{name}` 应是可点击的，当前处于禁用态");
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
        let dir = std::env::temp_dir().join(format!("dnx-s4_8-{}-{seq}-{tag}", std::process::id()));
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

/// 字体测试环境契约：动态挑覆盖中文且家族名在 GDI 注册显示名里的字体。
fn write_valid_fonts(dir: &TempDir) -> PathBuf {
    let registered = registered_names().expect("GDI 字体枚举应可用");
    let font_path = system_font_files()
        .into_iter()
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

struct Fixture {
    _dir: TempDir,
    templates: PathBuf,
    settings: PathBuf,
    app: DnxApp,
    ctx: Context,
    target: Offscreen,
}

fn open_fixture(tag: &str, body: &str) -> Fixture {
    let dir = TempDir::new(tag);
    let fonts_toml = write_valid_fonts(&dir);
    let settings = dir.join("ui.toml");
    save_settings(&settings, &AppSettings::default()).expect("写 ui.toml");
    let templates = dir.join("templates");
    std::fs::create_dir_all(&templates).expect("建模板库");
    std::fs::write(templates.join("内部稿.toml"), "[page]\nmargin_top_mm = 40\n").expect("写合法模板");
    std::fs::write(templates.join("坏模板.toml"), "[page]\nline_pt = 999\n").expect("写坏模板");

    let root = dir.join("项目");
    project::create_project(&root, "模板测试项目", &settings).expect("建项目");
    save_project_meta(
        &root.join("project.toml"),
        &dnx_doc::ProjectMeta {
            name: Some("模板测试项目".to_owned()),
            title: Some("项目默认标题".to_owned()),
            signature: Some("某某办公室".to_owned()),
            date: Some("2026年12月31日".to_owned()),
            description: None,
            tags: Vec::new(),
        },
    )
    .expect("写项目默认属性");
    let doc_id = project::create_document(&root, "测试公文", SystemTime::now()).expect("建公文");
    std::fs::write(
        root.join("docs").join(&doc_id).join("正文.md"),
        body,
    )
    .unwrap();

    let mut app = DnxApp::new(settings.clone(), fonts_toml, templates.clone());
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
    Fixture {
        _dir: dir,
        templates,
        settings,
        app,
        ctx,
        target,
    }
}

impl Fixture {
    fn frame(&mut self, n: usize) {
        frame_n(&mut self.ctx, &mut self.target, &mut self.app, n);
    }

    fn click(&mut self, name: &str) {
        click_named(&mut self.ctx, &mut self.target, &mut self.app, name);
        self.frame(4);
    }

    fn type_text(&mut self, text: &str) {
        type_text(&mut self.ctx, &mut self.target, &mut self.app, text);
    }

    fn open_templates_subpage(&mut self) {
        self.app.open_settings_at(SettingsSection::Templates);
        self.frame(6);
    }

    fn close_settings(&mut self) {
        click_named(
            &mut self.ctx,
            &mut self.target,
            &mut self.app,
            "关闭设置面板",
        );
        self.frame(4);
        assert!(!self.app.settings_overlay.open, "关闭按钮应关闭设置悬浮面板");
    }

    fn template_file(&self, name: &str) -> PathBuf {
        self.templates.join(format!("{name}.toml"))
    }
}

const CLEAN_BODY: &str = "# 测试公文\n\n各地区、各部门要认真贯彻执行本通知要求。\n";

#[test]
fn field_editor_has_exact_whitelist_control_counts_and_shows_range_and_defaults() {
    let mut fx = open_fixture("whitelist", CLEAN_BODY);
    fx.open_templates_subpage();
    fx.click("编辑:内部稿");
    // 确保当前不在编辑未写盘态：打开的是已有文件“内部稿”。
    fx.frame(4);

    // 右侧内容区独立滚动：模板库字段编辑器很长，逐段滚动内容区收集全部控件与文字
    // （面板高度固定，视口外的控件不进入可访问性树）。
    let mut text_inputs: Vec<(String, Role)> = Vec::new();
    let mut combos: Vec<String> = Vec::new();
    let mut checks: Vec<String> = Vec::new();
    let mut seen_text = std::collections::BTreeSet::new();
    let mut seen_combo = std::collections::BTreeSet::new();
    let mut seen_check = std::collections::BTreeSet::new();
    let mut all_text = std::collections::BTreeSet::new();
    let collect = |ctx: &Context,
                       text_inputs: &mut Vec<(String, Role)>,
                       combos: &mut Vec<String>,
                       checks: &mut Vec<String>,
                       seen_text: &mut std::collections::BTreeSet<String>,
                       seen_combo: &mut std::collections::BTreeSet<String>,
                       seen_check: &mut std::collections::BTreeSet<String>,
                       all_text: &mut std::collections::BTreeSet<String>| {
        for (_, node) in &ctx.accessibility().nodes {
            let Some(bounds) = node.bounds() else { continue };
            if bounds.width() <= 0.0 || bounds.height() <= 0.0 {
                continue;
            }
            let label = node.label().unwrap_or("").to_owned();
            let value = node.value().unwrap_or("").to_owned();
            all_text.insert(format!("{label}\n{value}"));
            match node.role() {
                Role::TextInput if seen_text.insert(label.clone()) => {
                    text_inputs.push((label, node.role()));
                }
                Role::ComboBox if seen_combo.insert(label.clone()) => combos.push(label),
                Role::CheckBox if seen_check.insert(label.clone()) => checks.push(label),
                _ => {}
            }
        }
    };
    collect(
        &fx.ctx,
        &mut text_inputs,
        &mut combos,
        &mut checks,
        &mut seen_text,
        &mut seen_combo,
        &mut seen_check,
        &mut all_text,
    );
    for _ in 0..16 {
        fx.ctx.input.pointer = Some((1030.0, 420.0));
        fx.ctx.input.scroll = 320.0;
        fx.frame(1);
        fx.ctx.input.scroll = 0.0;
        fx.frame(1);
        collect(
            &fx.ctx,
            &mut text_inputs,
            &mut combos,
            &mut checks,
            &mut seen_text,
            &mut seen_combo,
            &mut seen_check,
            &mut all_text,
        );
    }
    fx.ctx.input.pointer = None;

    let numeric_labels: Vec<&str> = TEMPLATE_RANGES.iter().map(|r| r.label).collect();
    let numeric_count = text_inputs
        .iter()
        .filter(|(label, _)| numeric_labels.contains(&label.as_str()))
        .count();
    let text_only: Vec<&str> = text_inputs
        .iter()
        .filter(|(label, _)| !numeric_labels.contains(&label.as_str()))
        .map(|(label, _)| label.as_str())
        .collect();
    assert_eq!(
        numeric_count, 17,
        "17 个数值输入框（17 个 text_input 带数值标签）：{text_inputs:?}"
    );
    assert_eq!(
        text_only.len(),
        6,
        "6 个非数值文本输入框（5 个字体 + 页码格式），实际：{text_only:?}"
    );
    assert_eq!(text_inputs.len(), 23, "数值与文本输入框合计 23 个");
    assert_eq!(combos.len(), 10, "10 个对齐下拉框：{combos:?}");
    assert_eq!(checks.len(), 1, "1 个分节重编页复选框：{checks:?}");

    // 范围与默认值取自 dnx-doc 范围表并显示在界面上（不手抄）。
    for range in TEMPLATE_RANGES {
        let needle = format!(
            "范围 {} ~ {} {} · 默认 ",
            range.min, range.max, range.unit
        );
        assert!(
            all_text.iter().any(|text| text.contains(&needle)),
            "界面应显示 {} 的范围提示 `{}`",
            range.label,
            needle
        );
    }

    // 已填越界值的输入框带 aria-invalid / 错误态（cpui Field::error → invalid 标记）。
    if let Some(form) = fx.app.templates_ui.form.as_mut() {
        form.line_pt = "99".to_owned();
    }
    fx.frame(3);
    // 滚回内容区顶部，再逐段向下找到“行距”输入框并在可见时检查错误态。
    fx.ctx.input.pointer = Some((1030.0, 420.0));
    fx.ctx.input.scroll = -4000.0;
    fx.frame(1);
    fx.ctx.input.scroll = 0.0;
    fx.frame(1);
    let mut line_invalid = None;
    for step in 0..24 {
        for (_, node) in &fx.ctx.accessibility().nodes {
            if node.label().unwrap_or("") == "行距" && node.bounds().is_some() {
                line_invalid = Some(node.invalid().is_some());
            }
        }
        if line_invalid.is_some() {
            break;
        }
        if step + 1 < 24 {
            fx.ctx.input.pointer = Some((1030.0, 420.0));
            fx.ctx.input.scroll = 220.0;
            fx.frame(1);
            fx.ctx.input.scroll = 0.0;
            fx.frame(1);
        }
    }
    fx.ctx.input.pointer = None;
    assert_eq!(
        line_invalid,
        Some(true),
        "越界值输入框应处于错误态（滚动内容区后应能找到行距输入框）"
    );
}

#[test]
fn out_of_range_value_shows_error_and_leaves_template_file_byte_identical() {
    let mut fx = open_fixture("refuse-save", CLEAN_BODY);
    let template_path = fx.template_file("内部稿");
    let before = std::fs::read(&template_path).unwrap();

    fx.open_templates_subpage();
    fx.click("编辑:内部稿");
    fx.frame(3);
    // 直接改内存输入（模拟输入后的状态）+ 再补真实键盘输入一次，覆盖两种路径。
    if let Some(form) = fx.app.templates_ui.form.as_mut() {
        form.footer_mm = "40".to_owned(); // 等于下边距（默认 35）也不行，页脚距须严格小于下边距
    }
    fx.frame(3);
    click_named(&mut fx.ctx, &mut fx.target, &mut fx.app, "保存模板字段");
    fx.frame(6);

    assert!(
        all_text_contains(&fx.ctx, "footer_mm"),
        "界面应逐条显示校验不通过的原因（含 footer_mm）"
    );
    assert_eq!(
        std::fs::read(&template_path).unwrap(),
        before,
        "拒绝保存后磁盘上的模板文件必须逐字节不变"
    );

    // 再走真实键盘输入一条越界数值（行距填 999）。
    let line_node = node_by_name(&fx.ctx, "行距").expect("行距输入框可见或可定位");
    let (x, y) = line_node.center();
    click_at(&mut fx.ctx, &mut fx.target, &mut fx.app, x, y);
    fx.ctx.input.keys.push(cpui::Key::SelectAll);
    fx.ctx.frame(&mut fx.target, &mut fx.app);
    fx.ctx.input.keys.clear();
    fx.type_text("999");
    click_named(&mut fx.ctx, &mut fx.target, &mut fx.app, "保存模板字段");
    fx.frame(6);
    assert!(
        all_text_contains(&fx.ctx, "999") || all_text_contains(&fx.ctx, "line_pt"),
        "行距越界原因也应显示出来"
    );
    assert_eq!(std::fs::read(&template_path).unwrap(), before);
}

/// 在系统已安装字体里找一个“已注册的家族名、与基础仿宋不同、且不含字符 `ch`”的字体。
fn find_font_missing_char(base: &LoadedFont, ch: char) -> String {
    assert!(base.covers(ch), "基础字体必须覆盖测试字符");
    let registered = registered_names().expect("GDI 字体枚举应可用");
    let base_names = base.family_names();
    for path in system_font_files() {
        let Ok(font) = LoadedFont::open(&path) else {
            continue;
        };
        if font.covers(ch) {
            continue;
        }
        for name in font.family_names() {
            if base_names.iter().any(|b| b.eq_ignore_ascii_case(name)) {
                continue;
            }
            if registered.iter().any(|r| r.eq_ignore_ascii_case(name)) {
                // 确认这个名字能被加载并通过模板字体校验。
                let template = dnx_core::Template {
                    fonts: Some(dnx_core::TemplateFonts {
                        fang_song: Some(name.clone()),
                        ..Default::default()
                    }),
                    ..Default::default()
                };
                if validate_template(&template).is_empty() {
                    return name.clone();
                }
            }
        }
    }
    panic!("找不到不含字符 {ch} 且已注册的其它字体");
}

#[test]
fn switching_selected_template_forces_recompute_and_shows_missing_glyph_band() {
    // 先找基础字体以确定一个它覆盖的字符；字符“正”在常用中文字体里覆盖、西文字体里常缺。
    let ch = '正';
    let body = format!("{ch}{ch}{ch}\n");
    let mut fx = open_fixture("switch-band", &body);

    let base_loaded = fx.app.fonts.as_ref().unwrap().font(dnx_core::FontRole::FangSong).clone();
    let other_family = find_font_missing_char(&base_loaded, ch);
    let special_toml = fx.template_file("缺字稿");
    std::fs::write(
        &special_toml,
        format!("[fonts]\nfang_song = '{other_family}'\n"),
    )
    .unwrap();

    // 打开抽屉模板子页并刷新列表，确认新模板可用。
    fx.app.templates_ui.refreshed_once = true;
    fx.open_templates_subpage();
    assert!(special_toml.is_file());

    // 切换前：内置默认模板下无正文色带。
    let tokens = Tokens::for_preference(ThemePreference::Light);
    fx.frame(4);
    let session = fx.app.editor.as_ref().unwrap();
    assert!(session.draft.spec.line_pt > 0.0);
    assert_eq!(
        editor::band_plan(session, &tokens).len(),
        0,
        "切换前基础字体覆盖所有字符，不应有色带：{:?}",
        session.draft.diagnostics
    );
    let count_before = session.draft.compute_count;

    // 通过模板子页“设为默认”切换当前选中模板：按规范应强制实时校验重算。
    click_named(
        &mut fx.ctx,
        &mut fx.target,
        &mut fx.app,
        "设为默认:缺字稿",
    );
    fx.frame(8);

    assert_eq!(fx.app.current_template, TemplateChoice::Named("缺字稿".to_owned()));
    assert_eq!(
        load_settings(&fx.settings).unwrap().default_template.as_deref(),
        Some("缺字稿")
    );
    let session = fx.app.editor.as_ref().unwrap();
    assert!(
        session.draft.compute_count > count_before,
        "切换模板后编辑器缓存必须强制重算（{count_before} -> {}）",
        session.draft.compute_count
    );
    let bands = editor::band_plan(session, &tokens);
    assert!(
        !bands.is_empty(),
        "新模板把仿宋换成不含「{ch}」的字体后，正文应出现缺字色带；诊断：{:?}",
        session.draft.diagnostics
    );

    // 关闭设置面板回到写作页；打开导出对话框：默认选项应已随设为默认更新成“缺字稿”。
    fx.close_settings();
    click_named(&mut fx.ctx, &mut fx.target, &mut fx.app, "导出");
    fx.frame(5);
    assert_eq!(
        fx.app.export_ui.selected,
        TemplateChoice::Named("缺字稿".to_owned())
    );
    assert!(fx.app.export_ui.options.iter().any(|o| o.label == "缺字稿"));
}

#[test]
fn full_acceptance_flow_create_edit_save_set_default_and_open_export_dialog() {
    let mut fx = open_fixture("acceptance", CLEAN_BODY);
    fx.open_templates_subpage();

    // 1. 新建：输入名字后点“开始编辑”，此时磁盘上还没有模板文件。
    fx.click("新建模板按钮");
    click_named(&mut fx.ctx, &mut fx.target, &mut fx.app, "模板名称输入");
    fx.type_text("我的规范稿");
    click_named(&mut fx.ctx, &mut fx.target, &mut fx.app, "确认模板名称");
    fx.frame(6);

    assert!(
        !fx.template_file("我的规范稿").exists(),
        "新建对话框确认后只进入编辑态，尚未写盘"
    );
    assert!(fx.app.templates_ui.form.is_some());

    // 2. 修改白名单字段（行距改为 30）并点“保存”。
    if let Some(form) = fx.app.templates_ui.form.as_mut() {
        form.line_pt = "30".to_owned();
    }
    click_named(&mut fx.ctx, &mut fx.target, &mut fx.app, "保存模板字段");
    fx.frame(6);
    let path = fx.template_file("我的规范稿");
    assert!(path.is_file(), "点保存后模板文件应已写盘");
    let loaded = load_template(&path).unwrap();
    assert_eq!(loaded.page.as_ref().unwrap().line_pt, Some(30.0));

    // 3. 设为默认：写入 ui.toml，并更新当前选中模板与导出下拉选项。
    click_named(&mut fx.ctx, &mut fx.target, &mut fx.app, "设为默认:我的规范稿");
    fx.frame(6);
    assert_eq!(
        load_settings(&fx.settings).unwrap().default_template.as_deref(),
        Some("我的规范稿")
    );
    assert_eq!(
        fx.app.current_template,
        TemplateChoice::Named("我的规范稿".to_owned())
    );

    // 4. 关闭设置面板回到写作页；打开导出对话框：列表里有它且默认选中它。
    fx.close_settings();
    click_named(&mut fx.ctx, &mut fx.target, &mut fx.app, "导出");
    fx.frame(5);
    assert_eq!(
        fx.app.export_ui.selected,
        TemplateChoice::Named("我的规范稿".to_owned())
    );
    assert!(fx.app.export_ui.options.iter().any(|o| o.label == "我的规范稿"));
    assert!(all_text_contains(&fx.ctx, "我的规范稿"));
}

#[test]
fn rename_and_delete_and_save_as_work_from_template_subpage() {
    let mut fx = open_fixture("ops", CLEAN_BODY);
    fx.open_templates_subpage();

    // 先把“内部稿”设为默认，再重命名它 → ui.toml 的 default_template 跟着变。
    click_named(&mut fx.ctx, &mut fx.target, &mut fx.app, "设为默认:内部稿");
    fx.frame(4);
    click_named(&mut fx.ctx, &mut fx.target, &mut fx.app, "重命名:内部稿");
    fx.frame(3);
    // 名称输入框预填原名，全选替换。
    click_named(&mut fx.ctx, &mut fx.target, &mut fx.app, "模板名称输入");
    fx.ctx.input.keys.push(cpui::Key::SelectAll);
    fx.ctx.frame(&mut fx.target, &mut fx.app);
    fx.ctx.input.keys.clear();
    fx.type_text("新名字稿");
    click_named(&mut fx.ctx, &mut fx.target, &mut fx.app, "确认模板名称");
    fx.frame(6);

    assert!(!fx.template_file("内部稿").exists());
    assert!(fx.template_file("新名字稿").is_file());
    assert_eq!(
        load_settings(&fx.settings).unwrap().default_template.as_deref(),
        Some("新名字稿")
    );

    // 编辑后另存为第三个名字（立即写盘）。
    click_named(&mut fx.ctx, &mut fx.target, &mut fx.app, "编辑:新名字稿");
    fx.frame(3);
    click_named(&mut fx.ctx, &mut fx.target, &mut fx.app, "另存当前表单");
    fx.frame(3);
    click_named(&mut fx.ctx, &mut fx.target, &mut fx.app, "模板名称输入");
    fx.type_text("另存副本");
    click_named(&mut fx.ctx, &mut fx.target, &mut fx.app, "确认模板名称");
    fx.frame(6);
    assert!(fx.template_file("另存副本").is_file(), "另存为应立即写盘新文件");

    // 删除默认模板（带 alert_dialog 确认）→ default_template 被清掉。
    click_named(&mut fx.ctx, &mut fx.target, &mut fx.app, "删除:新名字稿");
    fx.frame(3);
    click_named(&mut fx.ctx, &mut fx.target, &mut fx.app, "确认删除");
    fx.frame(6);
    assert!(!fx.template_file("新名字稿").exists());
    assert_eq!(load_settings(&fx.settings).unwrap().default_template, None);

    // 不合法模板行没有“设为默认”，有“编辑后保存”与“删除”。
    assert!(node_by_name(&fx.ctx, "设为默认:坏模板").is_none());
    assert!(node_by_name(&fx.ctx, "编辑:坏模板").is_some());
    assert!(node_by_name(&fx.ctx, "重命名:坏模板").is_none());
}

#[test]
fn export_dialog_template_selection_drives_editor_spec_and_recompute() {
    let mut fx = open_fixture("export-select", CLEAN_BODY);
    let margin_before = fx.app.editor.as_ref().unwrap().draft.spec.page.margin_top_mm;
    assert!((margin_before - 37.0).abs() < 1e-6, "初始用内置默认 37 mm");
    let compute_before = fx.app.editor.as_ref().unwrap().draft.compute_count;

    click_named(&mut fx.ctx, &mut fx.target, &mut fx.app, "导出");
    fx.frame(5);
    click_named(&mut fx.ctx, &mut fx.target, &mut fx.app, "导出模板");
    fx.frame(4);
    // 下拉弹出选项的名字是“内部稿”。
    let option = nodes(&fx.ctx)
        .into_iter()
        .find(|n| n.label == "内部稿" || n.value == "内部稿")
        .expect("下拉里应出现“内部稿”选项");
    let (x, y) = option.center();
    click_at(&mut fx.ctx, &mut fx.target, &mut fx.app, x, y);
    fx.frame(8);

    assert_eq!(
        fx.app.current_template,
        TemplateChoice::Named("内部稿".to_owned())
    );
    assert!(
        (fx.app.editor.as_ref().unwrap().draft.spec.page.margin_top_mm - 40.0).abs() < 1e-6,
        "编辑器实时校验应改用内部稿的上边距 40 mm"
    );
    assert!(fx.app.editor.as_ref().unwrap().draft.compute_count > compute_before);
    // 模板只影响导出与实时校验，不触发提交、不影响属性与历史。
    assert!(fx.app.editor.as_ref().unwrap().doc_meta.title.as_deref() == Some("测试公文"));
}
