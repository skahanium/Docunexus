//! 导出对话框与待补要素清单（S4.7 §3.2 §3.3；《界面与交互规范》§5.3）。
//!
//! 只做显示与收集请求：模板下拉、校验结果区（计数 + 全部诊断 + 模板错误）、“导出…” / “取消”，
//! 以及导出成功后的只读待补要素清单。读盘、校验、渲染与写盘都由顶层 `DnxApp` 经
//! [`crate::export`] 执行；本页不碰任何文件。

use cpui::Ui;
use dnx_core::Level;

use crate::export::{ExportCheck, TemplateChoice};

use super::theme::{SPACE_1, SPACE_2, SPACE_3, TEXT_BODY, TEXT_CAPTION, TEXT_META, Tokens};

/// 导出对话框的 key。
pub const EXPORT_DIALOG_KEY: &str = "export-dialog";
/// 当前公文导出时选保存路径的对话框 key。
pub const EXPORT_SAVE_KEY: &str = "export-save";
/// 历史版本另存时选保存路径的对话框 key。
pub const VERSION_SAVE_KEY: &str = "export-version-save";
/// 待补要素清单对话框的 key。
pub const MISSING_ITEMS_DIALOG_KEY: &str = "export-missing-items";

/// 待补要素清单（C-67、D-11）：这些要素不属于本产品，**不写进 docx、不改版式**，
/// 由作者在导出后的 Word 里手工补齐。每次导出都提示，不提供“不再提示”。
pub const MISSING_ITEMS: [&str; 8] = [
    "发文机关标志（红头）",
    "发文字号",
    "密级",
    "紧急程度",
    "主送机关",
    "抄送机关",
    "印发机关与印发日期",
    "版记",
];

/// 模板下拉里的一项。
#[derive(Debug, Clone)]
pub struct TemplateOption {
    /// 选中它时的取值。
    pub choice: TemplateChoice,
    /// 下拉里显示的文字（不合法的带“（校验不通过）”）。
    pub label: String,
    /// 是否可选（不合法的模板列在末尾、不可选）。
    pub selectable: bool,
}

/// 导出对话框一帧收集到的请求。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExportRequest {
    /// 换了一个模板：重新校验一次。
    SelectTemplate(TemplateChoice),
    /// 点“导出…”：先落盘再校验一次，通过才弹保存路径对话框。
    Export,
    /// 点“去配置字体”：由顶层关闭导出对话框并打开设置悬浮面板“字体”子页（S5.8 §3.4）。
    OpenFontSettings,
}

/// 导出对话框的界面状态（纯界面状态；读盘与写盘都在顶层 `DnxApp`）。
#[derive(Debug, Default)]
pub struct ExportUi {
    /// 模板下拉的选项：内置默认模板、通过校验的自定义模板、末尾不合法的模板。
    pub options: Vec<TemplateOption>,
    /// 当前选中的模板。
    pub selected: TemplateChoice,
    /// 最近一次校验结果。
    pub check: Option<ExportCheck>,
    /// 校验跑不起来的原因（读不出正文 / 字体配置等）。
    pub check_error: Option<String>,
    /// 最近一次导出操作的结果或失败原因（含完整路径）。
    pub message: Option<String>,
    /// 导出成功后请求关闭导出对话框（由顶层在下一帧 `close_dialog`）。
    pub close_requested: bool,
    /// 最近一次请求弹保存路径对话框时**交给对话框的默认文件名**（当前生效标题 + `.docx`；
    /// 历史版本另存时是 `<标题>-<提交前 8 位>.docx`）。顶层把它原样传给
    /// `FileDialog::save_file().file_name(..)`，所以断言这个字段就是断言对话框拿到的默认名。
    pub save_default_name: Option<String>,
    /// 待补要素清单是否要显示（导出成功后置真）。
    pub missing_items_open: bool,
    /// 最近一次成功导出的完整路径（待补要素清单里一并显示）。
    pub exported_path: Option<String>,
    /// 本帧收集到的请求。
    pub requests: Vec<ExportRequest>,
}

/// 级别文字。
fn level_text(level: Level) -> &'static str {
    match level {
        Level::Error => "错误",
        Level::Warning => "警告",
    }
}

/// 校验结果区：计数一行；有错误时列出全部诊断（级别、位置、消息）与模板错误。
fn show_check(ui: &mut Ui<'_>, state: &ExportUi, tokens: &Tokens) {
    if let Some(reason) = &state.check_error {
        ui.text(format!("无法校验：{reason}"))
            .text_size(TEXT_CAPTION)
            .text_color(tokens.error);
        return;
    }
    let Some(check) = &state.check else {
        ui.text("正在校验…")
            .text_size(TEXT_CAPTION)
            .text_color(tokens.text_muted);
        return;
    };

    ui.text(format!(
        "错误 {} · 警告 {}（模板：{}）",
        check.error_count, check.warning_count, check.template
    ))
    .text_size(TEXT_META)
    .text_color(if check.can_export {
        tokens.text
    } else {
        tokens.error
    });

    if check.font_blocked {
        ui.text("字体未配置或配置异常：缺字检查未启用，已阻止导出；请到设置 → 字体配置 处理后重试。")
            .text_size(TEXT_CAPTION)
            .text_color(tokens.error);
    }

    if check.views.is_empty() && check.template_errors.is_empty() && !check.font_blocked {
        ui.text("校验通过，可以导出。")
            .text_size(TEXT_CAPTION)
            .text_color(tokens.text_muted);
        return;
    }

    ui.scroll().w_fill().h(220.0).children(|ui| {
        ui.column()
            .w_fill()
            .gap(SPACE_1)
            .children(|ui| {
                if !check.template_errors.is_empty() {
                    ui.text("模板错误")
                        .text_size(TEXT_CAPTION)
                        .text_color(tokens.text_muted);
                    for reason in &check.template_errors {
                        ui.text(format!("错误 · 模板 · {reason}"))
                            .text_size(TEXT_CAPTION)
                            .text_color(tokens.error);
                    }
                }
                if !check.views.is_empty() {
                    ui.text("正文与属性诊断")
                        .text_size(TEXT_CAPTION)
                        .text_color(tokens.text_muted);
                    for view in &check.views {
                        let color = match view.level {
                            Level::Error => tokens.error,
                            Level::Warning => tokens.warning,
                        };
                        let position = view
                            .position
                            .as_deref()
                            .map(|text| format!("{text} · "))
                            .unwrap_or_default();
                        ui.text(format!(
                            "{} · {position}{}",
                            level_text(view.level),
                            view.message
                        ))
                        .text_size(TEXT_CAPTION)
                        .text_color(color);
                    }
                }
            });
    });
}

