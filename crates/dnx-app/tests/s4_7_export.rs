//! S4.7 离屏集成测试：导出对话框（模板下拉、打开即校验、error 时禁用并列出全部诊断）、
//! 导出成功后的待补要素清单、写盘失败不留半截文件、历史版本另存为 docx。

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::SystemTime;

use cpui::{Context, FontSet, Offscreen, Theme};
use dnx_app::export::TemplateChoice;
use dnx_app::project;
use dnx_app::settings::{AppSettings, ThemePreference, save_settings};
use dnx_app::ui::export::MISSING_ITEMS;
use dnx_app::ui::DnxApp;
use dnx_doc::save_project_meta;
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
                x: bounds.x0 as f32,
                y: bounds.y0 as f32,
                w: bounds.width() as f32,
                h: bounds.height() as f32,
                disabled: node.is_disabled(),
            })
        })
        .collect()
}

/// 按名字精确找一个节点：按钮 / 输入框的名字在 `label`，纯文本节点的名字在 `value`。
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

fn click_text(ctx: &mut Context, target: &mut Offscreen, app: &mut DnxApp, exact: &str) {
    let node = node_by_name(ctx, exact).unwrap_or_else(|| {
        let names: Vec<String> = nodes(ctx)
            .into_iter()
            .map(|node| node.name().to_owned())
            .filter(|name| !name.is_empty())
            .collect();
        panic!("可访问性树里应能找到 `{exact}`；现有名字：{names:?}");
    });
    let (x, y) = node.center();
    click_at(ctx, target, app, x, y);
}

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let seq = SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("dnx-s4_7-{}-{seq}-{tag}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn join(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        // 外部核对入口：设置 `DNX_KEEP_FIXTURE=1` 时保留夹具目录并打印路径，
        // 供 `dnx-cli export-docx` 字节对照与 Word 打开核对在进程外使用。
        if std::env::var_os("DNX_KEEP_FIXTURE").is_some() {
            eprintln!("保留夹具目录（DNX_KEEP_FIXTURE）：{}", self.0.display());
            return;
        }
        std::fs::remove_dir_all(&self.0).ok();
    }
}

/// 字体测试环境契约：扫描系统与用户字体目录，动态挑覆盖中文且家族名在注册显示名里的字体。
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

struct Fixture {
    dir: TempDir,
    root: PathBuf,
    doc_id: String,
    app: DnxApp,
    ctx: Context,
    target: Offscreen,
}

/// 建夹具：`templates` 里放一个合法模板与一个不合法模板；`default_template` 写进 `ui.toml`。
fn open_fixture(tag: &str, body: &str, default_template: Option<&str>) -> Fixture {
    let dir = TempDir::new(tag);
    let fonts_toml = write_valid_fonts(&dir);
    let settings = dir.join("ui.toml");
    save_settings(
        &settings,
        &AppSettings {
            theme: ThemePreference::Light,
            font_guide_dismissed: false,
            default_template: default_template.map(str::to_owned),
            last_project: None,
        },
    )
    .expect("写 ui.toml");
    let templates = dir.join("templates");
    std::fs::create_dir_all(&templates).expect("建模板库");
    std::fs::write(
        templates.join("内部稿.toml"),
        "[page]\nmargin_top_mm = 40\n",
    )
    .expect("写合法模板");
    std::fs::write(
        templates.join("坏模板.toml"),
        "[page]\nline_pt = 999\n",
    )
    .expect("写不合法模板");

    let root = dir.join("项目");
    project::create_project(&root, "导出项目", &settings).expect("建项目");
    save_project_meta(
        &root.join("project.toml"),
        &dnx_doc::ProjectMeta {
            name: Some("导出项目".to_owned()),
            title: Some("项目默认标题".to_owned()),
            signature: Some("某某办公室".to_owned()),
            date: None,
            description: None,
            tags: Vec::new(),
        },
    )
    .expect("写项目默认属性");
    let doc_id = project::create_document(&root, "测试公文", SystemTime::now()).expect("建公文");
    std::fs::write(body_path(&root, &doc_id), body).unwrap();

    let mut app = DnxApp::new(settings, fonts_toml, templates.clone());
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
    assert!(app.editor.is_some(), "打开项目后应加载公文到编辑会话");
    Fixture {
        dir,
        root,
        doc_id,
        app,
        ctx,
        target,
    }
}

impl Fixture {
    fn body_file(&self) -> PathBuf {
        body_path(&self.root, &self.doc_id)
    }

