//! 项目页骨架（S5.3 §3.3）：项目名、只读公文列表与返回项目库入口。
//!
//! 本步只做 S5.4 的入口，不实现项目设置、新建公文、历史或公文标签；点击可读公文仍进入现有
//! 写作页（旧外壳）。列表数据在进入项目页/返回项目页时由 [`load_doc_rows`] 读取并缓存，
//! 不在每帧渲染时扫盘。

use std::path::Path;

use cpui::{Align, Style, Ui};

use crate::project::{self, DocumentEntry};

use super::home::error_banner;
use super::sidebar::UNTITLED_DOC_LABEL;
use super::theme::{
    BORDER_WIDTH, ButtonKind, HOME_TOPNAV_HEIGHT, RADIUS_SM, SPACE_2, SPACE_3, SPACE_4, SPACE_5,
    SPACE_6, TEXT_BODY, TEXT_CAPTION, TEXT_DISPLAY, TEXT_SECTION, Tokens, UiFonts, button,
    list_row_style,
};

/// 项目页公文列表的一行（进入项目页时读取一次并缓存）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DocRow {
    /// 可读公文：标题、生效成文日期（文档级覆盖或项目级默认）。
    Normal {
        /// 公文 `doc-id`。
        doc_id: String,
        /// 生效标题（可能为空串，显示时用占位文案）。
        title: String,
        /// 生效成文日期（缺失或空白为 None）。
        date: Option<String>,
    },
    /// 损坏条目：显示目录名与原因，不可打开；排在正常条目之后。
    Broken {
        /// `docs/` 下的条目名。
        dir_name: String,
        /// 打不开的原因。
        reason: String,
    },
}

/// 项目页的会话缓存（公文列表）。
#[derive(Debug, Default)]
pub struct ProjectPageState {
    /// 当前项目的公文行（正常在前、损坏在后）。
    pub rows: Vec<DocRow>,
}

/// 从磁盘读取当前项目的公文列表与生效成文日期（进入/返回项目页时调用一次）。
///
/// 沿用 [`project::list_documents`] 的条目与排序规则（正常按标题排序、损坏条目最后），
/// 再为正常条目读取 [`project::load_effective_meta`] 得到生效成文日期。
pub fn load_doc_rows(root: &Path) -> Vec<DocRow> {
    let project_toml = root.join("project.toml");
    project::list_documents(root)
        .into_iter()
        .map(|entry| match entry {
            DocumentEntry::Normal { doc_id, title } => {
                let attr = root.join("docs").join(&doc_id).join("属性.toml");
                let date = project::load_effective_meta(&project_toml, &attr)
                    .ok()
                    .and_then(|(meta, _)| meta.date)
                    .filter(|value| !value.trim().is_empty());
                DocRow::Normal {
                    doc_id,
                    title,
                    date,
                }
            }
            DocumentEntry::Broken { dir_name, reason } => DocRow::Broken { dir_name, reason },
        })
        .collect()
}

/// 渲染项目页所需的数据。
pub struct ProjectPageArgs<'a> {
    /// 项目显示名（项目名，缺省回退文件夹名）。
    pub project_name: &'a str,
    /// 缓存的公文行。
    pub rows: &'a [DocRow],
    /// 打开/登记失败的提示（如“项目已打开，但未能登记到项目库”）。
    pub error: Option<&'a str>,
    /// 设计令牌。
    pub tokens: &'a Tokens,
    /// 界面字体种类。
    pub ui_fonts: UiFonts,
}

/// 项目页一帧的交互结果（由顶层转交导航方法）。
#[derive(Debug, Default)]
pub struct ProjectPageOutcome {
    /// 点击“返回项目库”。
    pub back_clicked: bool,
    /// 点击某份可读公文（进入现有写作页）。
    pub open_doc: Option<String>,
}

