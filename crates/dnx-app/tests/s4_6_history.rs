//! S4.6 离屏集成测试：顶栏提交（说明可留空、先落盘再提交）、历史列表与 diff、标签、
//! 回滚确认、彻底清除历史两次确认、遗留写锁的提示与移除后重试。

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime};

use cpui::accesskit::{Role, Toggled};
use cpui::{Context, FontSet, Key, Offscreen, Theme};
use dnx_app::project;
use dnx_app::ui::{AppStage, DnxApp};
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

/// 按名字精确找一个节点：按钮 / 复选框 / 输入框的名字在 `label`，纯文本节点的名字在 `value`。
fn node_by_name(ctx: &Context, name: &str) -> Option<NodeView> {
    nodes(ctx)
        .into_iter()
        .find(|node| node.label == name || node.value == name)
}

/// 名字以 `prefix` 开头的文本节点（diff 视图的 `+ ` / `- ` 行）。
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

/// 点击名字匹配的按钮角色节点（避免点到同名文本）。
fn click_button(ctx: &mut Context, target: &mut Offscreen, app: &mut DnxApp, exact: &str) {
    let node = nodes(ctx)
        .into_iter()
        .find(|node| node.role == Role::Button && node.name() == exact)
        .unwrap_or_else(|| {
            let names: Vec<String> = nodes(ctx)
                .into_iter()
                .filter(|node| node.role == Role::Button)
                .map(|node| node.name().to_owned())
                .filter(|name| !name.is_empty())
                .collect();
            panic!("可访问性树里应能找到按钮 `{exact}`；现有按钮：{names:?}");
        });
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
            let names: Vec<String> = nodes(ctx)
                .into_iter()
                .map(|node| node.name().to_owned())
                .filter(|name| !name.is_empty())
                .collect();
            panic!("横向范围 {min_x}..{max_x} 内应能找到 `{exact}`；现有名字：{names:?}");
        });
    let (x, y) = node.center();
    click_at(ctx, target, app, x, y);
}

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let seq = SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("dnx-s4_6-{}-{seq}-{tag}", std::process::id()));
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
        // 供 `dnx-cli vcs fsck --project-dir <路径>` 在进程外核对版本库无损坏。
        if std::env::var_os("DNX_KEEP_FIXTURE").is_some() {
            eprintln!("保留夹具目录（DNX_KEEP_FIXTURE）：{}", self.0.display());
            return;
        }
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

fn lock_path(root: &Path) -> PathBuf {
    root.join(".dnx").join("lock")
}

struct Fixture {
    _dir: TempDir,
    root: PathBuf,
    doc_id: String,
    app: DnxApp,
    ctx: Context,
    target: Offscreen,
}