    fn attr_file(&self) -> PathBuf {
        self.root.join("docs").join(&self.doc_id).join("属性.toml")
    }

    /// 顶栏“导出”→ 导出对话框。
    fn open_export_dialog(&mut self) {
        click_text(&mut self.ctx, &mut self.target, &mut self.app, "导出");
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

    fn export_button(&self) -> NodeView {
        node_by_name(&self.ctx, "确认导出").unwrap_or_else(|| {
            let names: Vec<String> = nodes(&self.ctx)
                .into_iter()
                .map(|node| node.name().to_owned())
                .filter(|name| !name.is_empty())
                .collect();
            panic!("导出对话框里应有“确认导出”按钮；现有名字：{names:?}");
        })
    }
}

const CLEAN_BODY: &str = "# 导出测试公文\n\n各地区、各部门要认真贯彻执行本通知要求。\n";

#[test]
fn the_dialog_lists_the_builtin_template_first_and_shows_counts_on_open() {
    let mut fx = open_fixture("dialog", CLEAN_BODY, None);
    fx.open_export_dialog();

    // 下拉第一项是内置默认模板；合法模板紧随其后，不合法的排在末尾且不可选。
    let options = fx.app.export_ui.options.clone();
    assert!(!options.is_empty());
    assert_eq!(options[0].choice, TemplateChoice::Builtin, "第一项应是内置默认模板");
    assert_eq!(options[0].label, "标准公文");
    assert!(options[0].selectable);
    let names: Vec<&str> = options.iter().map(|o| o.label.as_str()).collect();
    assert_eq!(
        names,
        vec!["标准公文", "内部稿", "坏模板（校验不通过）"],
        "不合法的模板列在末尾并标注原因：{names:?}"
    );
    assert!(options[1].selectable);
    assert!(!options[2].selectable, "不合法的模板不可选");
    assert_eq!(
        fx.app.export_ui.selected,
        TemplateChoice::Builtin,
        "没有 default_template 时默认选中内置默认模板"
    );

    // 打开对话框时就跑过一次校验并显示计数。
    let check = fx.app.export_ui.check.clone().expect("打开时应已校验");
    assert!(check.can_export, "合法公文应可导出：{check:?}");
    assert_eq!(check.error_count, 0);
    assert!(
        all_text_contains(
            &fx.ctx,
            &format!("错误 {} · 警告 {}", check.error_count, check.warning_count)
        ),
        "打开对话框时应显示计数"
    );
    assert!(all_text_contains(&fx.ctx, "标准公文"), "应显示当前模板");
    assert!(!fx.export_button().disabled, "无错误时“导出…”可用");
}

#[test]
fn errors_disable_export_and_every_diagnostic_is_listed() {
    let mut fx = open_fixture("errors", "# 一级标题\n\n### 三级标题\n\n正文一段。\n", None);
    fx.open_export_dialog();

    let check = fx.app.export_ui.check.clone().expect("打开时应已校验");
    assert!(check.error_count >= 1, "标题跳级应报错：{check:?}");
    assert!(!check.can_export);
    assert!(
        fx.export_button().disabled,
        "有 error 时“导出…”必须禁用"
    );
    assert!(
        all_text_contains(&fx.ctx, &format!("错误 {} · 警告 {}", check.error_count, check.warning_count)),
        "应显示计数"
    );
    for view in &check.views {
        assert!(
            all_text_contains(&fx.ctx, &view.message),
            "清单里应列出全部诊断：{}",
            view.message
        );
    }
    assert!(
        check.views.iter().any(|view| view.position.is_some()),
        "有跨度的诊断应给出第几行第几列：{check:?}"
    );

    // 点“导出…”也不会写出任何文件（按钮禁用时根本收不到请求）。
    click_text(&mut fx.ctx, &mut fx.target, &mut fx.app, "确认导出");
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 4);
    assert!(
        fx.app.export_ui.message.is_none()
            || fx.app.export_ui.message.as_deref().unwrap().contains("没有写出任何文件"),
        "不应写出文件：{:?}",
        fx.app.export_ui.message
    );
    let written: Vec<String> = std::fs::read_dir(&fx.dir.0)
        .expect("读夹具目录")
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| name.ends_with(".docx"))
        .collect();
    assert!(written.is_empty(), "被拒绝时不应产生 docx：{written:?}");
}

