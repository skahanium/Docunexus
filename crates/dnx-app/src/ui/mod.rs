//! 界面层：唯一允许导入 cpui 的模块树（C-56）。

use cpui::{App, Options, Theme, Ui};

pub mod theme;

/// 占位界面：S4.0 只显示应用名，S4.1 起接入外壳与字体门禁。
struct DnxApp;

impl App for DnxApp {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        ui.text("Docunexus");
    }
}

/// 启动桌面应用并阻塞直到窗口关闭。
///
/// 窗口尺寸与主题按《界面与交互规范》§7.1 默认值（浅色、1280×800）起手。
pub fn run() -> Result<(), Box<dyn std::error::Error>> {
    let options = Options::new("Docunexus")
        .size(1280, 800)
        .theme(Theme::light());
    cpui::run(options, DnxApp)?;
    Ok(())
}
