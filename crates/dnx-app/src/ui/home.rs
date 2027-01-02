//! 首页项目库（S5.3 §3.2；《界面与交互规范》§1.1）。
//!
//! 数据全部来自 [`crate::library`] 的登记表与摘要缓存（`LibraryUi::summaries`）；本模块不读
//! `projects.toml`、不解析 `project.toml`、不每帧扫盘。搜索 / 标签筛选 / 排序只作用于当前
//! 会话内的摘要列表。首页不出现历史入口或字体引导；左下角悬浮齿轮打开全局设置面板
//! （S5.7），字体引导在 S5.8/S5.9 接入。

use std::cmp::Ordering;
use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use cpui::{Style, Ui};

use crate::library::{self, ProjectSummary, ProjectSummaryState};

use super::theme::{
    BORDER_WIDTH, ButtonKind, HOME_SEARCH_WIDTH, HOME_TOPNAV_HEIGHT, RADIUS_SM, SPACE_1, SPACE_2,
    SPACE_3, SPACE_4, SPACE_5, SPACE_6, SPACE_7, TEXT_BODY, TEXT_CAPTION, TEXT_DISPLAY, TEXT_META,
    TEXT_SECTION, TEXT_TITLE, Tokens, UiFonts, banner_style, banner_text_color, button, chip,
    chip_style, project_row_style, tab_item_style, tab_text_color,
};
use super::{HomeView, LibraryUi, PendingRemove, ProjectSort};

/// 首页“打开已有项目”目录选择对话框 key。
pub const OPEN_EXISTING_DIALOG_KEY: &str = "home-open-existing-folder";
/// 首页“新建项目 → 选择父目录”目录选择对话框 key。
pub const NEW_PROJECT_PARENT_DIALOG_KEY: &str = "home-new-project-parent";
/// 首页“新建项目 → 输入名称”对话框 key。
pub const NEW_PROJECT_DIALOG_KEY: &str = "home-new-project-name";
/// 首页“从项目库移除”确认对话框 key。
pub const REMOVE_CONFIRM_DIALOG_KEY: &str = "home-remove-confirm";

/// 首页一帧的交互结果（由顶层转交导航 / 编排方法）。
#[derive(Debug, Default)]
pub struct HomeOutcome {
    /// 请求打开的系统目录选择对话框 key。
    pub folder_request: Option<&'static str>,
    /// 点击项目行：打开该项目（顶层调 `open_project_from_library`）。
    pub open_project: Option<PathBuf>,
    /// 确认“从项目库移除”的项目根目录（顶层调 `remove_project_from_library`）。
    pub remove_confirmed: Option<PathBuf>,
    /// 新建项目对话框点了“创建项目”（顶层调 `create_project_from_home`）。
    pub submit_new_project: bool,
    /// 左下角悬浮齿轮被点击（顶层打开设置悬浮面板）。
    pub settings_clicked: bool,
    /// 顶栏常驻字体提示被点击（顶层打开设置 → 字体，S5.8 §3.5）。
    pub font_settings_clicked: bool,
    /// 首次引导横幅“去配置字体”被点击（打开设置 → 字体且不置关闭标记，S5.9 §3.4）。
    pub font_guide_settings_clicked: bool,
    /// 首次引导横幅“稍后”被点击（写 `font_guide_dismissed = true`）。
    pub font_guide_dismissed_clicked: bool,
}

/// 一个标签及其项目数（标签视图与筛选 chips 共用）。
struct TagGroup {
    display: String,
    count: usize,
}

/// 一行项目模型（每帧由缓存摘要计算，不读盘）。
struct RowModel {
    root: PathBuf,
    name: String,
    description: Option<String>,
    tags: Vec<String>,
    doc_count: usize,
    last_modified: Option<SystemTime>,
    broken_reason: Option<String>,
    is_last_opened: bool,
}

/// 错误提示汇总条：`error_bg` 底 + 1px `error` 边框（美术规范 §6 错误汇总）。
pub(crate) fn error_banner(ui: &mut Ui<'_>, message: &str, tokens: &Tokens) {
    ui.container(
        Style::row()
            .w_fill()
            .items_center()
            .gap(SPACE_3)
            .px(SPACE_4)
            .py(SPACE_3)
            .bg(tokens.error_bg)
            .border(BORDER_WIDTH, tokens.error)
            .rounded(RADIUS_SM),
    )
    .children(|ui| {
        ui.text(message)
            .text_size(TEXT_META)
            .text_color(tokens.error);
    });
}