#[test]
fn an_invalid_default_template_is_not_silently_replaced_and_blocks_export() {
    let mut fx = open_fixture("bad-default", CLEAN_BODY, Some("坏模板"));
    fx.open_export_dialog();

    assert_eq!(
        fx.app.export_ui.selected,
        TemplateChoice::Named("坏模板".to_owned()),
        "指向的模板存在但不合法时不悄悄换回默认"
    );
    let check = fx.app.export_ui.check.clone().expect("打开时应已校验");
    assert!(!check.can_export);
    assert!(!check.template_errors.is_empty(), "应列出模板错误：{check:?}");
    assert_eq!(check.template, "坏模板");
    assert!(fx.export_button().disabled, "模板不合法时“导出…”禁用");
    for reason in &check.template_errors {
        assert!(
            all_text_contains(&fx.ctx, reason),
            "应说明是哪一条：{reason}"
        );
    }
}

#[test]
fn a_successful_export_writes_the_file_and_lists_every_missing_item() {
    let mut fx = open_fixture("success", CLEAN_BODY, Some("内部稿"));
    fx.open_export_dialog();
    let check = fx.app.export_ui.check.clone().expect("打开时应已校验");
    assert!(check.can_export, "{check:?}");
    assert_eq!(check.template, "内部稿", "默认模板存在且合法时用它");

    // 点“导出…”：先落盘再校验一次，通过才选保存路径。
    click_text(&mut fx.ctx, &mut fx.target, &mut fx.app, "确认导出");
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 4);

    let target = fx.dir.join("输出").join("导出结果.docx");
    std::fs::create_dir_all(target.parent().unwrap()).expect("建输出目录");
    fx.app.handle_export_save_result(&target);
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 6);

    assert!(target.is_file(), "应写出 docx");
    let bytes = std::fs::read(&target).expect("读 docx");
    let parts = dnx_docx::zip::read_zip(&bytes).expect("应能读回 docx");
    assert_eq!(parts.len(), 8, "最小部件集 8 个");
    let document = parts
        .iter()
        .find(|part| part.name == "word/document.xml")
        .map(|part| String::from_utf8_lossy(&part.data).into_owned())
        .expect("应有 document.xml");
    assert!(document.contains("各地区、各部门要认真贯彻执行本通知要求"), "{document}");

    // 成功提示含完整路径。
    let message = fx.app.export_ui.message.clone().unwrap_or_default();
    assert!(
        message.contains(&target.display().to_string()),
        "成功提示应含完整路径：{message}"
    );
    assert!(fx.app.sidebar_state.status_bar.contains("已导出"));

    // 待补要素清单：每次导出都出现，列出 §3.3 的全部要素。
    assert!(fx.app.export_ui.missing_items_open, "导出成功后应弹待补要素清单");
    for item in MISSING_ITEMS {
        assert!(
            all_text_contains(&fx.ctx, item),
            "待补要素清单应列出「{item}」"
        );
    }
    assert!(
        all_text_contains(&fx.ctx, "不写进 docx"),
        "清单只做提示"
    );
}

#[test]
fn export_flushes_the_buffer_before_reading_the_disk() {
    let mut fx = open_fixture("flush", CLEAN_BODY, None);
    fx.click_editor();
    fx.type_text("落盘后才有的一段");
    assert!(
        !std::fs::read_to_string(fx.body_file())
            .unwrap()
            .contains("落盘后才有的一段"),
        "此时磁盘上还没有这段"
    );

    fx.open_export_dialog();
    click_text(&mut fx.ctx, &mut fx.target, &mut fx.app, "确认导出");
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 4);

    let target = fx.dir.join("落盘.docx");
    fx.app.handle_export_save_result(&target);
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 4);

    let on_disk = std::fs::read_to_string(fx.body_file()).expect("读正文");
    assert!(on_disk.contains("落盘后才有的一段"), "导出前应先落盘");
    let bytes = std::fs::read(&target).expect("读 docx");
    let parts = dnx_docx::zip::read_zip(&bytes).expect("应能读回");
    let document = parts
        .iter()
        .find(|part| part.name == "word/document.xml")
        .map(|part| String::from_utf8_lossy(&part.data).into_owned())
        .expect("应有 document.xml");
    assert!(
        document.contains("落盘后才有的一段"),
        "导出的应是落盘后的内容：{document}"
    );
}

