//! 右侧抽屉的属性页与设置页（S4.5 §3.2 §3.3；《界面与交互规范》§6.1 §6.3）。
//!
//! - 属性页只编辑文档级三项：标题、署名、成文日期。每项一个“在本文档中指定”复选框 +
//!   文本输入框；不勾选时不写文档级键并显示继承自项目默认的值（或“未设置”），勾选时
//!   预填当前生效值。`doc-id` 只读显示在底部。
//! - 字段不完整不阻止保存：有效标题为空时输入框进入错误态（cpui `Field::error` 的
//!   danger 边框）并在下方显示“标题为空，导出时会被拒绝”，草稿照常防抖写盘。
//! - 设置页含外观主题与“项目”分区（项目名称、默认标题、默认署名、默认成文日期四个
//!   可留空输入框，留空即该键不写）。

use std::time::Instant;

use cpui::Ui;
use dnx_doc::{DocMeta, ProjectMeta};

use crate::attrs::ProjectAttrs;
use crate::autosave::SaveState;
use crate::draft::EditorSession;
use crate::settings::ThemePreference;

use super::theme::{CONTROL_HEIGHT, SPACE_3, TEXT_CAPTION, TEXT_SECTION, Tokens};

/// 文档级三个可编辑属性字段。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Field {
    /// 标题。
    Title,
    /// 署名。
    Signature,
    /// 成文日期。
    Date,
}

impl Field {
    fn label(self) -> &'static str {
        match self {
            Self::Title => "标题",
            Self::Signature => "署名",
            Self::Date => "成文日期",
        }
    }

    fn project_value(self, project: &ProjectMeta) -> Option<&str> {
        match self {
            Self::Title => project.title.as_deref(),
            Self::Signature => project.signature.as_deref(),
            Self::Date => project.date.as_deref(),
        }
    }

    fn doc_slot(self, doc: &mut DocMeta) -> &mut Option<String> {
        match self {
            Self::Title => &mut doc.title,
            Self::Signature => &mut doc.signature,
            Self::Date => &mut doc.date,
        }
    }
}

/// 当前生效的标题：文档级有该键就用文档级的值（含显式空串），否则回落项目级默认。
pub fn effective_title(doc: &DocMeta, project: &ProjectMeta) -> String {
    match &doc.title {
        Some(value) => value.clone(),
        None => project.title.clone().unwrap_or_default(),
    }
}

/// 有效标题是否为空（**空串**）。
///
/// 口径与管线层 `dnx_doc::load_meta` 一致：它只拒绝空串标题，纯空白标题照常放行，
/// 所以界面也不对纯空白标题谎报“导出时会被拒绝”。
pub fn title_is_empty(doc: &DocMeta, project: &ProjectMeta) -> bool {
    effective_title(doc, project).is_empty()
}

/// 不勾选“在本文档中指定”时的说明文字：继承自项目默认的值，项目级也没有时为“未设置”。
fn inherited_caption(value: Option<&str>) -> String {
    match value.filter(|text| !text.is_empty()) {
        Some(value) => format!("继承自项目默认：{value}"),
        None => "未设置".to_owned(),
    }
}

/// 渲染一个属性字段行；返回本帧该字段草稿是否变化。
fn field_row(
    ui: &mut Ui<'_>,
    session: &mut EditorSession,
    field: Field,
    project: &ProjectMeta,
    tokens: &Tokens,
) -> bool {
    let inherited = field.project_value(project).unwrap_or_default().to_owned();
    let error = (field == Field::Title && title_is_empty(&session.doc_meta, project))
        .then_some("标题为空，导出时会被拒绝");
    let mut changed = false;

    ui.field(field.label())
        .when_some(error, |label, text| label.error(text))
        .children(|ui| {
            let slot = field.doc_slot(&mut session.doc_meta);
            let mut specified = slot.is_some();
            if ui.checkbox(&mut specified, "在本文档中指定").changed() {
                if specified {
                    // 从不勾选变为勾选：预填当前生效的值，避免作者一勾选就变成空串。
                    *slot = Some(inherited.clone());
                } else {
                    *slot = None;
                }
                changed = true;
            }
            if let Some(text) = slot.as_mut() {
                if ui
                    .text_input(text)
                    .aria_label(format!("{}（文档级）", field.label()))
                    .w_fill()
                    .h(CONTROL_HEIGHT)
                    .changed()
                {
                    changed = true;
                }
            } else {
                // 不勾选：输入框禁用且不显示文档级值；继承值在下方说明文字里。
                let mut shown = String::new();
                ui.text_input(&mut shown)
                    .aria_label(format!("{}（文档级）", field.label()))
                    .w_fill()
                    .h(CONTROL_HEIGHT)
                    .disabled(true);
            }
            if slot.is_none() {
                ui.text(inherited_caption(field.project_value(project)))
                    .text_size(TEXT_CAPTION)
                    .text_color(tokens.text_muted);
            }
        });
    changed
}

