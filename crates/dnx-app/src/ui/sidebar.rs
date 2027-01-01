//! 写作页左侧滑出面板：公文列表与结构大纲（S5.5 §3.3，复用原左导航的显示与点击口径）。
//!
//! - 面板由 [`super::editor_screen`] 承载与定位；本模块只渲染内容并返回点击结果。
//! - 公文列表只显示当前项目的公文（正常条目、断损条目、空态），不显示历史、版本数或标签；
//!   损坏条目不可选中，点击时只在底部状态栏显示完整原因。
//! - 结构大纲逐级缩进 12px、自动编号 + 标题、当前光标标题 `selected_bg`、点击返回跳转跨度。
//! - 路径拼接、属性解析、版本库初始化全部交给编排层 [`crate::project`]，这里只做显示与转交。

use cpui::{Style, Ui};
use dnx_core::Span;

use crate::draft::{OutlineItem, current_outline_index, heading_depth};
use crate::project::{self, DocumentEntry};

use super::theme::{
    RADIUS_SM, ROW_HEIGHT, SPACE_1, SPACE_2, SPACE_3, TEXT_BODY, TEXT_CAPTION, Tokens,
};

/// 左导航 / 写作页状态（当前选中公文与底部状态栏文字）。
#[derive(Debug, Default)]
pub struct SidebarState {
    /// 当前选中的公文 `doc-id`（损坏条目永远不会写进来）。
    pub selected_doc: Option<String>,
    /// 底部状态栏文字（空态提示、完整错误原因或最近操作结果）。
    pub status_bar: String,
}

/// 已打开项目在外壳里的汇总数据。
pub struct ProjectWorkspace {
    /// 项目根目录。
    pub root: std::path::PathBuf,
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

/// 有效标题为空时列表行显示的占位文案（条目仍可选中，作者可在属性面板把标题补回来）。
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

/// 结构大纲视图数据（由写作页从当前编辑会话抽取，避免与编辑器的可变借用冲突）。
pub struct OutlineView<'a> {
    /// 大纲条目（文档顺序）。
    pub items: &'a [OutlineItem],
    /// 当前光标字节位置。
    pub caret: Option<usize>,
}

/// 公文列表滑出面板一帧的交互结果。
#[derive(Debug, Default)]
pub struct DocsPanelOutcome {
    /// 点击了某份可读公文（由顶层沿用“先 flush、后切换”的路径打开）。
    pub doc_clicked: Option<String>,
}

/// 渲染公文列表内容（不含面板标题与关闭按钮）：正常条目可点击，损坏条目不可选中，
/// 空项目显示“这个项目还没有公文”。
pub fn show_docs_panel(
    ui: &mut Ui<'_>,
    workspace: Option<&mut ProjectWorkspace>,
    sidebar: &mut SidebarState,
    tokens: &Tokens,
) -> DocsPanelOutcome {
    let mut outcome = DocsPanelOutcome::default();
    match workspace {
        None => {
            ui.text("尚未打开项目")
                .text_size(TEXT_BODY)
                .text_color(tokens.text_muted);
        }
        Some(ws) => {
            let views = row_views(&ws.documents, sidebar.selected_doc.as_deref());
            if views.is_empty() {
                ui.column()
                    .w_fill()
                    .pt(SPACE_3)
                    .gap(SPACE_2)
                    .items_center()
                    .children(|ui| {
                        ui.text("这个项目还没有公文")
                            .text_size(TEXT_CAPTION)
                            .text_color(tokens.text_muted);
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
                                    outcome.doc_clicked = Some(doc_id.clone());
                                }
                            }
                        }
                    });
                });
            }
        }
    }
    outcome
}

/// 渲染结构大纲内容（不含面板标题与关闭按钮）；点击条目返回要跳转的标题跨度。
pub fn show_outline_panel(
    ui: &mut Ui<'_>,
    outline: Option<OutlineView<'_>>,
    tokens: &Tokens,
) -> Option<Span> {
    let mut jump = None;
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
                            jump = Some(item.span);
                        }
                    }
                });
            });
        }
    }
    jump
}