fn open_fixture(tag: &str, body: &str) -> Fixture {
    let dir = TempDir::new(tag);
    let fonts_toml = write_valid_fonts(&dir);
    let settings = dir.join("ui.toml");
    let root = dir.join("项目");
    project::create_project(&root, "历史项目", &settings).expect("建项目");
    save_project_meta(
        &root.join("project.toml"),
        &dnx_doc::ProjectMeta {
            name: Some("历史项目".to_owned()),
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
    fn body_file(&self) -> PathBuf {
        body_path(&self.root, &self.doc_id)
    }

    fn attr_file(&self) -> PathBuf {
        attr_path(&self.root, &self.doc_id)
    }

    fn commits(&self) -> usize {
        self.app.history_snapshot.commits.len()
    }

    /// S5.6：顶栏“历史”开关右侧历史栏（默认收起），不再打开旧抽屉。
    fn open_history_sidebar(&mut self) {
        if !self.app.writing_ui.history_sidebar_open {
            click_button(&mut self.ctx, &mut self.target, &mut self.app, "历史");
            frame_n(&mut self.ctx, &mut self.target, &mut self.app, 4);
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

    /// 在右侧历史栏点击一条提交，打开历史悬浮面板。
    fn open_history_panel(&mut self, message: &str) {
        self.open_history_sidebar();
        click_text_in_x(
            &mut self.ctx,
            &mut self.target,
            &mut self.app,
            message,
            900.0,
            1280.0,
        );
        frame_n(&mut self.ctx, &mut self.target, &mut self.app, 4);
        assert!(
            self.app.writing_ui.history_panel_open,
            "点击历史栏提交应打开历史悬浮面板"
        );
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

    /// 顶栏“提交”→ 提交说明对话框（可留空）→ 确认提交。
    fn commit_via_ui(&mut self, message: Option<&str>) {
        click_text(&mut self.ctx, &mut self.target, &mut self.app, "提交");
        frame_n(&mut self.ctx, &mut self.target, &mut self.app, 4);
        if let Some(message) = message {
            self.type_text(message);
            assert_eq!(self.app.history_ui.commit_message, message);
        }
        click_text(&mut self.ctx, &mut self.target, &mut self.app, "确认提交");
        frame_n(&mut self.ctx, &mut self.target, &mut self.app, 6);
    }

    fn wait_save_frame(&mut self) {
        std::thread::sleep(Duration::from_millis(450));
        frame_n(&mut self.ctx, &mut self.target, &mut self.app, 3);
    }
}

#[test]
fn three_commits_list_newest_first_and_blank_message_shows_placeholder() {
    let mut fx = open_fixture("list", "第一行\n第二行\n");
    // 第一次：说明留空（R-08）；第二次、第三次带说明。
    fx.click_editor();
    fx.type_text("甲");
    fx.commit_via_ui(None);
    assert_eq!(fx.commits(), 1, "第一次提交后应有一个提交");
    assert!(
        !fx.app.commit_button_state().0,
        "提交后按钮回到不可用：{:?}",
        fx.app.commit_button_state()
    );

    fx.click_editor();
    fx.type_text("乙");
    fx.commit_via_ui(Some("第二次提交"));
    fx.click_editor();
    fx.type_text("丙");
    fx.commit_via_ui(Some("第三次提交"));
    assert_eq!(fx.commits(), 3);

    let messages: Vec<String> = fx
        .app
        .history_snapshot
        .commits
        .iter()
        .map(|record| record.commit.message.clone())
        .collect();
    assert_eq!(
        messages,
        vec!["第三次提交", "第二次提交", ""],
        "列表新的在前；说明为空的那条在最末"
    );

    fx.open_history_sidebar();
    assert!(all_text_contains(&fx.ctx, "提交总数：3"));
    assert!(all_text_contains(&fx.ctx, "第三次提交"));
    assert!(all_text_contains(&fx.ctx, "第二次提交"));
    assert!(
        all_text_contains(&fx.ctx, "未填写说明"),
        "说明为空的那条应显示“未填写说明”"
    );
    // 提交的是磁盘上的当前内容（提交前先落盘）。
    let head = &fx.app.history_snapshot.commits[0];
    let on_disk = std::fs::read(fx.body_file()).unwrap();
    assert_eq!(
        dnx_vcs::ObjectId::hash(&on_disk),
        head.commit.blob,
        "提交对象的正文应等于磁盘当前内容"
    );
}

#[test]
fn selecting_a_commit_shows_diff_prefixes_and_keeps_absent_apart_from_blank() {
    let mut fx = open_fixture("diff", "第一行\n第二行\n");
    fx.click_editor();
    fx.type_text("甲");
    fx.commit_via_ui(Some("第一版"));

    // 第二版：正文改两行（一条删除、两条新增），署名从“缺键”改成“显式空串”。
    {
        let session = fx.app.editor.as_mut().unwrap();
        session.draft.buffer = "第一行\n第二行改\n第三行\n".to_owned();
        session.draft.touch();
        session.mark_dirty(std::time::Instant::now());
        session.doc_meta.signature = Some(String::new());
        session.mark_meta_dirty(std::time::Instant::now());
    }
    fx.wait_save_frame();
    fx.commit_via_ui(Some("第二版"));
    assert_eq!(fx.commits(), 2);

    fx.open_history_panel("第二版");

    assert!(fx.app.history_ui.diff.is_some(), "选中提交后应读到 diff");
    assert!(fx.app.history_ui.diff_error.is_none());
    let inserted = texts_starting_with(&fx.ctx, "+ ");
    let deleted = texts_starting_with(&fx.ctx, "- ");
    assert!(
        inserted.iter().any(|line| line.contains("第二行改")),
        "应能看到新增行前缀：{inserted:?}"
    );
    assert!(
        deleted.iter().any(|line| line.contains("第二行")),
        "应能看到删除行前缀：{deleted:?}"
    );
    assert!(
        all_text_contains(&fx.ctx, "署名：缺键 → 显式空串"),
        "属性变化应把“缺键”与“显式空串”写成不同的文字"
    );
}

#[test]
fn purge_needs_two_confirmations_and_keeps_workspace_when_unchecked() {
    let mut fx = open_fixture("purge", "正文\n");
    fx.click_editor();
    fx.type_text("改动");
    fx.commit_via_ui(Some("首个提交"));
    assert_eq!(fx.commits(), 1);

    fx.open_history_panel("首个提交");
    click_button(&mut fx.ctx, &mut fx.target, &mut fx.app, "清除历史…");
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 4);
    assert!(
        all_text_contains(&fx.ctx, "彻底清除这份公文的全部历史？"),
        "第一次确认应出现"
    );
    click_text(&mut fx.ctx, &mut fx.target, &mut fx.app, "继续");
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 4);

    // 第二次确认：复选框默认未勾选（C-61）。
    let checkbox = node_by_name(
        &fx.ctx,
        "同时删除工作区里的当前公文目录（含正文、属性与资源）",
    )
    .expect("第二次确认应带“同时删除工作区”复选框");
    assert_eq!(checkbox.role, Role::CheckBox);
    assert_eq!(checkbox.checked, Some(false), "复选框默认未勾选");
    assert!(!fx.app.history_ui.purge_delete_workspace);

    // 在第二次确认上取消：历史与工作区都还在。
    click_text(&mut fx.ctx, &mut fx.target, &mut fx.app, "取消");
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 4);
    assert_eq!(fx.commits(), 1, "取消后历史应还在");
    assert!(fx.body_file().is_file());

    // 两次都确认且不勾选：历史为空、公文仍在；面板关闭、历史栏保留。
    assert!(fx.app.writing_ui.history_panel_open, "取消确认后历史面板应保留");
    click_button(&mut fx.ctx, &mut fx.target, &mut fx.app, "清除历史…");
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 4);
    click_text(&mut fx.ctx, &mut fx.target, &mut fx.app, "继续");
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 4);
    click_text(&mut fx.ctx, &mut fx.target, &mut fx.app, "确认清除");
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 6);

    assert_eq!(fx.commits(), 0, "历史应为空");
    assert!(
        !fx.app.writing_ui.history_panel_open && fx.app.writing_ui.history_sidebar_open,
        "清除历史成功应关闭历史面板并保留历史栏"
    );
    assert!(all_text_contains(&fx.ctx, "还没有提交过"));
    assert!(fx.app.editor.is_some(), "未勾选删除工作区时公文仍在");
    assert!(fx.body_file().is_file());
    assert!(fx.attr_file().is_file());
}

