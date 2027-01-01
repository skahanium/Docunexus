//! S4.3 离屏集成测试：编辑区 TextInput、校验色带（error_bg）、大纲点击跳转、
//! `replace_text` / 键入触发修订号与重算、中文色带字符边界不 panic。

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::SystemTime;

use cpui::{Color, Context, FontSet, Offscreen, Theme};
use dnx_app::project;
use dnx_app::ui::editor::band_plan;
use dnx_app::ui::theme::Tokens;
use dnx_app::ui::{AppStage, DnxApp};
use dnx_font::{FontConfig, FontFaceIndices, LoadedFont, registered_names};

fn ink_hash(target: &Offscreen) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for pixel in &target.snapshot().pixels {
        for byte in pixel.to_le_bytes() {
            hash ^= u64::from(byte);
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
    }
    hash
}

fn color_to_argb(color: Color) -> u32 {
    let r = (color.r * 255.0).round().clamp(0.0, 255.0) as u32;
    let g = (color.g * 255.0).round().clamp(0.0, 255.0) as u32;
    let b = (color.b * 255.0).round().clamp(0.0, 255.0) as u32;
    (0xFF << 24) | (r << 16) | (g << 8) | b
}

fn count_pixels_of(target: &Offscreen, argb: u32) -> usize {
    target
        .snapshot()
        .pixels
        .iter()
        .filter(|&&pixel| pixel == argb)
        .count()
}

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

fn find_exact_text_rect(ctx: &Context, exact: &str) -> Option<(f32, f32, f32, f32)> {
    let tree = ctx.accessibility();
    for (_, node) in &tree.nodes {
        let label = node.label().unwrap_or("");
        let value = node.value().unwrap_or("");
        if (label == exact || value == exact)
            && let Some(r) = node.bounds()
            && r.width() > 0.0
            && r.height() > 0.0
        {
            return Some((r.x0 as f32, r.y0 as f32, r.x1 as f32, r.y1 as f32));
        }
    }
    None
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
        .unwrap_or_else(|| panic!("可访问性树里应能找到 `{exact}`"));
    click_at(
        ctx,
        target,
        app,
        (rect.0 + rect.2) / 2.0,
        (rect.1 + rect.3) / 2.0,
    );
}

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let seq = SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("dnx-s4_3-{}-{seq}-{tag}", std::process::id()));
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

/// 字体测试环境契约：按能力动态挑覆盖中文且家族名在系统注册显示名里的字体文件，
/// 找不到明确 panic（保证 `validate` 的已安装检测不会误报）。
fn write_valid_fonts(dir: &TempDir) -> PathBuf {
    let windir = std::env::var("WINDIR").unwrap_or_else(|_| r"C:\Windows".to_string());
    let font_dir = PathBuf::from(windir).join("Fonts");
    let registered = registered_names().expect("GDI 字体枚举应可用");
    let mut files: Vec<PathBuf> = std::fs::read_dir(&font_dir)
        .unwrap_or_else(|e| panic!("读不到系统字体目录 {}：{e}", font_dir.display()))
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| {
            matches!(
                p.extension()
                    .and_then(|s| s.to_str())
                    .map(str::to_ascii_lowercase)
                    .as_deref(),
                Some("ttf" | "ttc" | "otf")
            )
        })
        .collect();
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
        .unwrap_or_else(|| {
            panic!("系统字体目录中找不到覆盖中文且注册名匹配的字体（字体测试环境契约要求明确失败）")
        });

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

/// 建一个含一份公文（指定正文）的项目并返回（项目根、ui.toml 路径、doc-id、fonts.toml）。
fn project_with_document(
    outer: &TempDir,
    title: &str,
    body: &str,
) -> (PathBuf, PathBuf, String, PathBuf) {
    let fonts_toml = write_valid_fonts(outer);
    let settings = outer.join("ui.toml");
    let root = outer.join("项目");
    project::create_project(&root, "测试项目", &settings).expect("建项目");
    let doc_id =
        project::create_document(&root, title, SystemTime::now()).expect("建公文");
    std::fs::write(root.join("docs").join(&doc_id).join("正文.md"), body).unwrap();
    (root, settings, doc_id, fonts_toml)
}

fn open_app_with_document(body: &str, title: &str) -> (TempDir, DnxApp, Context, Offscreen, String) {
    let dir = TempDir::new("editor");
    let (root, settings, doc_id, fonts_toml) = project_with_document(&dir, title, body);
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
    assert!(app.editor.is_some(), "打开项目后应加载第一份正常公文到编辑会话");
    (dir, app, ctx, target, doc_id)
}