#[test]
fn a_write_failure_reports_the_reason_and_leaves_nothing_behind() {
    let mut fx = open_fixture("write-fail", CLEAN_BODY, None);
    fx.open_export_dialog();
    click_text(&mut fx.ctx, &mut fx.target, &mut fx.app, "确认导出");
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 4);

    // 目标目录不存在：写盘失败，不留半截文件。
    let out_dir = fx.dir.join("输出");
    std::fs::create_dir_all(&out_dir).expect("建输出目录");
    let target = out_dir.join("不存在的子目录").join("导出结果.docx");
    fx.app.handle_export_save_result(&target);
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 4);

    let message = fx.app.export_ui.message.clone().unwrap_or_default();
    assert!(
        message.contains("写盘失败"),
        "应显示写盘失败原因：{message}"
    );
    assert!(!target.exists(), "不应留下半截文件");
    let leftovers: Vec<String> = std::fs::read_dir(&out_dir)
        .expect("读输出目录")
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect();
    assert!(leftovers.is_empty(), "不留临时文件：{leftovers:?}");
    assert!(
        !fx.app.export_ui.missing_items_open,
        "写盘失败不应弹待补要素清单"
    );
}

#[test]
fn saving_a_historical_version_writes_that_version_with_the_current_template() {
    let mut fx = open_fixture("version", "# 第一版标题\n\n第一版正文一段。\n", Some("内部稿"));
    // 提交 v1（工作区与提交一致）。
    let repo = fx.app.repo.clone().expect("打开项目后应有版本库句柄");
    let doc_dir = fx.root.join("docs").join(&fx.doc_id);
    repo.commit(&fx.doc_id, &doc_dir, "v1").expect("提交 v1");
    fx.app.refresh_history();
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 4);
    assert_eq!(fx.app.history_snapshot.commits.len(), 1);

    // 工作区改成未提交的第二版（历史版本导出不应受它影响）。
    std::fs::write(fx.body_file(), "# 第二版标题\n\n第二版正文一段。\n").expect("改工作区正文");
    fx.app.refresh_history();
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 4);

    // S5.6：顶栏“历史”展开右侧历史栏；点击提交打开历史悬浮面板，再“另存为 docx”。
    click_text(&mut fx.ctx, &mut fx.target, &mut fx.app, "历史");
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 4);
    click_text(&mut fx.ctx, &mut fx.target, &mut fx.app, "v1");
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 4);
    click_text(&mut fx.ctx, &mut fx.target, &mut fx.app, "另存为 docx");
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 4);

    let out_dir = fx.dir.join("输出");
    std::fs::create_dir_all(&out_dir).expect("建输出目录");
    let target = out_dir.join("v1.docx");
    fx.app.handle_version_save_result(&target);
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 6);

    assert!(target.is_file(), "应写出 docx");
    let bytes = std::fs::read(&target).expect("读 docx");
    let parts = dnx_docx::zip::read_zip(&bytes).expect("应能读回");
    let document = parts
        .iter()
        .find(|part| part.name == "word/document.xml")
        .map(|part| String::from_utf8_lossy(&part.data).into_owned())
        .expect("应有 document.xml");
    assert!(document.contains("第一版正文一段"), "应是 v1 的正文：{document}");
    assert!(!document.contains("第二版正文一段"), "不应导出工作区的未提交内容");

    // 页面参数是**当前**模板的（内部稿上边距 40 mm，内置默认 37 mm）。
    let top = dnx_core::units::round_to_i32(dnx_core::units::mm_to_twips(40.0));
    let default_top = dnx_core::units::round_to_i32(dnx_core::units::mm_to_twips(37.0));
    assert_ne!(top, default_top);
    assert!(
        document.contains(&format!("w:top=\"{top}\"")),
        "应按当前模板导出，而不是默认模板的 {default_top}"
    );

    // 临时目录已删除；导出成功后同样弹待补要素清单。
    let leftovers: Vec<String> = std::fs::read_dir(&out_dir)
        .expect("读输出目录")
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| name.starts_with(".dnx-export-"))
        .collect();
    assert!(leftovers.is_empty(), "临时目录应被删除：{leftovers:?}");
    assert!(fx.app.export_ui.missing_items_open, "历史版本另存后也应提示待补要素");
    assert!(
        fx.app.history_ui
            .message
            .as_deref()
            .is_some_and(|message| message.contains("已导出")),
        "历史页应显示导出结果：{:?}",
        fx.app.history_ui.message
    );
}