#[test]
fn stale_lock_blocks_commit_and_removing_it_retries_successfully() {
    let mut fx = open_fixture("lock", "正文\n");
    std::fs::write(lock_path(&fx.root), "pid=4242\ntimestamp=1700000000\n").unwrap();

    fx.click_editor();
    fx.type_text("改动");
    fx.commit_via_ui(Some("被锁挡住的提交"));

    // 锁对话框：原样显示库层给出的进程号；提交没有发生。
    assert!(
        all_text_contains(&fx.ctx, "版本库正被另一个写操作占用"),
        "应出现写锁对话框"
    );
    assert!(all_text_contains(&fx.ctx, "进程号：4242"));
    assert!(lock_path(&fx.root).is_file(), "库层不自动删锁");
    assert_eq!(fx.commits(), 0, "被锁挡住时提交数不变");

    // 选择取消：锁文件仍在、提交数不变。
    click_text(&mut fx.ctx, &mut fx.target, &mut fx.app, "取消");
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 4);
    assert!(lock_path(&fx.root).is_file());
    assert_eq!(fx.commits(), 0);

    // 再提交一次：移除遗留的锁并重试（需二次确认）。
    fx.commit_via_ui(Some("被锁挡住的提交"));
    click_text(
        &mut fx.ctx,
        &mut fx.target,
        &mut fx.app,
        "移除遗留的锁并重试",
    );
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 4);
    assert!(
        all_text_contains(&fx.ctx, "确认没有其他 Docunexus 窗口正在写这个项目？"),
        "移除锁前应二次确认"
    );
    click_text(&mut fx.ctx, &mut fx.target, &mut fx.app, "移除锁并重试");
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 6);

    assert!(!lock_path(&fx.root).exists(), "锁文件应被移除");
    assert_eq!(fx.commits(), 1, "移除锁后应重做提交并成功");
}