fn format_modified(time: Option<SystemTime>) -> String {
    match time.and_then(|value| value.duration_since(std::time::UNIX_EPOCH).ok()) {
        Some(duration) => dnx_doc::format_utc_timestamp(duration.as_secs()),
        None => "—".to_owned(),
    }
}

fn collect_tags(summaries: &[ProjectSummary]) -> Vec<TagGroup> {
    let mut map: BTreeMap<String, TagGroup> = BTreeMap::new();
    for summary in summaries {
        if !matches!(summary.state, ProjectSummaryState::Ok) {
            continue;
        }
        let mut seen = HashSet::new();
        for tag in &summary.tags {
            let trimmed = tag.trim();
            if trimmed.is_empty() {
                continue;
            }
            let key = trimmed.to_lowercase();
            if !seen.insert(key.clone()) {
                continue;
            }
            map.entry(key)
                .and_modify(|group| group.count += 1)
                .or_insert_with(|| TagGroup {
                    display: trimmed.to_owned(),
                    count: 1,
                });
        }
    }
    map.into_values().collect()
}

fn matches_query(summary: &ProjectSummary, query: &str) -> bool {
    if query.is_empty() {
        return true;
    }
    if summary.name.to_lowercase().contains(query) {
        return true;
    }
    if summary
        .description
        .as_deref()
        .is_some_and(|desc| desc.to_lowercase().contains(query))
    {
        return true;
    }
    summary
        .tags
        .iter()
        .any(|tag| tag.to_lowercase().contains(query))
}

fn matches_tag_filter(summary: &ProjectSummary, filter: &str) -> bool {
    let filter = filter.to_lowercase();
    summary.tags.iter().any(|tag| tag.to_lowercase() == filter)
}

fn cmp_name(a: &RowModel, b: &RowModel) -> Ordering {
    a.name
        .to_lowercase()
        .cmp(&b.name.to_lowercase())
        .then_with(|| a.root.cmp(&b.root))
}

fn cmp_recent(a: &RowModel, b: &RowModel) -> Ordering {
    match (&a.last_modified, &b.last_modified) {
        (Some(x), Some(y)) => y.cmp(x).then_with(|| cmp_name(a, b)),
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => cmp_name(a, b),
    }
}

fn visible_rows(library: &LibraryUi) -> Vec<RowModel> {
    let query = library.search.trim().to_lowercase();
    let tag_filter = library.tag_filter.clone();
    let mut normal = Vec::new();
    let mut broken = Vec::new();

    for summary in &library.summaries {
        let is_ok = matches!(summary.state, ProjectSummaryState::Ok);
        if let Some(filter) = tag_filter.as_deref() {
            // 失效条目没有标签，标签筛选时不出现在结果里。
            if !is_ok || !matches_tag_filter(summary, filter) {
                continue;
            }
        }
        if !matches_query(summary, &query) {
            continue;
        }
        let is_last_opened = is_ok
            && library
                .last_project
                .as_deref()
                .map(str::trim)
                .filter(|last| !last.is_empty())
                .is_some_and(|last| library::paths_match(Path::new(last), &summary.root));
        let model = RowModel {
            root: summary.root.clone(),
            name: summary.name.clone(),
            description: summary.description.clone(),
            tags: summary.tags.clone(),
            doc_count: summary.doc_count,
            last_modified: summary.last_modified,
            broken_reason: match &summary.state {
                ProjectSummaryState::Ok => None,
                ProjectSummaryState::Broken { reason } => Some(reason.clone()),
            },
            is_last_opened,
        };
        if is_ok {
            normal.push(model);
        } else {
            broken.push(model);
        }
    }

    match library.sort {
        ProjectSort::Recent => normal.sort_by(cmp_recent),
        ProjectSort::Name => normal.sort_by(cmp_name),
    }
    broken.sort_by(cmp_name);
    normal.extend(broken);
    normal
}

