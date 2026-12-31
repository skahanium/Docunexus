//! 左导航文档列表与项目入口（《界面与交互规范》§1、§7，S4.2 §3.3）。
//!
//! - 路径拼接、属性解析、版本库初始化全部交给编排层 [`crate::project`]，这里只做显示与转交操作。
//! - 左侧栏 240：上半区文档列表（项目名、新建公文、列表或空态入口），下半区结构大纲
//!   （S4.3：逐级缩进 12px、自动编号 + 标题、当前光标标题 `selected_bg`、点击跳转）。
//! - 行高 28；当前公文用 `selected_bg`；损坏条目用 `text_muted` 显示目录名与原因、不可选中，
//!   点击它时在底部状态栏显示完整原因。

use std::path::{Path, PathBuf};
use std::time::SystemTime;

use cpui::{Align, Style, Ui};
use dnx_core::Span;

use crate::draft::{OutlineItem, current_outline_index, heading_depth};
use crate::project::{self, DocumentEntry};
use crate::settings::{load_settings, save_settings};

use super::theme::{
    BORDER_WIDTH, RADIUS_SM, ROW_HEIGHT, SIDEBAR_WIDTH, SPACE_1, SPACE_2, SPACE_3, SPACE_4,
    TEXT_BODY, TEXT_CAPTION, TEXT_SECTION, Tokens, UiFonts,
};

/// “打开项目”目录选择对话框的 key。
pub const OPEN_FOLDER_DIALOG_KEY: &str = "project-open-folder";
/// “新建项目 → 选择父目录”对话框的 key。
pub const NEW_PROJECT_PARENT_DIALOG_KEY: &str = "project-new-parent-folder";
/// “新建项目 → 输入名称”对话框的 key。
pub const NEW_PROJECT_DIALOG_KEY: &str = "project-new-name-dialog";
/// “新建公文 → 输入标题”对话框的 key。
pub const NEW_DOC_DIALOG_KEY: &str = "project-new-doc-dialog";

/// 左导航状态。
#[derive(Debug, Default)]
pub struct SidebarState {
    /// 当前选中的公文 `doc-id`（损坏条目永远不会写进来）。
    pub selected_doc: Option<String>,
    /// 底部状态栏文字（空态提示、完整错误原因或最近操作结果）。
    pub status_bar: String,
    /// 新建项目：已选定的父目录。
    pub pending_new_project_parent: Option<PathBuf>,
    /// 父目录选完后请求打开名称对话框（由对话框渲染函数消费）。
    pub open_new_project_dialog: bool,
    /// 新建项目对话框里的名称输入。
    pub new_project_name: String,
    /// 新建项目对话框里的内联错误。
    pub new_project_error: Option<String>,
    /// 新建公文对话框里的标题输入。
    pub new_doc_title: String,
    /// 新建公文对话框里的内联错误。
    pub new_doc_error: Option<String>,
}

/// 已打开项目在外壳里的汇总数据。
pub struct ProjectWorkspace {
    /// 项目根目录。
    pub root: PathBuf,
    /// 项目显示名。
    pub name: String,
    /// 公文列表（含损坏条目，排在最后）。
    pub documents: Vec<DocumentEntry>,
}

impl ProjectWorkspace {
    /// 由已打开的 [`project::Project`] 构造，并读入公文列表。
    pub fn from_project(project: &project::Project) -> Self {
        Self {
            root: project.root.clone(),
            name: project.display_name(),
            documents: project::list_documents(&project.root),
        }
    }

    /// 重新读取公文列表。
    pub fn refresh(&mut self) {
        self.documents = project::list_documents(&self.root);
    }
}

/// 启动时按 `last_project` 自动打开上次项目。
///
/// 目录仍是合法项目 → 返回工作区；目录不存在或不再是项目 → **不弹错误对话框**，
/// 清掉 `ui.toml` 的 `last_project`（其余键不动）并返回 `None`，状态栏给一句说明。
pub fn restore_last_project(
    settings_path: &Path,
    sidebar: &mut SidebarState,
) -> Option<ProjectWorkspace> {
    let settings = load_settings(settings_path).ok()?;
    let last = settings.last_project?;
    match project::open(Path::new(&last), settings_path) {
        Ok(project) => {
            let workspace = ProjectWorkspace::from_project(&project);
            sidebar.selected_doc = workspace
                .documents
                .iter()
                .find_map(|e| e.doc_id().map(str::to_owned));
            sidebar.status_bar = status_with_warning(
                format!("已打开上次的项目：{}", workspace.name),
                project.settings_warning.as_deref(),
            );
            Some(workspace)
        }
        Err(_) => {
            if let Ok(mut cleaned) = load_settings(settings_path) {
                cleaned.last_project = None;
                let _ = save_settings(settings_path, &cleaned);
            }
            sidebar.status_bar =
                "上次打开的项目目录已不存在或不再是项目，已清除该记录。".to_owned();
            None
        }
    }
}