#[test]
fn rollback_with_uncommitted_changes_asks_first_and_cancel_keeps_workspace() {
    let mut fx = open_fixture("rollback", "第一版正文\n");
    fx.click_editor();
    fx.type_text("甲");
    fx.commit_via_ui(Some("第一版"));
    assert_eq!(fx.commits(), 1);
    let v1_body = std::fs::read(fx.body_file()).unwrap();

    // 工作区再改动并落盘（有未提交改动）。
    fx.click_editor();
    fx.type_text("未提交的改动");
    fx.wait_save_frame();
    let dirty_body = std::fs::read(fx.body_file()).unwrap();
    assert_ne!(dirty_body, v1_body, "工作区应与最新提交不同");

    fx.open_history_panel("第一版");
    click_button(&mut fx.ctx, &mut fx.target, &mut fx.app, "回滚到此版本");
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 4);
    assert!(
        all_text_contains(&fx.ctx, "工作区有未提交的改动"),
        "有未提交改动时回滚应先确认"
    );

    // 取消（Esc）：只关闭确认框，历史面板保留，工作区不变。
    fx.press_key(Key::Escape);
    assert!(
        fx.app.writing_ui.history_panel_open,
        "取消回滚确认不应关闭历史面板"
    );
    assert!(fx.app.history_ui.pending_rollback.is_none(), "取消后应清掉待回滚提交");
    assert_eq!(std::fs::read(fx.body_file()).unwrap(), dirty_body, "取消后工作区不变");
    assert_eq!(fx.commits(), 1);

    // 确认回滚：工作区回到第一版，缓冲区与文件一致，没有待保存的防抖。
    click_button(&mut fx.ctx, &mut fx.target, &mut fx.app, "回滚到此版本");
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 4);
    click_button(&mut fx.ctx, &mut fx.target, &mut fx.app, "回滚并覆盖");
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 6);
    assert!(
        !fx.app.writing_ui.history_panel_open && fx.app.writing_ui.history_sidebar_open,
        "回滚成功应关闭历史面板并保留历史栏"
    );

    let session = fx.app.editor.as_ref().expect("回滚后应仍有编辑会话");
    assert_eq!(session.draft.buffer.as_bytes(), v1_body.as_slice());
    assert_eq!(
        std::fs::read(fx.body_file()).unwrap(),
        v1_body,
        "磁盘与目标版本逐字节一致"
    );
    assert!(session.due().is_none() && session.meta_due().is_none(), "回滚后不应有未到期的防抖");
    assert_eq!(fx.commits(), 1, "回滚不改 ref");
}