/// 渲染首页：顶部导航（品牌 / 项目与标签视图 / 搜索 / 打开已有项目 / 新建项目）+ 当前视图内容
/// + 新建项目与移除确认对话框。
pub fn show_home(
    ui: &mut Ui<'_>,
    library: &mut LibraryUi,
    tokens: &Tokens,
    ui_fonts: UiFonts,
    font_issue: Option<&crate::fonts::FontIssue>,
    font_guide_dismissed: bool,
    font_guide_warning: Option<&str>,
) -> HomeOutcome {
    let mut outcome = HomeOutcome::default();
    let tag_groups = collect_tags(&library.summaries);
    let rows = visible_rows(library);

    ui.column()
        .w_fill()
        .h_fill()
        .bg(tokens.bg_window)
        .children(|ui| {
            // 顶部导航 56 + 1px 分隔线
            ui.column().w_fill().children(|ui| {
                ui.row()
                    .w_fill()
                    .h(HOME_TOPNAV_HEIGHT)
                    .px(SPACE_5)
                    .gap(SPACE_4)
                    .items_center()
                    .bg(tokens.surface)
                    .children(|ui| {
                        ui.text("Docunexus")
                            .text_size(TEXT_TITLE)
                            .text_color(tokens.text)
                            .font(ui_fonts.display);
                        for (view, label) in [(HomeView::Projects, "项目"), (HomeView::Tags, "标签")] {
                            let active = library.view == view;
                            let (_, response) = ui
                                .container(tab_item_style(tokens, active))
                                .children_with_response(|ui| {
                                    ui.text(label)
                                        .text_size(TEXT_BODY)
                                        .text_color(tab_text_color(tokens, active));
                                });
                            if response.clicked() {
                                library.view = view;
                            }
                        }
                        ui.spacer();
                        if super::font_form::font_issue_badge(ui, font_issue) {
                            outcome.font_settings_clicked = true;
                        }
                        ui.text_input(&mut library.search)
                            .placeholder("搜索项目名、说明或标签")
                            .aria_label("搜索项目")
                            .w(HOME_SEARCH_WIDTH);
                        if button(ui, "打开已有项目", ButtonKind::Secondary).clicked() {
                            outcome.folder_request = Some(OPEN_EXISTING_DIALOG_KEY);
                        }
                        if button(ui, "新建项目", ButtonKind::Primary).clicked() {
                            outcome.folder_request = Some(NEW_PROJECT_PARENT_DIALOG_KEY);
                        }
                    });
                ui.container(Style::row().w_fill().h(BORDER_WIDTH).bg(tokens.border));
            });

            // 首次字体引导横幅（S5.9 §3.4）：顶栏下方、内容区上方；不是模态、不遮挡内容。
            match super::font_guide::show_font_guide_banner(
                ui,
                super::font_guide::FontGuideArgs {
                    issue: font_issue,
                    dismissed: font_guide_dismissed,
                    warning: font_guide_warning,
                },
                tokens,
                ui_fonts,
            ) {
                super::font_guide::FontGuideAction::OpenFontSettings => {
                    outcome.font_guide_settings_clicked = true;
                }
                super::font_guide::FontGuideAction::Dismiss => {
                    outcome.font_guide_dismissed_clicked = true;
                }
                super::font_guide::FontGuideAction::None => {}
            }

            // 内容区
            ui.scroll().w_fill().h_fill().children(|ui| {
                ui.column()
                    .w_fill()
                    .px(SPACE_6)
                    .pt(SPACE_5)
                    .pb(SPACE_6)
                    .gap(SPACE_4)
                    .children(|ui| {
                        let heading = match library.view {
                            HomeView::Projects => "项目库",
                            HomeView::Tags => "标签",
                        };
                        ui.text(heading)
                            .text_size(TEXT_DISPLAY)
                            .text_color(tokens.text)
                            .font(ui_fonts.display);

                        // 登记表损坏提示（明显但不阻断）
                        if let Some(reason) = &library.registry_corrupt {
                            let text = format!(
                                "项目登记表损坏，原文件已保留，列表暂按空处理：{reason}"
                            );
                            ui.container(banner_style(tokens)).children(|ui| {
                                ui.text(text.as_str())
                                    .text_size(TEXT_META)
                                    .text_color(banner_text_color(tokens));
                            });
                        }
                        if let Some(error) = &library.error {
                            error_banner(ui, error, tokens);
                        }
                        if let Some(message) = &library.message {
                            ui.text(message.as_str())
                                .text_size(TEXT_META)
                                .text_color(tokens.success);
                        }

                        match library.view {
                            HomeView::Projects => {
                                // 标签筛选 + 排序
                                ui.row()
                                    .w_fill()
                                    .items_center()
                                    .gap(SPACE_2)
                                    .children(|ui| {
                                        let mut chips: Vec<(Option<String>, String)> = vec![(
                                            None,
                                            "全部".to_owned(),
                                        )];
                                        for group in &tag_groups {
                                            chips.push((
                                                Some(group.display.clone()),
                                                group.display.clone(),
                                            ));
                                        }
                                        for (value, label) in chips {
                                            let active = match (&value, &library.tag_filter) {
                                                (None, None) => true,
                                                (Some(v), Some(f)) => {
                                                    v.to_lowercase() == f.to_lowercase()
                                                }
                                                _ => false,
                                            };
                                            let style = chip_style(tokens)
                                                .bg(if active {
                                                    tokens.selected_bg
                                                } else {
                                                    tokens.surface_alt
                                                })
                                                .border(
                                                    BORDER_WIDTH,
                                                    if active {
                                                        tokens.accent
                                                    } else {
                                                        tokens.border
                                                    },
                                                );
                                            let (_, response) = ui
                                                .container(style)
                                                .children_with_response(|ui| {
                                                    ui.text(label.as_str())
                                                        .text_size(TEXT_CAPTION)
                                                        .text_color(if active {
                                                            tokens.text
                                                        } else {
                                                            tokens.text_muted
                                                        });
                                                });
                                            if response.clicked() {
                                                library.tag_filter = value;
                                            }
                                        }
                                        ui.spacer();
                                        let recent = button(
                                            ui,
                                            "最近修改",
                                            if library.sort == ProjectSort::Recent {
                                                ButtonKind::Primary
                                            } else {
                                                ButtonKind::Secondary
                                            },
                                        );
                                        if recent.clicked() {
                                            library.sort = ProjectSort::Recent;
                                        }
                                        let by_name = button(
                                            ui,
                                            "名称",
                                            if library.sort == ProjectSort::Name {
                                                ButtonKind::Primary
                                            } else {
                                                ButtonKind::Secondary
                                            },
                                        );
                                        if by_name.clicked() {
                                            library.sort = ProjectSort::Name;
                                        }
                                    });

                                if library.summaries.is_empty() {
                                    // 空登记表（或损坏按空处理）：还没有项目
                                    home_empty_state(
                                        ui,
                                        "还没有项目",
                                        "新建一个项目，或打开磁盘上已有的项目文件夹。",
                                        tokens,
                                        &mut outcome,
                                    );
                                } else if rows.is_empty() {
                                    // 搜索/筛选无匹配
                                    ui.column()
                                        .w_fill()
                                        .pt(SPACE_6)
                                        .gap(SPACE_3)
                                        .items_center()
                                        .children(|ui| {
                                            ui.text("没有匹配的项目")
                                                .text_size(TEXT_SECTION)
                                                .text_color(tokens.text_muted);
                                            ui.text("没有符合当前搜索或标签筛选的项目。")
                                                .text_size(TEXT_CAPTION)
                                                .text_color(tokens.text_muted);
                                            if button(ui, "清除搜索和筛选", ButtonKind::Primary)
                                                .clicked()
                                            {
                                                library.search.clear();
                                                library.tag_filter = None;
                                            }
                                        });
                                } else {
                                    ui.column().w_fill().children(|ui| {
                                        for model in &rows {
                                            show_project_row(
                                                ui,
                                                model,
                                                library,
                                                &mut outcome,
                                                tokens,
                                                ui_fonts,
                                            );
                                            ui.container(
                                                Style::row()
                                                    .w_fill()
                                                    .h(BORDER_WIDTH)
                                                    .bg(tokens.border),
                                            );
                                        }
                                    });
                                }
                            }
                            HomeView::Tags => {
                                if tag_groups.is_empty() {
                                    ui.column()
                                        .w_fill()
                                        .pt(SPACE_6)
                                        .gap(SPACE_3)
                                        .items_center()
                                        .children(|ui| {
                                            ui.text("还没有项目标签")
                                                .text_size(TEXT_SECTION)
                                                .text_color(tokens.text_muted);
                                            ui.text("为项目添加标签后，这里会列出每个标签和对应的项目数。")
                                                .text_size(TEXT_CAPTION)
                                                .text_color(tokens.text_muted);
                                        });
                                } else {
                                    ui.column().w_fill().children(|ui| {
                                        for group in &tag_groups {
                                            let (_, response) = ui
                                                .container(
                                                    Style::row()
                                                        .w_fill()
                                                        .h(SPACE_7)
                                                        .items_center()
                                                        .px(SPACE_4)
                                                        .gap(SPACE_3)
                                                        .bg(tokens.surface),
                                                )
                                                .children_with_response(|ui| {
                                                    ui.text(group.display.as_str())
                                                        .text_size(TEXT_BODY)
                                                        .text_color(tokens.text)
                                                        .font(ui_fonts.display);
                                                    ui.spacer();
                                                    ui.text(format!("{} 个项目", group.count))
                                                        .text_size(TEXT_CAPTION)
                                                        .text_color(tokens.text_muted);
                                                });
                                            if response.clicked() {
                                                library.view = HomeView::Projects;
                                                library.tag_filter = Some(group.display.clone());
                                            }
                                            ui.container(
                                                Style::row()
                                                    .w_fill()
                                                    .h(BORDER_WIDTH)
                                                    .bg(tokens.border),
                                            );
                                        }
                                    });
                                }
                            }
                        }
                    });
            });
            // 左下角悬浮齿轮：打开全局设置悬浮面板（S5.7 §3.1）；绝对定位，不占内容布局。
            if super::settings_panel::floating_settings_gear(ui, tokens) {
                outcome.settings_clicked = true;
            }
        });

    show_new_project_dialog(ui, library, &mut outcome, tokens);
    if let Some(root) = show_remove_confirm_dialog(ui, library) {
        outcome.remove_confirmed = Some(root);
    }

    outcome
}