/// 打开指定项目目录（目录对话框选完后调用）；成功后 `last_project` 由编排层更新。
pub fn open_project_dir(
    dir: &Path,
    settings_path: &Path,
    sidebar: &mut SidebarState,
) -> Result<ProjectWorkspace, String> {
    let project = project::open(dir, settings_path).map_err(|e| e.to_string())?;
    let workspace = ProjectWorkspace::from_project(&project);
    sidebar.selected_doc = workspace
        .documents
        .iter()
        .find_map(|e| e.doc_id().map(str::to_owned));
    sidebar.status_bar = status_with_warning(
        format!("已打开项目：{}", workspace.name),
        project.settings_warning.as_deref(),
    );
    Ok(workspace)
}

fn status_with_warning(message: String, warning: Option<&str>) -> String {
    match warning {
        Some(warning) => format!("{message}（注意：{warning}）"),
        None => message,
    }
}

/// 在父目录下按名称新建项目并打开（名称对话框确认时调用）。
pub fn create_project_in_parent(
    parent: &Path,
    name: &str,
    settings_path: &Path,
    sidebar: &mut SidebarState,
) -> Result<ProjectWorkspace, String> {
    let project = project::create_project_named(parent, name, settings_path)
        .map_err(|e| e.to_string())?;
    let workspace = ProjectWorkspace::from_project(&project);
    sidebar.selected_doc = None;
    sidebar.status_bar = format!("已新建项目：{}（点击“新建公文”开始）", workspace.name);
    Ok(workspace)
}

/// 新建一份公文；成功返回新 `doc-id`。
pub fn create_document_in(
    root: &Path,
    title: &str,
    sidebar: &mut SidebarState,
) -> Result<String, String> {
    let id = project::create_document(root, title, SystemTime::now()).map_err(|e| e.to_string())?;
    sidebar.selected_doc = Some(id.clone());
    sidebar.status_bar = format!("已新建公文：{}（{id}）", title.trim());
    Ok(id)
}

/// 有效标题为空时列表行显示的占位文案（条目仍可选中，作者可在属性页把标题补回来）。
pub const UNTITLED_DOC_LABEL: &str = "（未命名公文）";

/// 一行列表项的显示模型（把借用期的临时字符串先算出来，避免临时值借用）。
struct RowView {
    label: String,
    is_broken: bool,
    /// 正常条目但有效标题为空（用占位文案与次要色显示）。
    placeholder: bool,
    selected: bool,
    broken_reason: Option<String>,
    doc_id: Option<String>,
}

fn row_views(documents: &[DocumentEntry], selected_doc: Option<&str>) -> Vec<RowView> {
    documents
        .iter()
        .map(|entry| match entry {
            DocumentEntry::Normal { doc_id, title } => {
                let placeholder = title.trim().is_empty();
                RowView {
                    label: if placeholder {
                        UNTITLED_DOC_LABEL.to_owned()
                    } else {
                        title.clone()
                    },
                    is_broken: false,
                    placeholder,
                    selected: selected_doc == Some(doc_id.as_str()),
                    broken_reason: None,
                    doc_id: Some(doc_id.clone()),
                }
            }
            DocumentEntry::Broken { dir_name, reason } => {
                let full = format!("{dir_name}：{reason}");
                RowView {
                    label: format!("{dir_name}（{reason}）"),
                    is_broken: true,
                    placeholder: false,
                    selected: false,
                    broken_reason: Some(full),
                    doc_id: None,
                }
            }
        })
        .collect()
}

