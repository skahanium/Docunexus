//! `dnx-app` 可执行入口：只做进程启动，cpui 的启动调用放在 `ui/` 内（C-56）。
//!
//! 编排层与界面层的分界见《界面与交互规范》§2.1。

#![forbid(unsafe_code)]

fn main() -> Result<(), Box<dyn std::error::Error>> {
    dnx_app::ui::run()?;
    Ok(())
}