fn home_empty_state(
    ui: &mut Ui<'_>,
    title: &str,
    hint: &str,
    tokens: &Tokens,
    outcome: &mut HomeOutcome,
) {
    ui.column()
        .w_fill()
        .pt(SPACE_6)
        .gap(SPACE_3)
        .items_center()
        .children(|ui| {
            ui.text(title)
                .text_size(TEXT_SECTION)
                .text_color(tokens.text_muted);
            ui.text(hint)
                .text_size(TEXT_CAPTION)
                .text_color(tokens.text_muted);
            ui.row().gap(SPACE_2).children(|ui| {
                if button(ui, "新建项目", ButtonKind::Primary).clicked() {
                    outcome.folder_request = Some(NEW_PROJECT_PARENT_DIALOG_KEY);
                }
                if button(ui, "打开已有项目", ButtonKind::Secondary).clicked() {
                    outcome.folder_request = Some(OPEN_EXISTING_DIALOG_KEY);
                }
            });
        });
}

fn show_project_row(
    ui: &mut Ui<'_>,
    model: &RowModel,
    library: &mut LibraryUi,
    outcome: &mut HomeOutcome,
    tokens: &Tokens,
    ui_fonts: UiFonts,
) {
    let broken = model.broken_reason.is_some();
    ui.container(
        project_row_style(tokens)
            .flex_row()
            .items_center()
            .gap(SPACE_3)
            .py(SPACE_1),
    )
    .children(|ui| {
        let (_, row_response) = ui
            .container(
                Style::column()
                    .w_fill()
                    .h_fill()
                    .justify_center()
                    .gap(SPACE_1),
            )
            .children_with_response(|ui| {
                ui.row()
                    .w_fill()
                    .items_center()
                    .gap(SPACE_2)
                    .children(|ui| {
                        ui.text(model.name.as_str())
                            .text_size(TEXT_SECTION)
                            .text_color(if broken {
                                tokens.text_muted
                            } else {
                                tokens.text
                            })
                            .font(ui_fonts.display)
                            .truncate();
                        if model.is_last_opened {
                            chip(ui, "上次打开", tokens);
                        }
                        if broken {
                            ui.text("失效条目")
                                .text_size(TEXT_CAPTION)
                                .text_color(tokens.error);
                        }
                    });
                ui.row()
                    .w_fill()
                    .items_center()
                    .gap(SPACE_2)
                    .children(|ui| {
                        if let Some(reason) = &model.broken_reason {
                            ui.text(format!("路径：{}；原因：{reason}", model.root.display()))
                                .text_size(TEXT_CAPTION)
                                .text_color(tokens.error)
                                .truncate();
                        } else {
                            if let Some(description) = &model.description
                                && !description.trim().is_empty()
                            {
                                ui.text(description.as_str())
                                    .text_size(TEXT_META)
                                    .text_color(tokens.text_muted)
                                    .truncate();
                            }
                            for tag in &model.tags {
                                chip(ui, tag.as_str(), tokens);
                            }
                            ui.spacer();
                            ui.text(format!("文档数：{}", model.doc_count))
                                .text_size(TEXT_CAPTION)
                                .text_color(tokens.text_muted);
                            ui.text(format!(
                                "最近修改：{}",
                                format_modified(model.last_modified)
                            ))
                            .text_size(TEXT_CAPTION)
                            .text_color(tokens.text_muted);
                        }
                    });
            });
        if !broken && row_response.clicked() {
            outcome.open_project = Some(model.root.clone());
        }
        let more = ui
            .button("⋯")
            .small()
            .ghost()
            .aria_label(format!("更多操作：{}", model.name))
            .response();
        ui.dropdown_menu(&more).children(|ui| {
            if ui.menu_item("从项目库移除").clicked() {
                library.pending_remove = Some(PendingRemove {
                    root: model.root.clone(),
                    name: model.name.clone(),
                });
            }
        });
    });
}