/// 结构大纲视图数据（由外壳从当前编辑会话抽取，避免与编辑器的可变借用冲突）。
pub struct OutlineView<'a> {
    /// 大纲条目（文档顺序）。
    pub items: &'a [OutlineItem],
    /// 当前光标字节位置。
    pub caret: Option<usize>,
}

/// 左栏一帧的交互结果。
#[derive(Debug, Default)]
pub struct SidebarOutcome {
    /// 请求顶层打开的目录选择对话框 key（打开项目 / 选择新建项目的父目录）。
    pub folder_request: Option<&'static str>,
    /// 点击大纲条目请求跳转到的标题字节跨度。
    pub jump: Option<Span>,
}

/// 渲染左栏：上半区文档列表，下半区结构大纲。
pub fn show_sidebar(
    ui: &mut Ui<'_>,
    workspace: Option<&mut ProjectWorkspace>,
    outline: Option<OutlineView<'_>>,
    sidebar: &mut SidebarState,
    tokens: &Tokens,
    ui_fonts: UiFonts,
) -> SidebarOutcome {
    let mut outcome = SidebarOutcome::default();

    ui.column()
        .w(SIDEBAR_WIDTH)
        .h_fill()
        .pt(SPACE_3)
        .px(SPACE_3)
        .gap(SPACE_3)
        .bg(tokens.surface_alt)
        .children(|ui| {
            ui.column()
                .w_fill()
                .h_fill()
                .gap(SPACE_2)
                .children(|ui| match workspace {
                    None => {
                        ui.column()
                            .w_fill()
                            .pt(SPACE_4)
                            .gap(SPACE_2)
                            .items_center()
                            .children(|ui| {
                                ui.text("未打开项目")
                                    .text_size(TEXT_SECTION)
                                    .text_color(tokens.text)
                                    .text_align(Align::Center)
                                    .font(ui_fonts.display);
                                ui.text("打开一个已有项目，或新建一个项目开始写作。")
                                    .text_size(TEXT_CAPTION)
                                    .text_color(tokens.text_muted)
                                    .text_align(Align::Center);
                            });
                        ui.column()
                            .w_fill()
                            .pt(SPACE_2)
                            .gap(SPACE_2)
                            .children(|ui| {
                                if ui.button("打开项目").w_fill().clicked() {
                                    outcome.folder_request = Some(OPEN_FOLDER_DIALOG_KEY);
                                }
                                if ui.button("新建项目").w_fill().clicked() {
                                    outcome.folder_request = Some(NEW_PROJECT_PARENT_DIALOG_KEY);
                                }
                            });
                    }
                    Some(ws) => {
                        let docs = std::mem::take(&mut ws.documents);
                        let views = row_views(&docs, sidebar.selected_doc.as_deref());

                        ui.text(ws.name.as_str())
                            .text_size(TEXT_SECTION)
                            .text_color(tokens.text)
                            .font(ui_fonts.display)
                            .truncate();
                        // 项目打开后也可切换：打开另一个项目或新建项目。
                        ui.row()
                            .w_fill()
                            .gap(SPACE_2)
                            .children(|ui| {
                                if ui.button("打开项目").small().clicked() {
                                    outcome.folder_request = Some(OPEN_FOLDER_DIALOG_KEY);
                                }
                                if ui.button("新建项目").small().clicked() {
                                    outcome.folder_request = Some(NEW_PROJECT_PARENT_DIALOG_KEY);
                                }
                            });
                        if ui.button("新建公文").clicked() {
                            sidebar.new_doc_title.clear();
                            sidebar.new_doc_error = None;
                            ui.open_dialog(NEW_DOC_DIALOG_KEY);
                        }

                        if views.is_empty() {
                            ui.column()
                                .w_fill()
                                .pt(SPACE_3)
                                .gap(SPACE_2)
                                .items_center()
                                .children(|ui| {
                                    ui.text("这个项目还没有公文")
                                        .text_size(TEXT_CAPTION)
                                        .text_color(tokens.text_muted)
                                        .text_align(Align::Center);
                                    if ui.button("新建公文").primary().w_fill().clicked() {
                                        sidebar.new_doc_title.clear();
                                        sidebar.new_doc_error = None;
                                        ui.open_dialog(NEW_DOC_DIALOG_KEY);
                                    }
                                });
                        } else {
                            ui.scroll().w_fill().h_fill().children(|ui| {
                                ui.column().w_fill().gap(SPACE_1).children(|ui| {
                                    for view in &views {
                                        let bg = if view.selected {
                                            tokens.selected_bg
                                        } else {
                                            tokens.surface_alt
                                        };
                                        let style = Style::row()
                                            .w_fill()
                                            .h(ROW_HEIGHT)
                                            .px(SPACE_2)
                                            .rounded(RADIUS_SM)
                                            .bg(bg);
                                        let color = if view.is_broken || view.placeholder {
                                            tokens.text_muted
                                        } else {
                                            tokens.text
                                        };
                                        let (_, response) = ui
                                            .container(style)
                                            .items_center()
                                            .children_with_response(|ui| {
                                                ui.text(view.label.as_str())
                                                    .text_size(if view.is_broken {
                                                        TEXT_CAPTION
                                                    } else {
                                                        TEXT_BODY
                                                    })
                                                    .text_color(color)
                                                    .truncate();
                                            });
                                        if response.clicked() {
                                            if let Some(reason) = &view.broken_reason {
                                                // 损坏条目不可选中，只在状态栏显示完整原因。
                                                sidebar.status_bar = format!("无法打开该公文：{reason}");
                                            } else if let Some(doc_id) = &view.doc_id {
                                                // S4.4 在这里插入“切换前先同步落盘”；本步尚无编辑器。
                                                sidebar.selected_doc = Some(doc_id.clone());
                                            }
                                        }
                                    }
                                });
                            });
                        }
                        ws.documents = docs;
                    }
                });

            // 下半区：结构大纲（无公文或大纲为空时显示一句 text_muted 说明）
            ui.column()
                .w_fill()
                .h_fill()
                .pt(SPACE_3)
                .gap(SPACE_1)
                .border(BORDER_WIDTH, tokens.border)
                .children(|ui| {
                    ui.text("结构大纲")
                        .text_size(TEXT_SECTION)
                        .text_color(tokens.text);
                    match outline {
                        None => {
                            ui.text("没有打开公文")
                                .text_size(TEXT_CAPTION)
                                .text_color(tokens.text_muted);
                        }
                        Some(view) if view.items.is_empty() => {
                            ui.text("正文中还没有标题（用 # 开头的行写标题）")
                                .text_size(TEXT_CAPTION)
                                .text_color(tokens.text_muted);
                        }
                        Some(view) => {
                            let current = view
                                .caret
                                .and_then(|caret| current_outline_index(view.items, caret));
                            ui.scroll().w_fill().h_fill().children(|ui| {
                                ui.column().w_fill().gap(SPACE_1).children(|ui| {
                                    for (index, item) in view.items.iter().enumerate() {
                                        // 每级缩进 12px（美术规范 §6），纯文字不显示图标
                                        let depth = heading_depth(item.level);
                                        let indent = SPACE_3 * (depth.saturating_sub(1)) as f32;
                                        let selected = current == Some(index);
                                        let bg = if selected {
                                            tokens.selected_bg
                                        } else {
                                            tokens.surface_alt
                                        };
                                        let style = Style::row()
                                            .w_fill()
                                            .h(ROW_HEIGHT)
                                            .pl(SPACE_1 + indent)
                                            .pr(SPACE_2)
                                            .rounded(RADIUS_SM)
                                            .bg(bg);
                                        let label = if item.number.is_empty() {
                                            item.title.clone()
                                        } else {
                                            format!("{}{}", item.number, item.title)
                                        };
                                        let (_, response) = ui
                                            .container(style)
                                            .items_center()
                                            .children_with_response(|ui| {
                                                ui.text(label.as_str())
                                                    .text_size(TEXT_CAPTION)
                                                    .text_color(tokens.text)
                                                    .truncate();
                                            });
                                        if response.clicked() {
                                            outcome.jump = Some(item.span);
                                        }
                                    }
                                });
                            });
                        }
                    }
                });
        });

    outcome
}