/// 渲染导出对话框：模板下拉、校验结果区、“导出…”（有 error 或模板错误时禁用）与“取消”。
pub fn show_export_dialog(ui: &mut Ui<'_>, state: &mut ExportUi, tokens: &Tokens) {
    ui.dialog(EXPORT_DIALOG_KEY).title("导出 docx").children(|ui| {
        ui.text("模板")
            .text_size(TEXT_BODY)
            .text_color(tokens.text);
        // 下拉要同时借用选项与当前值：先把选项克隆成本地一份。
        let options: Vec<(TemplateChoice, String)> = state
            .options
            .iter()
            .map(|option| (option.choice.clone(), option.label.clone()))
            .collect();
        let disabled: Vec<TemplateChoice> = state
            .options
            .iter()
            .filter(|option| !option.selectable)
            .map(|option| option.choice.clone())
            .collect();
        let mut current = state.selected.clone();
        if ui
            .select(&mut current, &options)
            .aria_label("导出模板")
            .disabled_options(&disabled)
            .changed()
        {
            state.requests.push(ExportRequest::SelectTemplate(current.clone()));
        }
        state.selected = current;

        ui.text("校验结果")
            .text_size(TEXT_BODY)
            .text_color(tokens.text);
        show_check(ui, state, tokens);

        if let Some(message) = &state.message {
            ui.text(message.as_str())
                .text_size(TEXT_CAPTION)
                .text_color(tokens.text_muted);
        }

        let font_blocked = state
            .check
            .as_ref()
            .is_some_and(|check| check.font_blocked);
        ui.row()
            .w_fill()
            .pt(SPACE_2)
            .gap(SPACE_2)
            .justify_end()
            .children(|ui| {
                if font_blocked && ui.button("去配置字体").clicked() {
                    state.requests.push(ExportRequest::OpenFontSettings);
                }
                if ui.button("取消").clicked() {
                    ui.close_dialog(EXPORT_DIALOG_KEY);
                }
                let enabled = state.check_error.is_none()
                    && state.check.as_ref().is_some_and(|check| check.can_export);
                if ui
                    .button("导出…")
                    .primary()
                    .aria_label("确认导出")
                    .disabled(!enabled)
                    .clicked()
                {
                    state.requests.push(ExportRequest::Export);
                }
            });
    });

    // Esc / 点击遮罩关闭导出对话框：清掉上一次的提示，不影响校验结果。
    if ui.dialog_dismissed(EXPORT_DIALOG_KEY) {
        state.message = None;
    }
}

/// 渲染待补要素清单（只读）：导出成功后每次都出现，不提供“不再提示”。
pub fn show_missing_items_dialog(ui: &mut Ui<'_>, state: &mut ExportUi, tokens: &Tokens) {
    if state.missing_items_open && !ui.is_dialog_open(MISSING_ITEMS_DIALOG_KEY) {
        ui.open_dialog(MISSING_ITEMS_DIALOG_KEY);
    }
    ui.dialog(MISSING_ITEMS_DIALOG_KEY)
        .title("以下要素需要在 Word 里手工补齐")
        .children(|ui| {
            if let Some(path) = &state.exported_path {
                ui.text(format!("已导出：{path}"))
                    .text_size(TEXT_CAPTION)
                    .text_color(tokens.text_muted);
            }
            ui.text("这些要素不属于本产品，不写进 docx、不改版式，请在导出后的 Word 里手工补齐：")
                .text_size(TEXT_BODY)
                .text_color(tokens.text);
            ui.column()
                .w_fill()
                .gap(SPACE_1)
                .pt(SPACE_2)
                .children(|ui| {
                    for item in MISSING_ITEMS {
                        ui.text(format!("· {item}"))
                            .text_size(TEXT_META)
                            .text_color(tokens.text);
                    }
                });
            ui.row()
                .w_fill()
                .pt(SPACE_3)
                .gap(SPACE_2)
                .justify_end()
                .children(|ui| {
                    if ui.button("知道了").primary().clicked() {
                        state.missing_items_open = false;
                        ui.close_dialog(MISSING_ITEMS_DIALOG_KEY);
                    }
                });
        });
    if ui.dialog_dismissed(MISSING_ITEMS_DIALOG_KEY) {
        state.missing_items_open = false;
    }
}
