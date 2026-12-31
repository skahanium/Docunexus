//! 模板目录与模板名 → 路径的 helpers（技术债务 D-08 的口径：只拦"名字能越出模板目录"的情形，
//! 不查长度上限、Windows 保留名与非法字符）。
//!
//! `load_template` / `save_template` 只吃**显式路径**（核心管线 §4.3），名字到路径的拼接
//! 与路径安全由调用方负责；默认模板目录、`template_name_problem` 与 `template_path` 放在
//! 这里，`dnx-cli` 与 `dnx-app` 共用同一份规则，不各写一遍。

use std::path::{Path, PathBuf};

/// 默认模板目录：`%APPDATA%\Docunexus\templates\`（公文版式规范 §11.1）。
pub fn default_template_dir() -> PathBuf {
    let appdata = std::env::var("APPDATA").unwrap_or_else(|_| ".".to_string());
    Path::new(&appdata).join("Docunexus").join("templates")
}

/// 模板名不能越出模板目录。
///
/// 拒绝：空串、路径分隔符、`..`、盘符冒号、控制字符、带 `.toml` 后缀（名字里不带扩展名）。
/// Windows 保留名（`CON`、`PRN`…）与长度上限不查（技术债务 D-08：不发明规则）。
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

/// 模板名 → `<目录>/<名字>.toml`；名字越界时返回给用户看的原因。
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
        assert_eq!(template_name_problem("内部稿"), None);
    }

    #[test]
    fn the_error_names_the_offending_name() {
        let err = template_path(Path::new("t"), "../x").expect_err("应报错");
        assert!(err.contains("../x") && err.contains("路径分隔符"), "{err}");
    }
}