fn show_new_project_dialog(
    ui: &mut Ui<'_>,
    library: &mut LibraryUi,
    outcome: &mut HomeOutcome,
    tokens: &Tokens,
) {
    let Some(parent) = library.pending_new_project_parent.clone() else {
        return;
    };
    if !ui.is_dialog_open(NEW_PROJECT_DIALOG_KEY) {
        ui.open_dialog(NEW_PROJECT_DIALOG_KEY);
    }
    let mut cancel_clicked = false;
    let mut submit_clicked = false;
    ui.dialog(NEW_PROJECT_DIALOG_KEY)
        .title("新建项目")
        .children(|ui| {
            ui.text(format!("父目录：{}", parent.display()))
                .text_size(TEXT_CAPTION)
                .text_color(tokens.text_muted);
            ui.text("项目将新建在该父目录下以名称命名的子目录中。")
                .text_size(TEXT_CAPTION)
                .text_color(tokens.text_muted);
            ui.text_input(&mut library.new_project_name)
                .placeholder("输入项目名称")
                .w_fill()
                .autofocus();
            if let Some(error) = &library.new_project_error {
                ui.text(error.as_str())
                    .text_size(TEXT_CAPTION)
                    .text_color(tokens.error);
            }
            ui.row()
                .w_fill()
                .pt(SPACE_2)
                .gap(SPACE_2)
                .justify_end()
                .children(|ui| {
                    if button(ui, "取消", ButtonKind::Secondary).clicked() {
                        cancel_clicked = true;
                    }
                    if button(ui, "创建项目", ButtonKind::Primary).clicked() {
                        submit_clicked = true;
                    }
                });
        });
    if cancel_clicked {
        ui.close_dialog(NEW_PROJECT_DIALOG_KEY);
        library.pending_new_project_parent = None;
        library.new_project_name.clear();
        library.new_project_error = None;
    } else if submit_clicked {
        outcome.submit_new_project = true;
    } else if ui.dialog_dismissed(NEW_PROJECT_DIALOG_KEY) {
        library.pending_new_project_parent = None;
        library.new_project_name.clear();
        library.new_project_error = None;
    }
}