/// 性能记录（S4.7 §4）：8 页样本从点“导出…”到写盘完成的中位数，与《性能策略》§2 的
/// 500 ms 预算对照。样本由本用例按 22 行/页生成（固定样本尚未建立，见《性能策略》§4）。
///
/// 手动运行：`cargo test -p dnx-app --test s4_7_export -- --ignored --nocapture`。
#[test]
#[ignore = "性能记录：手动运行并把中位数记进 S4.7 施工记录"]
fn measure_eight_page_export_from_click_to_write() {
    const ROWS_PER_PAGE: usize = 22;
    const PAGES: usize = 8;
    let filler = "各地区、各部门要认真贯彻执行本通知要求，结合实际抓好落实。";
    let mut body = String::from("# 总体要求\n\n为核对每页 22 行，本样本按 8 页生成。\n\n## 行数核对填充段\n\n");
    // 标题 2 行 + 引言 1 行，其余用填充段补足到 8 页。
    for index in 0..(ROWS_PER_PAGE * PAGES - 3) {
        body.push_str(&format!("第 {index} 段：{filler}\n\n"));
    }
    let rows = body.lines().filter(|line| !line.trim().is_empty()).count();
    assert_eq!(rows, ROWS_PER_PAGE * PAGES, "样本应正好 8 页的行数");

    let mut fx = open_fixture("perf", &body, None);
    fx.open_export_dialog();

    // 预热一次（首次包含字体与模板的冷读）。
    click_text(&mut fx.ctx, &mut fx.target, &mut fx.app, "确认导出");
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 4);
    let warm = fx.dir.join("预热.docx");
    fx.app.handle_export_save_result(&warm);
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 4);
    if fx.app.export_ui.missing_items_open {
        click_text(&mut fx.ctx, &mut fx.target, &mut fx.app, "知道了");
        frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 3);
    }

    let mut samples: Vec<f64> = Vec::new();
    for round in 0..5 {
        fx.open_export_dialog();
        let started = std::time::Instant::now();
        click_text(&mut fx.ctx, &mut fx.target, &mut fx.app, "确认导出");
        frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 4);
        let target = fx.dir.join(&format!("第{round}轮.docx"));
        fx.app.handle_export_save_result(&target);
        let elapsed = started.elapsed();
        assert!(target.is_file(), "第 {round} 轮应写出 docx");
        samples.push(elapsed.as_secs_f64() * 1000.0);
        frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 4);
        if fx.app.export_ui.missing_items_open {
            click_text(&mut fx.ctx, &mut fx.target, &mut fx.app, "知道了");
            frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 3);
        }
    }
    samples.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let median = samples[samples.len() / 2];
    eprintln!("8 页样本（{rows} 行）导出耗时（毫秒）：{samples:?}");
    eprintln!("中位数：{median:.1} ms（预算 ≤ 500 ms）");
}

#[test]
fn the_save_dialog_default_name_is_the_effective_document_title_plus_docx() {
    let mut fx = open_fixture("default-name", CLEAN_BODY, None);
    fx.open_export_dialog();
    assert!(
        fx.app.export_ui.save_default_name.is_none(),
        "还没点“导出…”时不应有交给对话框的默认文件名"
    );
    click_text(&mut fx.ctx, &mut fx.target, &mut fx.app, "确认导出");
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 4);
    assert_eq!(
        fx.app.export_ui.save_default_name.as_deref(),
        Some("测试公文.docx"),
        "默认文件名应取当前生效的公文标题（文档级优先于项目默认）+ .docx"
    );
}

#[test]
fn the_save_dialog_default_name_falls_back_to_the_project_default_title() {
    let mut fx = open_fixture("default-name-project", CLEAN_BODY, None);
    {
        // 文档级不再指定标题：生效标题回落项目级默认。
        let session = fx.app.editor.as_mut().expect("编辑会话");
        session.doc_meta.title = None;
        session.mark_meta_dirty(std::time::Instant::now());
    }
    // 标题变化会改变顶栏排版：先跑几帧让布局落定，再按可访问性树里的坐标去点。
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 3);
    fx.open_export_dialog();
    click_text(&mut fx.ctx, &mut fx.target, &mut fx.app, "确认导出");
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 4);
    assert_eq!(
        fx.app.export_ui.save_default_name.as_deref(),
        Some("项目默认标题.docx"),
        "文档级没有标题时默认文件名应回落项目级默认标题"
    );
    // 落盘后的属性文件里确实没有文档级标题，导出仍通过（项目默认标题生效）。
    let attr = std::fs::read_to_string(fx.attr_file()).expect("读属性文件");
    assert!(!attr.contains("title"), "文档级标题键应已不写：{attr}");
    assert!(
        fx.app.export_ui.check_error.is_none(),
        "导出仍应可进行：{:?}",
        fx.app.export_ui.check_error
    );
}