/// 渲染项目页骨架：顶部返回项目库与项目名，正文项目名、公文列表（只读）。
pub fn show_project_page(ui: &mut Ui<'_>, args: ProjectPageArgs<'_>) -> ProjectPageOutcome {
    let ProjectPageArgs {
        project_name,
        rows,
        error,
        tokens,
        ui_fonts,
    } = args;
    let mut outcome = ProjectPageOutcome::default();

    ui.column()
        .w_fill()
        .h_fill()
        .bg(tokens.bg_window)
        .children(|ui| {
            // 顶部导航 56：返回项目库 + 项目名
            ui.column()
                .w_fill()
                .children(|ui| {
                    ui.row()
                        .w_fill()
                        .h(HOME_TOPNAV_HEIGHT)
                        .px(SPACE_5)
                        .gap(SPACE_4)
                        .items_center()
                        .bg(tokens.surface)
                        .children(|ui| {
                            if button(ui, "返回项目库", ButtonKind::Secondary).clicked() {
                                outcome.back_clicked = true;
                            }
                            ui.text(project_name)
                                .text_size(TEXT_SECTION)
                                .text_color(tokens.text)
                                .font(ui_fonts.display)
                                .truncate();
                        });
                    ui.container(Style::row().w_fill().h(BORDER_WIDTH).bg(tokens.border));
                });

            // 正文
            ui.scroll().w_fill().h_fill().children(|ui| {
                ui.column()
                    .w_fill()
                    .px(SPACE_6)
                    .pt(SPACE_5)
                    .pb(SPACE_6)
                    .gap(SPACE_4)
                    .children(|ui| {
                        ui.text(project_name)
                            .text_size(TEXT_DISPLAY)
                            .text_color(tokens.text)
                            .font(ui_fonts.display)
                            .truncate();
                        if let Some(message) = error {
                            error_banner(ui, message, tokens);
                        }
                        if rows.is_empty() {
                            ui.column()
                                .w_fill()
                                .pt(SPACE_6)
                                .gap(SPACE_2)
                                .items_center()
                                .children(|ui| {
                                    ui.text("这个项目还没有公文")
                                        .text_size(TEXT_SECTION)
                                        .text_color(tokens.text_muted)
                                        .text_align(Align::Center);
                                    ui.text("创建公文后，这里会列出每份公文的标题与成文日期。")
                                        .text_size(TEXT_CAPTION)
                                        .text_color(tokens.text_muted)
                                        .text_align(Align::Center);
                                });
                        } else {
                            ui.column().w_fill().children(|ui| {
                                for row in rows {
                                    match row {
                                        DocRow::Normal { doc_id, title, date } => {
                                            let empty = title.trim().is_empty();
                                            let label = if empty {
                                                UNTITLED_DOC_LABEL
                                            } else {
                                                title.as_str()
                                            };
                                            let date_text = match date.as_deref() {
                                                Some(value) => format!("成文日期：{value}"),
                                                None => "成文日期：—".to_owned(),
                                            };
                                            let (_, response) = ui
                                                .container(list_row_style(tokens, false))
                                                .children_with_response(|ui| {
                                                    ui.text(label)
                                                        .text_size(TEXT_BODY)
                                                        .text_color(if empty {
                                                            tokens.text_muted
                                                        } else {
                                                            tokens.text
                                                        })
                                                        .truncate();
                                                    ui.spacer();
                                                    ui.text(date_text.as_str())
                                                        .text_size(TEXT_CAPTION)
                                                        .text_color(tokens.text_muted);
                                                });
                                            if response.clicked() {
                                                outcome.open_doc = Some(doc_id.clone());
                                            }
                                        }
                                        DocRow::Broken { dir_name, reason } => {
                                            // 损坏原因必须完整可读：单独占一块并按容器宽度换行，不能省略截断。
                                            let style = Style::column()
                                                .w_fill()
                                                .px(SPACE_3)
                                                .py(SPACE_2)
                                                .rounded(RADIUS_SM)
                                                .bg(tokens.surface);
                                            ui.container(style).children(|ui| {
                                                ui.text(format!("{dir_name}（{reason}）"))
                                                    .w_fill()
                                                    .text_size(TEXT_CAPTION)
                                                    .text_color(tokens.error);
                                            });
                                        }
                                    }
                                    ui.container(
                                        Style::row().w_fill().h(BORDER_WIDTH).bg(tokens.border),
                                    );
                                }
                            });
                        }
                    });
            });
        });

    outcome
}
