//! 模板名 → 模板文件路径。
//!
//! `load_template` 只吃**显式路径**（核心管线 §4.3），名字到路径的拼接与**路径安全
//! 由调用方负责**（技术债务 D-08：管线层不查长度上限、Windows 保留名与非法字符）。
//! 这里只做"名字不能越出模板目录"这一件事——不多发明规则。

use std::path::{Path, PathBuf};

/// 默认模板目录：`%APPDATA%\Docunexus\templates\`（公文版式规范 §11.1）。
pub fn default_template_dir() -> PathBuf {
    let appdata = std::env::var("APPDATA").unwrap_or_else(|_| ".".to_string());
    Path::new(&appdata).join("Docunexus").join("templates")
}

/// 模板名不能越出模板目录。
///
/// 拒绝：空串、路径分隔符、`..`、盘符冒号、控制字符、带 `.toml` 后缀（名字里不带
/// 扩展名）。Windows 保留名（`CON`、`PRN`…）不查——那是界面层建文件时的事（D-08）。
pub fn template_name_problem(name: &str) -> Option<&'static str> {
    if name.is_empty() {
        return Some("是空串");
    }
    if name.contains('/') || name.contains('\\') {
        return Some("含路径分隔符");
    }
    if name.contains(':') {
        return Some("含盘符冒号");
    }
    if name == "." || name == ".." {
        return Some("是 `.` 或 `..`");
    }
    if name.chars().any(char::is_control) {
        return Some("含控制字符");
    }
    if name.to_ascii_lowercase().ends_with(".toml") {
        return Some("带 `.toml` 后缀（模板名不含扩展名）");
    }
    None
}

/// 模板名 → `<目录>/<名字>.toml`。
pub fn template_path(dir: &Path, name: &str) -> Result<PathBuf, String> {
    match template_name_problem(name) {
        Some(reason) => Err(format!("模板名「{name}」不能用：{reason}")),
        None => Ok(dir.join(format!("{name}.toml"))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_plain_name_becomes_a_toml_path() {
        let path = template_path(Path::new("samples/templates"), "内部稿").unwrap();
        assert_eq!(path, PathBuf::from("samples/templates").join("内部稿.toml"));
    }

    #[test]
    fn names_that_could_escape_the_directory_are_rejected() {
        for name in [
            "",
            "..",
            ".",
            "../x",
            "a/b",
            "a\\b",
            "C:x",
            "内部稿.toml",
            "内部稿.TOML",
            "a\u{7}b",
        ] {
            assert!(
                template_name_problem(name).is_some(),
                "「{name}」应被拒绝"
            );
        }
    }

    #[test]
    fn the_error_names_the_offending_name() {
        let err = template_path(Path::new("t"), "../x").expect_err("应报错");
        assert!(err.contains("../x") && err.contains("路径分隔符"), "{err}");
    }
}