#[test]
fn heading_jump_document_draws_error_bg_band_and_hash_differs_when_removed() {
    let body = "# 总体要求\n\n### 跳级标题\n\n正文段落。\n";
    let (_dir, mut app, mut ctx, mut target, _doc_id) = open_app_with_document(body, "跳级公文");
    frame_n(&mut ctx, &mut target, &mut app, 4);

    let tokens = Tokens::light();
    let session = app.editor.as_ref().expect("应有编辑会话");
    assert!(
        session
            .draft
            .diagnostics
            .iter()
            .any(|d| d.level == dnx_core::Level::Error && d.message.contains("直接跳到")),
        "应有跳级 error 诊断: {:?}",
        session.draft.diagnostics
    );
    let status_text = session.draft.status_text();
    assert!(
        all_text_contains(&ctx, &status_text),
        "状态栏应显示计数与首条诊断消息 `{status_text}`"
    );

    // 色带真的画出来了：快照中存在 error_bg 令牌对应的实色像素
    let error_bg = color_to_argb(tokens.error_bg);
    let banded_pixels = count_pixels_of(&target, error_bg);
    assert!(
        banded_pixels > 50,
        "error_bg 色带像素太少（{banded_pixels}），色带可能没画出来"
    );
    let banded_hash = ink_hash(&target);

    // 去掉诊断（缓存修订号不变，不会重算）→ 同一缓冲区再画：色带消失、墨迹哈希改变
    app.editor
        .as_mut()
        .expect("编辑会话")
        .draft
        .diagnostics
        .clear();
    frame_n(&mut ctx, &mut target, &mut app, 4);

    assert_eq!(
        count_pixels_of(&target, error_bg),
        0,
        "没有诊断时不应再出现 error_bg 色带像素"
    );
    assert_ne!(
        banded_hash,
        ink_hash(&target),
        "有、无色带的两次渲染墨迹哈希应不同"
    );
    assert!(
        all_text_contains(&ctx, "无校验问题"),
        "无诊断时状态栏应显示“无校验问题”"
    );
}

#[test]
fn clicking_third_outline_item_selects_heading_span_in_editor() {
    let body = "# 第一条\n\n正文一。\n\n## 第二条\n\n正文二。\n\n### 第三条\n\n正文三。\n";
    let (dir, mut app, mut ctx, mut target, _doc_id) = open_app_with_document(body, "大纲公文");
    let _ = &dir;
    frame_n(&mut ctx, &mut target, &mut app, 4);

    let session = app.editor.as_ref().expect("编辑会话");
    let spans: Vec<(usize, usize)> = session
        .draft
        .outline
        .iter()
        .map(|item| (item.span.start, item.span.end))
        .collect();
    assert_eq!(spans.len(), 3, "应有三个标题: {:?}", session.draft.outline);
    let third = session.draft.outline[2].clone();
    assert!(body[third.span.start..third.span.end].contains("第三条"));
    let third_label = format!("{}{}", third.number, third.title);

    // S5.5：结构大纲改为窄图标栏“大纲”打开的左侧滑出面板。
    click_text(&mut ctx, &mut target, &mut app, "打开结构大纲");
    frame_n(&mut ctx, &mut target, &mut app, 4);
    let rect = find_exact_text_rect(&ctx, &third_label)
        .unwrap_or_else(|| panic!("大纲应显示第三项 `{third_label}`"));
    click_at(
        &mut ctx,
        &mut target,
        &mut app,
        (rect.0 + rect.2) / 2.0,
        (rect.1 + rect.3) / 2.0,
    );
    frame_n(&mut ctx, &mut target, &mut app, 6);

    let session = app.editor.as_ref().expect("编辑会话");
    let selection = session.selection.clone().expect("点击大纲后应有文本选区");
    assert_eq!(
        selection.start, third.span.start,
        "选区起点应等于第三个标题在源文本中的起点"
    );
    assert_eq!(selection.end, third.span.end, "选区应覆盖整个第三个标题块");
    assert_eq!(
        selection.start,
        body.find("### 第三条").unwrap(),
        "起点应与源文本里第三个标题的位置一致"
    );
    assert_eq!(
        session.current_heading_index(),
        Some(2),
        "当前光标所在标题应为第三项"
    );

    // 点击大纲后焦点应回到编辑区：直接键入会替换当前选中的标题块（证明不用再点一次编辑区）
    let rev_before = app.editor.as_ref().unwrap().draft.revision;
    ctx.input.text.push_str("替换");
    ctx.frame(&mut target, &mut app);
    ctx.input.text.clear();
    frame_n(&mut ctx, &mut target, &mut app, 6);
    let session = app.editor.as_ref().unwrap();
    assert!(
        session.draft.buffer.contains("替换") && !session.draft.buffer.contains("### 第三条"),
        "点击大纲后应保持编辑区聚焦，键入直接替换选中标题块: {:?}",
        &session.draft.buffer[..session.draft.buffer.len().min(60)]
    );
    assert!(session.draft.revision > rev_before);
}