/// 首页行尾菜单与项目设置底部共用的“从项目库移除”确认对话框（S5.4 §3.3.4）：
/// 确认后取走 `pending_remove` 并返回项目根目录，由顶层统一调用
/// [`super::DnxApp::remove_project_from_library`]。取消或关闭则清掉待移除状态。
pub(crate) fn show_remove_confirm_dialog(ui: &mut Ui<'_>, library: &mut LibraryUi) -> Option<PathBuf> {
    let pending = library.pending_remove.clone()?;
    if !ui.is_dialog_open(REMOVE_CONFIRM_DIALOG_KEY) {
        ui.open_dialog(REMOVE_CONFIRM_DIALOG_KEY);
    }
    let description = format!(
        "只从项目库列表移除，不删除项目文件夹和其中的公文、历史与资源。项目位置：{}",
        pending.root.display()
    );
    let confirmed = ui
        .alert_dialog(
            REMOVE_CONFIRM_DIALOG_KEY,
            format!("从项目库移除「{}」？", pending.name),
        )
        .description(description)
        .confirm("从项目库移除")
        .cancel("取消")
        .confirmed();
    if confirmed {
        return library.pending_remove.take().map(|done| done.root);
    }
    if ui.dialog_dismissed(REMOVE_CONFIRM_DIALOG_KEY)
        || !ui.is_dialog_open(REMOVE_CONFIRM_DIALOG_KEY)
    {
        library.pending_remove = None;
    }
    None
}
