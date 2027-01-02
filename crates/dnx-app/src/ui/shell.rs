//! 应用外壳状态与顶层屏幕分发（S5.7 起不再承载旧右侧抽屉）。
//!
//! - 旧四区写作布局与临时抽屉（常规 / 模板库 / 设置）已由 C 方向外框取代：属性在
//!   [`super::editor_screen`] 的悬浮面板，历史在 [`super::history_panel`]，全局设置在
//!   [`super::settings_panel`]（五子页悬浮面板）。
//! - 本文件只保留：外壳项目名（[`ShellState`]）、保存状态合并（[`merge_save_states`]）、
//!   顶层屏幕分发（[`show_screen`]）与每帧统一的设置对话框 / 请求处理入口。
//! - 设置面板打开时，当前屏幕照常渲染在后台（写作页自动保存继续工作），设置覆盖层叠加在
//!   其上；关闭后回到当前真实屏幕。

use cpui::{Key, Ui};

use crate::autosave::SaveState;

use super::theme::Tokens;

/// 外壳界面状态。
#[derive(Debug, Default)]
pub struct ShellState {
    /// 当前项目名；`None` 时显示空态占位。
    pub project_name: Option<String>,
}

/// 顶栏与底部状态栏的空态项目名占位文案。
pub const EMPTY_PROJECT_LABEL: &str = "未打开项目";

/// 合并正文、文档属性与项目属性的保存状态：任一失败即显示失败（取第一条原因）；
/// 否则任一待保存/保存中即“保存中…”；都干净即“已保存”。没有任何目标时返回未修改。
pub(crate) fn merge_save_states(
    editor: Option<&crate::draft::EditorSession>,
    project_attrs: Option<&crate::attrs::ProjectAttrs>,
) -> (bool, bool, Option<String>) {
    let mut has_target = false;
    let mut pending = false;
    let mut failure: Option<String> = None;
    let mut scan = |state: &SaveState| {
        has_target = true;
        match state {
            SaveState::Pending { .. } | SaveState::Saving => pending = true,
            SaveState::Failed { reason } => {
                if failure.is_none() {
                    failure = Some(reason.clone());
                }
            }
            SaveState::Clean => {}
        }
    };
    if let Some(session) = editor {
        scan(session.save_state());
        scan(session.meta_save_state());
    }
    if let Some(attrs) = project_attrs {
        scan(attrs.save_state());
    }
    (has_target, pending, failure)
}

/// 顶层屏幕分发（S5.3 §3.1）：`Home` → 首页项目库，`Project` → 项目页，
/// `Writing` → C 方向写作页外框（S5.5）。
///
/// 设置悬浮面板打开时用一层 `stack` 把面板叠加在当前屏幕之上：当前屏幕仍在后台照常
/// 渲染（不卸载、不切页，写作页自动保存继续）；面板关闭时恢复正常分发，不改变布局。
/// 模板库对话框、备份恢复确认框与备份文件对话框结果每帧统一在此处理一次（无论面板
/// 是否打开、当前在哪一屏），面板覆盖层只负责渲染与返回 outcome。
pub fn show_screen(app: &mut super::DnxApp, ui: &mut Ui<'_>, tokens: &Tokens) {
    // S5.9 §3.2：每帧统一轮询后台字体探测结果（不阻塞；只 try_recv）。
    // 记下唤醒器，供后台探测线程完成后请求重绘（空闲时框架不会自己出下一帧）。
    app.remember_frame_waker(ui.waker());
    app.poll_font_detection();
    let mut panel_outcome = None;
    if app.settings_overlay.open {
        ui.stack().w_fill().h_fill().children(|ui| {
            match app.screen {
                super::Screen::Home => app.show_home_screen(ui, tokens),
                super::Screen::Project => app.show_project_screen(ui, tokens),
                super::Screen::Writing => app.show_writing_screen(ui, tokens),
            }
            panel_outcome = Some(app.show_settings_overlay(ui, tokens));
        });
    } else {
        match app.screen {
            super::Screen::Home => app.show_home_screen(ui, tokens),
            super::Screen::Project => app.show_project_screen(ui, tokens),
            super::Screen::Writing => app.show_writing_screen(ui, tokens),
        }
    }

    // 全局设置相关联动（模板请求 / 模板对话框 / 备份恢复确认 / 备份文件对话框结果）：
    // 每帧处理一次；即使设置面板关闭（例如写作页直接回调或异步结果）也不会丢失。
    app.process_settings_requests(ui, tokens);
    if let Some(outcome) = panel_outcome {
        app.apply_settings_panel_outcome(ui, outcome);
    }

    // Esc 优先级：模态对话框 / 弹出层已在本帧内消费时 `key_pressed` 为 false（先关对话框），
    // 只有没有任何模态对话框或弹出层处理 Esc 时才关闭设置面板。
    if app.settings_overlay.open && ui.key_pressed(Key::Escape) {
        ui.take_key(Key::Escape);
        app.settings_overlay.close();
    }
}