#[test]
fn programmatic_replace_text_bumps_revision_and_recomputes_outline() {
    let body = "# 原题\n\n正文。\n";
    let (_dir, mut app, mut ctx, mut target, _doc_id) = open_app_with_document(body, "改写公文");
    frame_n(&mut ctx, &mut target, &mut app, 4);

    let (rev_before, count_before) = {
        let session = app.editor.as_ref().expect("编辑会话");
        (session.draft.revision, session.draft.compute_count)
    };
    assert_eq!(app.editor.as_ref().unwrap().draft.outline.len(), 1);

    // 程序通过待发替换请求调用 ui.replace_text（S4.4 快捷键 / 查找替换同一条通道）
    app.editor.as_mut().expect("编辑会话").pending_replace =
        Some((0..0, "# 新增标题\n".to_owned()));
    frame_n(&mut ctx, &mut target, &mut app, 8);

    let session = app.editor.as_ref().expect("编辑会话");
    assert!(
        session.draft.buffer.starts_with("# 新增标题\n# 原题"),
        "缓冲区应被 replace_text 改写: {:?}",
        &session.draft.buffer[..session.draft.buffer.len().min(40)]
    );
    assert!(
        session.draft.revision > rev_before,
        "replace_text 改写缓冲区后修订号应增加"
    );
    assert!(
        session.draft.compute_count > count_before,
        "修订号增加后缓存应重算"
    );
    let titles: Vec<&str> = session
        .draft
        .outline
        .iter()
        .map(|item| item.title.as_str())
        .collect();
    assert_eq!(titles, vec!["新增标题", "原题"], "大纲应随改写实时更新");
}

#[test]
fn typed_text_updates_buffer_revision_and_outline_live() {
    let (_dir, mut app, mut ctx, mut target, _doc_id) = open_app_with_document("", "输入公文");
    frame_n(&mut ctx, &mut target, &mut app, 6);

    // 点击编辑区中心确保 textarea 聚焦
    click_at(&mut ctx, &mut target, &mut app, 600.0, 200.0);
    frame_n(&mut ctx, &mut target, &mut app, 2);

    let rev_before = app.editor.as_ref().unwrap().draft.revision;

    // 模拟键入中文标题行
    ctx.input.text.push_str("# 中文标题\n");
    ctx.frame(&mut target, &mut app);
    ctx.input.text.clear();
    frame_n(&mut ctx, &mut target, &mut app, 6);

    let session = app.editor.as_ref().expect("编辑会话");
    assert!(
        session.draft.buffer.contains("# 中文标题"),
        "键入的中文应进入缓冲区: {:?}",
        session.draft.buffer
    );
    assert!(session.draft.revision > rev_before, "键入后修订号应增加");
    let titles: Vec<&str> = session
        .draft
        .outline
        .iter()
        .map(|item| item.title.as_str())
        .collect();
    assert_eq!(titles, vec!["中文标题"], "大纲应随键入实时出现新标题");

    // 继续键入英文（同一帧注入），大纲标题更新
    let rev_mid = app.editor.as_ref().unwrap().draft.revision;
    ctx.input.text.push_str("English body ");
    ctx.frame(&mut target, &mut app);
    ctx.input.text.clear();
    frame_n(&mut ctx, &mut target, &mut app, 6);
    let session = app.editor.as_ref().expect("编辑会话");
    assert!(session.draft.buffer.contains("English body"), "英文应进入缓冲区");
    assert!(session.draft.revision > rev_mid);
}