/// 渲染属性页（抽屉“属性”标签）。
pub fn show_meta_page(
    ui: &mut Ui<'_>,
    session: &mut EditorSession,
    project_meta: Option<&ProjectMeta>,
    tokens: &Tokens,
) {
    let project = project_meta.cloned().unwrap_or_default();
    ui.column()
        .w_fill()
        .gap(SPACE_3)
        .children(|ui| {
            if let SaveState::Failed { reason } = session.meta_save_state() {
                ui.text(format!("保存失败：{reason}"))
                    .text_size(TEXT_CAPTION)
                    .text_color(tokens.error);
            }
            let now = Instant::now();
            let mut changed = false;
            changed |= field_row(ui, session, Field::Title, &project, tokens);
            changed |= field_row(ui, session, Field::Signature, &project, tokens);
            changed |= field_row(ui, session, Field::Date, &project, tokens);
            if changed {
                session.mark_meta_dirty(now);
            }
            ui.text(format!("doc-id：{}", session.doc_meta.doc_id))
                .text_size(TEXT_CAPTION)
                .text_color(tokens.text_muted);
        });
}

/// 设置页一帧的交互结果。
#[derive(Debug, Default)]
pub struct SettingsOutcome {
    /// 切换主题请求。
    pub theme_changed: Option<ThemePreference>,
}

/// 渲染设置页（抽屉“设置”标签）：外观主题 + 项目分区（项目级默认四项）。
pub fn show_settings_page(
    ui: &mut Ui<'_>,
    theme_pref: ThemePreference,
    project_attrs: Option<&mut ProjectAttrs>,
    tokens: &Tokens,
) -> SettingsOutcome {
    let mut outcome = SettingsOutcome::default();
    ui.column()
        .w_fill()
        .gap(SPACE_3)
        .children(|ui| {
            ui.text("外观主题")
                .text_size(TEXT_SECTION)
                .text_color(tokens.text);
            let mut current = theme_pref;
            if ui
                .select(
                    &mut current,
                    &[
                        (ThemePreference::Light, "浅色"),
                        (ThemePreference::Dark, "深色"),
                    ],
                )
                .changed()
            {
                outcome.theme_changed = Some(current);
            }

            ui.text("项目")
                .text_size(TEXT_SECTION)
                .text_color(tokens.text);
            match project_attrs {
                None => {
                    ui.text("尚未打开项目")
                        .text_size(TEXT_CAPTION)
                        .text_color(tokens.text_muted);
                }
                Some(attrs) => {
                    if let Some(reason) = &attrs.load_error {
                        ui.text(format!(
                            "项目级属性读取失败，为避免覆盖原文件未写盘：{reason}"
                        ))
                        .text_size(TEXT_CAPTION)
                        .text_color(tokens.error);
                    }
                    if let SaveState::Failed { reason } = attrs.save_state() {
                        ui.text(format!("保存失败：{reason}"))
                            .text_size(TEXT_CAPTION)
                            .text_color(tokens.error);
                    }
                    let now = Instant::now();
                    let mut changed = false;
                    let fields: [(&str, &mut String); 4] = [
                        ("项目名称", &mut attrs.name),
                        ("默认标题", &mut attrs.title),
                        ("默认署名", &mut attrs.signature),
                        ("默认成文日期", &mut attrs.date),
                    ];
                    for (label, value) in fields {
                        ui.field(label).children(|ui| {
                            if ui
                                .text_input(value)
                                .w_fill()
                                .h(CONTROL_HEIGHT)
                                .changed()
                            {
                                changed = true;
                            }
                        });
                    }
                    if changed {
                        attrs.sync_draft(now);
                    }
                }
            }
        });
    outcome
}

#[cfg(test)]
mod tests {
    use super::*;

    fn doc(title: Option<&str>) -> DocMeta {
        DocMeta {
            doc_id: "doc-test".to_owned(),
            title: title.map(str::to_owned),
            signature: None,
            date: None,
        }
    }

    fn project(title: Option<&str>) -> ProjectMeta {
        ProjectMeta {
            title: title.map(str::to_owned),
            ..ProjectMeta::default()
        }
    }

    #[test]
    fn effective_title_prefers_doc_level_including_blank_and_falls_back_to_project() {
        assert_eq!(effective_title(&doc(Some("文档标题")), &project(Some("项目标题"))), "文档标题");
        assert_eq!(
            effective_title(&doc(Some("")), &project(Some("项目标题"))),
            "",
            "文档级显式空串不回落项目级"
        );
        assert_eq!(effective_title(&doc(None), &project(Some("项目标题"))), "项目标题");
        assert_eq!(effective_title(&doc(None), &project(None)), "");
    }

    #[test]
    fn title_is_empty_matches_pipeline_blank_only() {
        assert!(title_is_empty(&doc(Some("")), &project(Some("项目标题"))));
        assert!(title_is_empty(&doc(None), &project(None)));
        assert!(!title_is_empty(&doc(None), &project(Some("项目标题"))));
        assert!(
            !title_is_empty(&doc(Some("   ")), &project(None)),
            "纯空白标题管线层不拒绝，界面也不谎报导出被拒"
        );
    }

    #[test]
    fn inherited_caption_names_project_value_or_says_unset() {
        assert_eq!(inherited_caption(Some("某某办公室")), "继承自项目默认：某某办公室");
        assert_eq!(inherited_caption(Some("")), "未设置");
        assert_eq!(inherited_caption(None), "未设置");
    }
}
