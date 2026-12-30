//! 界面层：唯一允许导入 cpui 的模块树（C-56）。

use std::path::PathBuf;

use cpui::{App, Options, Ui};
use dnx_doc::{load_font_config, load_fonts};

use crate::settings::{AppSettings, SettingsError, ThemePreference, load_settings, save_settings};

pub mod font_gate;
pub mod shell;
pub mod theme;

use font_gate::FontSetupForm;
use shell::ShellState;
use theme::{cpui_theme, WINDOW_HEIGHT, WINDOW_MIN_HEIGHT, WINDOW_MIN_WIDTH, WINDOW_WIDTH};

/// 当前启动阶段：字体门禁页或应用外壳。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AppStage {
    /// 字体配置未配齐或未通过验证，停在字体配置页（C-64）。
    FontGate,
    /// 字体已验证通过，进入外壳。
    Shell,
}

/// 应用顶层 `App` 状态。
pub struct DnxApp {
    settings_path: PathBuf,
    fonts_toml_path: PathBuf,
    settings: AppSettings,
    /// 当前阶段。
    pub stage: AppStage,
    /// 可复用字体配置表单。
    pub font_form: FontSetupForm,
    /// 应用外壳状态。
    pub shell: ShellState,
    /// 需要弹对话框告知作者的配置损坏原因（`ui.toml` 读不出等）。
    pub config_notice: Option<String>,
    config_notice_dialog_opened: bool,
}

impl DnxApp {
    /// 用显式路径构造应用状态并执行启动门禁（`main.rs` 与离屏测试共用同一条路径）。
    pub fn new(settings_path: PathBuf, fonts_toml_path: PathBuf) -> Self {
        let (settings, config_notice) = match load_settings(&settings_path) {
            Ok(s) => (s, None),
            Err(SettingsError::NotFound { .. }) => (AppSettings::default(), None),
            Err(err) => (AppSettings::default(), Some(err.to_string())),
        };

        // 字体门禁（C-64）：load_font_config + load_fonts 任一步失败都进入字体配置页。
        let (stage, font_form) = match load_font_config(&fonts_toml_path) {
            Ok(config) => match load_fonts(&config) {
                Ok(_) => (AppStage::Shell, FontSetupForm::from_config_file(&fonts_toml_path)),
                Err(diags) => {
                    let mut form = FontSetupForm::load_from_config_form(&config);
                    form.last_ok = false;
                    form.messages = diags
                        .into_iter()
                        .map(|d| format!("字体加载失败：{}", d.message))
                        .collect();
                    form.messages.insert(
                        0,
                        format!("字体配置 {} 未通过验证，请检查路径与字体文件：", fonts_toml_path.display()),
                    );
                    (AppStage::FontGate, form)
                }
            },
            Err(err) => {
                let mut form = FontSetupForm::from_config_file(&fonts_toml_path);
                form.last_ok = false;
                form.messages.push(format!(
                    "字体配置尚未就绪：{err}（配置文件路径：{}）",
                    fonts_toml_path.display()
                ));
                (AppStage::FontGate, form)
            }
        };

        Self {
            settings_path,
            fonts_toml_path,
            settings,
            stage,
            font_form,
            shell: ShellState::default(),
            config_notice,
            config_notice_dialog_opened: false,
        }
    }

    /// 当前生效的 `cpui` 主题（每次从 `settings.theme` 推导，切换后自动对齐）。
    pub fn cpui_theme(&self) -> cpui::Theme {
        cpui_theme(self.settings.theme)
    }

    /// 当前主题偏好（只读）。
    pub fn theme_preference(&self) -> ThemePreference {
        self.settings.theme
    }

    fn persist_theme(&mut self, next: ThemePreference) {
        self.settings.theme = next;
        if let Err(err) = save_settings(&self.settings_path, &self.settings) {
            self.config_notice = Some(err.to_string());
        }
    }
}

impl App for DnxApp {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        ui.set_theme(self.cpui_theme());
        let tokens = theme::Tokens::for_preference(self.settings.theme);

        // 配置损坏对话框（首次打开一次；关闭后不再反复弹出）。
        if self.config_notice.is_some() && !self.config_notice_dialog_opened {
            ui.open_dialog("ui-config-notice");
            self.config_notice_dialog_opened = true;
        }
        let mut close_notice = false;
        if let Some(reason) = &self.config_notice {
            ui.dialog("ui-config-notice")
                .title("应用级配置已损坏，已按默认值继续")
                .children(|ui| {
                    ui.text(reason.as_str());
                    ui.text("本次以浅色主题、不打开上次项目继续；保存设置时会覆盖该配置文件。")
                        .muted();
                    if ui.button("知道了").primary().clicked() {
                        close_notice = true;
                    }
                });
        }
        if close_notice {
            ui.close_dialog("ui-config-notice");
            self.config_notice = None;
        }

        match self.stage {
            AppStage::FontGate => {
                if self.font_form.show_gate(ui, &self.fonts_toml_path, &tokens) {
                    self.stage = AppStage::Shell;
                }
            }
            AppStage::Shell => {
                if let Some(next) = shell::show_shell(ui, &mut self.shell, self.settings.theme, &tokens) {
                    self.persist_theme(next);
                }
            }
        }
    }
}

/// 启动桌面应用并阻塞直到窗口关闭。
///
/// `config_dir` 为 `%APPDATA%\Docunexus`（只在 `main.rs` 解析一次）。
pub fn run(config_dir: PathBuf) -> Result<(), Box<dyn std::error::Error>> {
    let options = Options::new("Docunexus")
        .size(WINDOW_WIDTH, WINDOW_HEIGHT)
        .min_size(WINDOW_MIN_WIDTH, WINDOW_MIN_HEIGHT);
    let app = DnxApp::new(config_dir.join("ui.toml"), config_dir.join("fonts.toml"));
    cpui::run(options, app)?;
    Ok(())
}