#[test]
fn chinese_error_document_all_highlights_on_char_boundaries_and_no_panic() {
    let body = "# 总体要求\n\n### 中文跳级标题\n\n正文含中文标点：，。；！\n";
    let (_dir, mut app, mut ctx, mut target, _doc_id) =
        open_app_with_document(body, "中文色带公文");
    frame_n(&mut ctx, &mut target, &mut app, 6);

    let tokens = Tokens::light();
    let session = app.editor.as_ref().expect("编辑会话");
    let bands = band_plan(session, &tokens);
    assert!(!bands.is_empty(), "跳级公文应有色带");
    for (range, _color) in &bands {
        assert!(
            session.draft.buffer.is_char_boundary(range.start)
                && session.draft.buffer.is_char_boundary(range.end),
            "色带范围必须落在字符边界上: {range:?}"
        );
        assert!(range.end <= session.draft.buffer.len(), "色带不得越界: {range:?}");
    }
    for diagnostic in &session.draft.diagnostics {
        if let Some(span) = diagnostic.span {
            assert!(
                session.draft.buffer.is_char_boundary(span.start)
                    && session.draft.buffer.is_char_boundary(span.end),
                "诊断跨度必须落在字符边界上: {diagnostic:?}"
            );
        }
    }
    // 渲染多帧确认不 panic，且色带像素确实存在（中文文档下 error_bg）
    assert!(count_pixels_of(&target, color_to_argb(tokens.error_bg)) > 50);
    frame_n(&mut ctx, &mut target, &mut app, 6);
}

#[test]
fn recompute_is_cached_across_idle_frames() {
    let body = "# 标题\n\n正文段落一。\n\n正文段落二。\n";
    let (_dir, mut app, mut ctx, mut target, _doc_id) = open_app_with_document(body, "缓存公文");
    frame_n(&mut ctx, &mut target, &mut app, 4);
    let (rev, count) = {
        let session = app.editor.as_ref().expect("编辑会话");
        (session.draft.revision, session.draft.compute_count)
    };
    assert!(count >= 1, "首帧应至少重算一次");
    // 空闲 20 帧：修订号不变，绝不每帧重算
    frame_n(&mut ctx, &mut target, &mut app, 20);
    let session = app.editor.as_ref().expect("编辑会话");
    assert_eq!(session.draft.revision, rev, "空闲帧不应改修订号");
    assert_eq!(
        session.draft.compute_count, count,
        "修订号不变时不应重复解析/校验（缓存命中）"
    );
}

#[test]
fn selecting_another_document_loads_its_body_into_editor() {
    let outer = TempDir::new("switch-doc");
    let fonts_toml = write_valid_fonts(&outer);
    let settings = outer.join("ui.toml");
    let root = outer.join("项目");
    project::create_project(&root, "切换项目", &settings).unwrap();
    let id_a = project::create_document(&root, "Alpha文档", SystemTime::now()).unwrap();
    let id_b = project::create_document(&root, "Beta文档", SystemTime::now()).unwrap();
    std::fs::write(
        root.join("docs").join(&id_a).join("正文.md"),
        "# 甲标题\n\n甲的正文。\n",
    )
    .unwrap();
    std::fs::write(
        root.join("docs").join(&id_b).join("正文.md"),
        "# 乙标题\n\n乙的正文。\n",
    )
    .unwrap();

    let mut app = DnxApp::new(settings, fonts_toml, outer.join("templates"));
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

    let first_id = app.editor.as_ref().expect("编辑会话").doc_id.clone();
    let other_title = if first_id == id_a { "Beta文档" } else { "Alpha文档" };
    let other_id = if first_id == id_a { &id_b } else { &id_a };
    let other_body = if first_id == id_a {
        "# 乙标题\n\n乙的正文。\n"
    } else {
        "# 甲标题\n\n甲的正文。\n"
    };

    // S5.5：切换公文从窄栏“公文”打开的滑出面板点击。
    click_text(&mut ctx, &mut target, &mut app, "打开公文列表");
    frame_n(&mut ctx, &mut target, &mut app, 4);
    let rect = find_exact_text_rect(&ctx, other_title)
        .unwrap_or_else(|| panic!("公文面板应显示 `{other_title}`"));
    click_at(
        &mut ctx,
        &mut target,
        &mut app,
        (rect.0 + rect.2) / 2.0,
        (rect.1 + rect.3) / 2.0,
    );
    frame_n(&mut ctx, &mut target, &mut app, 8);

    let session = app.editor.as_ref().expect("切换后应有编辑会话");
    assert_eq!(&session.doc_id, other_id, "切换公文后编辑会话应指向新公文");
    assert_eq!(session.draft.buffer, other_body, "正文缓冲区应整体替换为新公文正文");
    let titles: Vec<&str> = session
        .draft
        .outline
        .iter()
        .map(|item| item.title.as_str())
        .collect();
    assert_eq!(titles.len(), 1, "大纲应换成新公文的标题");
    assert!(all_text_contains(&ctx, titles[0]), "界面应显示新大纲标题");
}
