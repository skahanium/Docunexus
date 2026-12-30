//! `dnx-app` 可执行入口：解析 `%APPDATA%\Docunexus\`（全程只解析这一次）并启动界面层。

#![forbid(unsafe_code)]

use std::path::PathBuf;

fn config_dir() -> PathBuf {
    match std::env::var_os("APPDATA").filter(|v| !v.is_empty()) {
        Some(appdata) => PathBuf::from(appdata).join("Docunexus"),
        None => {
            let profile = std::env::var_os("USERPROFILE")
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from("."));
            profile.join("AppData").join("Roaming").join("Docunexus")
        }
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    dnx_app::ui::run(config_dir())
}
