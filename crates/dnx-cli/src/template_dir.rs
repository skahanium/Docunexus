//! 模板目录的默认位置。
//!
//! 模板名 → 模板文件路径的规则只有一份，在 `dnx-doc`（[`dnx_doc::template_path`] /
//! [`dnx_doc::template_name_problem`]）：`load_template` 只吃**显式路径**（核心管线 §4.3），
//! 名字到路径的拼接与**路径安全由调用方负责**（技术债务 D-08：管线层不查长度上限、
//! Windows 保留名与非法字符），所以这条规则放在管线层的模板模块里，命令行与界面层共用。
//! 这里只补"默认模板目录在哪"这一件命令行自己的事。

use std::path::{Path, PathBuf};

pub use dnx_doc::template_path;

/// 默认模板目录：`%APPDATA%\Docunexus\templates\`（公文版式规范 §11.1）。
pub fn default_template_dir() -> PathBuf {
    let appdata = std::env::var("APPDATA").unwrap_or_else(|_| ".".to_string());
    Path::new(&appdata).join("Docunexus").join("templates")
}

#[cfg(test)]
mod tests {
    use super::*;
    use dnx_doc::template_name_problem;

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