/// 渲染左导航相关对话框：新建项目（输入名称）、新建公文（输入标题）。
///
/// `before_switch` 在新建项目替换当前工作区之前调用（S4.5 §3.4：切换前先同步落盘
/// 正文与两类属性；失败则显示在对话框内联错误里，不切换项目）。
pub fn show_project_dialogs(
    ui: &mut Ui<'_>,
    workspace: &mut Option<ProjectWorkspace>,
    sidebar: &mut SidebarState,
    settings_path: &Path,
    before_switch: &mut dyn FnMut() -> Result<(), String>,
    tokens: &Tokens,
) {
    if sidebar.open_new_project_dialog {
        sidebar.open_new_project_dialog = false;
        ui.open_dialog(NEW_PROJECT_DIALOG_KEY);
    }

    let mut close_new_project = false;
    ui.dialog(NEW_PROJECT_DIALOG_KEY)
        .title("新建项目")
        .children(|ui| {
            let parent = sidebar
                .pending_new_project_parent
                .as_ref()
                .map(|p| p.display().to_string())
                .unwrap_or_else(|| "（未选择父目录）".to_owned());
            ui.text(format!("父目录：{parent}"))
                .text_size(TEXT_CAPTION)
                .text_color(tokens.text_muted);
            ui.text("项目将新建在该父目录下以名称命名的子目录中。")
                .text_size(TEXT_CAPTION)
                .text_color(tokens.text_muted);
            ui.text_input(&mut sidebar.new_project_name)
                .w_fill()
                .autofocus();
            if let Some(err) = &sidebar.new_project_error {
                ui.text(err.as_str())
                    .text_size(TEXT_CAPTION)
                    .text_color(tokens.error);
            }
            ui.row()
                .w_fill()
                .pt(SPACE_2)
                .gap(SPACE_2)
                .justify_end()
                .children(|ui| {
                    if ui.button("取消").clicked() {
                        close_new_project = true;
                    }
                    if ui.button("创建项目").primary().clicked() {
                        let parent = sidebar.pending_new_project_parent.clone();
                        let name = sidebar.new_project_name.clone();
                        let outcome = match before_switch() {
                            Ok(()) => parent
                                .map(|parent| {
                                    create_project_in_parent(
                                        &parent,
                                        &name,
                                        settings_path,
                                        sidebar,
                                    )
                                })
                                .unwrap_or_else(|| Err("请先选择父目录".to_owned())),
                            Err(msg) => Err(msg),
                        };
                        match outcome {
                            Ok(ws) => {
                                *workspace = Some(ws);
                                sidebar.new_project_error = None;
                                close_new_project = true;
                            }
                            Err(msg) => sidebar.new_project_error = Some(msg),
                        }
                    }
                });
        });
    if close_new_project {
        ui.close_dialog(NEW_PROJECT_DIALOG_KEY);
        sidebar.new_project_name.clear();
    }

    let mut close_new_doc = false;
    ui.dialog(NEW_DOC_DIALOG_KEY)
        .title("新建公文")
        .children(|ui| {
            ui.text("公文标题（必填）")
                .text_size(TEXT_BODY)
                .text_color(tokens.text);
            ui.text_input(&mut sidebar.new_doc_title)
                .w_fill()
                .autofocus();
            if let Some(err) = &sidebar.new_doc_error {
                ui.text(err.as_str())
                    .text_size(TEXT_CAPTION)
                    .text_color(tokens.error);
            }
            ui.row()
                .w_fill()
                .pt(SPACE_2)
                .gap(SPACE_2)
                .justify_end()
                .children(|ui| {
                    if ui.button("取消").clicked() {
                        close_new_doc = true;
                    }
                    if ui.button("新建").primary().clicked() {
                        if sidebar.new_doc_title.trim().is_empty() {
                            sidebar.new_doc_error =
                                Some("标题不能为空或纯空白，请输入公文标题".to_owned());
                        } else if let Some(ws) = workspace.as_mut() {
                            let root = ws.root.clone();
                            let title = sidebar.new_doc_title.clone();
                            let outcome = create_document_in(&root, &title, sidebar);
                            match outcome {
                                Ok(new_id) => {
                                    ws.refresh();
                                    sidebar.selected_doc = Some(new_id);
                                    sidebar.new_doc_error = None;
                                    close_new_doc = true;
                                }
                                Err(msg) => sidebar.new_doc_error = Some(msg),
                            }
                        } else {
                            sidebar.new_doc_error = Some("尚未打开项目，无法新建公文".to_owned());
                        }
                    }
                });
        });
    if close_new_doc {
        ui.close_dialog(NEW_DOC_DIALOG_KEY);
        sidebar.new_doc_title.clear();
    }
}