#[test]
fn tagging_a_selected_commit_and_deleting_it_with_confirmation() {
    let mut fx = open_fixture("tags", "正文\n");
    fx.click_editor();
    fx.type_text("改动");
    fx.commit_via_ui(Some("带标签的提交"));
    assert_eq!(fx.commits(), 1);

    fx.open_history_panel("带标签的提交");

    let input = node_by_name(&fx.ctx, "标签名").expect("应能找到标签名输入框");
    let (x, y) = input.center();
    click_at(&mut fx.ctx, &mut fx.target, &mut fx.app, x, y);
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 2);
    fx.type_text("v1.0");
    click_text(&mut fx.ctx, &mut fx.target, &mut fx.app, "打标签");
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 6);

    let tags = fx.app.history_snapshot.tags.clone();
    assert_eq!(tags.len(), 1, "应创建一个标签：{tags:?}");
    assert_eq!(tags[0].name, "v1.0");
    assert!(all_text_contains(&fx.ctx, "v1.0"), "提交行尾应显示标签名");

    // 删除标签前确认，并写明删标签的后果。
    click_button(&mut fx.ctx, &mut fx.target, &mut fx.app, "删除");
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 4);
    assert!(all_text_contains(&fx.ctx, "删除标签「v1.0」？"));
    assert!(
        all_text_contains(&fx.ctx, "只有它引用的历史会在下一次清除历史或 GC 时被清掉"),
        "确认文字应写明删标签的后果"
    );
    click_text(&mut fx.ctx, &mut fx.target, &mut fx.app, "删除标签");
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 6);
    assert!(fx.app.history_snapshot.tags.is_empty(), "标签应被删除");
    assert_eq!(fx.commits(), 1, "删标签不动提交");
}

#[test]
fn commit_button_is_disabled_and_shows_reason_when_repository_is_unreadable() {
    let mut fx = open_fixture("no-repo", "正文\n");
    // 版本库目录被删：提交按钮不可用，状态栏显示原因（S4.6 §3.2）。
    std::fs::remove_dir_all(fx.root.join(".dnx")).unwrap();
    fx.app.refresh_history();
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 4);

    let (enabled, reason) = fx.app.commit_button_state();
    assert!(!enabled, "版本库读不出时提交按钮不可用");
    assert!(reason.is_some(), "应给出不可用原因");
    assert!(
        all_text_contains(&fx.ctx, "提交不可用："),
        "状态栏应显示原因"
    );
}

#[test]
fn purge_with_workspace_deletion_returns_to_no_open_document() {
    let mut fx = open_fixture("purge-delete", "正文\n");
    fx.click_editor();
    fx.type_text("改动");
    fx.commit_via_ui(Some("首个提交"));
    assert_eq!(fx.commits(), 1);
    assert!(fx.body_file().is_file());

    fx.open_history_panel("首个提交");
    click_button(&mut fx.ctx, &mut fx.target, &mut fx.app, "清除历史…");
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 4);
    click_text(&mut fx.ctx, &mut fx.target, &mut fx.app, "继续");
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 4);

    // 勾选“同时删除工作区”，再确认清除。
    click_text(
        &mut fx.ctx,
        &mut fx.target,
        &mut fx.app,
        "同时删除工作区里的当前公文目录（含正文、属性与资源）",
    );
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 3);
    assert!(fx.app.history_ui.purge_delete_workspace, "复选框应被勾选");
    click_text(&mut fx.ctx, &mut fx.target, &mut fx.app, "确认清除");
    frame_n(&mut fx.ctx, &mut fx.target, &mut fx.app, 6);

    assert!(!fx.root.join("docs").join(&fx.doc_id).exists(), "公文目录应已删除");
    assert!(fx.app.editor.is_none(), "应回到“没有打开公文”");
    assert!(fx.app.sidebar_state.selected_doc.is_none());
    assert_eq!(fx.app.screen, dnx_app::ui::Screen::Project, "应返回项目页");
    assert!(
        !fx.app.writing_ui.history_sidebar_open && !fx.app.writing_ui.history_panel_open,
        "回到项目页后历史栏与历史面板都应关闭"
    );
    assert_eq!(fx.commits(), 0, "历史为空");
    // S5.6：清除历史并勾选删除工作区时直接回到项目页并刷新公文列表。
    assert!(
        all_text_contains(&fx.ctx, "这个项目还没有公文"),
        "项目页文档列表应刷新为空态"
    );
}
