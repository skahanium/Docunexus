//! 应用级配置 `ui.toml` 读写（《界面与交互规范》§7.1，编排层，不依赖 cpui）。
//!
//! 文件位置由调用方给出显式路径（`main.rs` 解析 `%APPDATA%\Docunexus\ui.toml`，测试传临时目录）。
//! 四个键：`theme`（`"light"` / `"dark"`）、`font_guide_dismissed`（布尔，缺省 `false`）、
//! `default_template`、`last_project`（后两个可选）。
//!
//! 结果区分四种语义：
//! - 文件不存在 → 返回 [`SettingsError::NotFound`]：界面在首次启动时不弹“配置损坏”对话框，
//!   直接按默认配置继续；
//! - 读不出 / 不是合法 TOML / 白名单外键 / 类型错 → [`SettingsError::Unreadable`] /
//!   [`SettingsError::Corrupted`] / [`SettingsError::UnknownKey`] / [`SettingsError::InvalidType`]：
//!   界面弹对话框告知作者，并按默认值继续；
//! - `theme` 取值不是 `light` / `dark` → [`SettingsError::InvalidThemeValue`]。

use std::fmt;
use std::path::{Path, PathBuf};

use dnx_doc::write_atomically;
use toml::Table;

/// 应用主题偏好（对应 TOML `theme` 键的 `"light"` / `"dark"`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ThemePreference {
    /// 浅色主题（缺省）。
    #[default]
    Light,
    /// 深色主题。
    Dark,
}

impl ThemePreference {
    /// 对应的 TOML 字符串值。
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Light => "light",
            Self::Dark => "dark",
        }
    }
}

/// 应用级配置四项。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppSettings {
    /// 主题（缺省浅色）。
    pub theme: ThemePreference,
    /// 是否关闭了首次字体引导横幅（缺省 `false`；S5.9 §3.4）。
    pub font_guide_dismissed: bool,
    /// 默认导出模板名（不含 `.toml`）；`None` 表示用内置默认模板 `标准公文`。
    pub default_template: Option<String>,
    /// 上次打开的项目根目录；`None` 表示没有。
    pub last_project: Option<String>,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            theme: ThemePreference::Light,
            font_guide_dismissed: false,
            default_template: None,
            last_project: None,
        }
    }
}

/// 配置读写错误。
#[derive(Debug)]
pub enum SettingsError {
    /// 文件不存在（首次启动的正常情形，不弹“损坏”对话框）。
    NotFound {
        /// 配置文件路径。
        path: PathBuf,
    },
    /// 文件存在但读不出（权限、编码等）。
    Unreadable {
        /// 配置文件路径。
        path: PathBuf,
        /// 原因。
        reason: String,
    },
    /// 内容不是合法 TOML。
    Corrupted {
        /// 配置文件路径。
        path: PathBuf,
        /// 解析器给出的原因。
        reason: String,
    },
    /// 白名单之外的键。
    UnknownKey {
        /// 配置文件路径。
        path: PathBuf,
        /// 非法键名。
        key: String,
    },
    /// 键的类型不对。
    InvalidType {
        /// 配置文件路径。
        path: PathBuf,
        /// 键名。
        key: String,
        /// 期望类型。
        expected: &'static str,
    },
    /// `theme` 取值不是 `light` / `dark`。
    InvalidThemeValue {
        /// 配置文件路径。
        path: PathBuf,
        /// 实际值。
        value: String,
    },
    /// 写盘失败。
    WriteFailed {
        /// 目标路径。
        path: PathBuf,
        /// 原因。
        reason: String,
    },
}

impl fmt::Display for SettingsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotFound { path } => write!(f, "配置文件 {} 不存在", path.display()),
            Self::Unreadable { path, reason } => {
                write!(f, "配置读不出（{}）：{reason}", path.display())
            }
            Self::Corrupted { path, reason } => {
                write!(f, "配置损坏（{}）：不是合法的 TOML：{reason}", path.display())
            }
            Self::UnknownKey { path, key } => write!(
                f,
                "配置损坏（{}）：白名单之外的键 `{key}`（只允许 theme、font_guide_dismissed、default_template、last_project）",
                path.display()
            ),
            Self::InvalidType {
                path,
                key,
                expected,
            } => write!(
                f,
                "配置损坏（{}）：键 `{key}` 的类型不对，应为{expected}",
                path.display()
            ),
            Self::InvalidThemeValue { path, value } => write!(
                f,
                "配置取值不合法（{}）：theme 只能是 \"light\" 或 \"dark\"，实际为 \"{value}\"",
                path.display()
            ),
            Self::WriteFailed { path, reason } => {
                write!(f, "写不出配置文件（{}）：{reason}", path.display())
            }
        }
    }
}

impl std::error::Error for SettingsError {}

const ALLOWED_KEYS: &[&str] = &[
    "theme",
    "font_guide_dismissed",
    "default_template",
    "last_project",
];

/// 从显式路径读取 `ui.toml`。
pub fn load_settings(path: &Path) -> Result<AppSettings, SettingsError> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            return Err(SettingsError::NotFound {
                path: path.to_path_buf(),
            });
        }
        Err(err) => {
            return Err(SettingsError::Unreadable {
                path: path.to_path_buf(),
                reason: err.to_string(),
            });
        }
    };

    let root: Table = text.parse::<Table>().map_err(|err| SettingsError::Corrupted {
        path: path.to_path_buf(),
        reason: err.to_string(),
    })?;

    for key in root.keys() {
        if !ALLOWED_KEYS.contains(&key.as_str()) {
            return Err(SettingsError::UnknownKey {
                path: path.to_path_buf(),
                key: key.clone(),
            });
        }
    }

    let theme = match root.get("theme") {
        None => ThemePreference::Light,
        Some(value) => match value.as_str() {
            Some("light") => ThemePreference::Light,
            Some("dark") => ThemePreference::Dark,
            Some(other) => {
                return Err(SettingsError::InvalidThemeValue {
                    path: path.to_path_buf(),
                    value: other.to_owned(),
                });
            }
            None => {
                return Err(SettingsError::InvalidType {
                    path: path.to_path_buf(),
                    key: "theme".to_owned(),
                    expected: "字符串",
                });
            }
        },
    };

    Ok(AppSettings {
        theme,
        font_guide_dismissed: optional_bool(path, &root, "font_guide_dismissed")?,
        default_template: optional_string(path, &root, "default_template")?,
        last_project: optional_string(path, &root, "last_project")?,
    })
}

fn optional_bool(path: &Path, root: &Table, key: &str) -> Result<bool, SettingsError> {
    match root.get(key) {
        None => Ok(false),
        Some(value) => match value.as_bool() {
            Some(flag) => Ok(flag),
            None => Err(SettingsError::InvalidType {
                path: path.to_path_buf(),
                key: key.to_owned(),
                expected: "布尔值",
            }),
        },
    }
}

fn optional_string(
    path: &Path,
    root: &Table,
    key: &str,
) -> Result<Option<String>, SettingsError> {
    match root.get(key) {
        None => Ok(None),
        Some(value) => match value.as_str() {
            Some(text) => Ok(Some(text.to_owned())),
            None => Err(SettingsError::InvalidType {
                path: path.to_path_buf(),
                key: key.to_owned(),
                expected: "字符串",
            }),
        },
    }
}

/// 把配置写到显式路径（`write_atomically` 原子写）。
///
/// `theme` 与 `font_guide_dismissed` 总是写出；`default_template` / `last_project` 为 `None` 时不写对应键。
/// 字符串值写成单引号字面量避免 Windows 路径反斜杠转义（含单引号时退回双引号并转义）。
pub fn save_settings(path: &Path, settings: &AppSettings) -> Result<(), SettingsError> {
    let mut text = format!(
        "theme = '{}'\nfont_guide_dismissed = {}\n",
        settings.theme.as_str(),
        settings.font_guide_dismissed
    );
    if let Some(template) = &settings.default_template {
        push_toml_string(&mut text, "default_template", template);
    }
    if let Some(project) = &settings.last_project {
        push_toml_string(&mut text, "last_project", project);
    }

    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent).map_err(|err| SettingsError::WriteFailed {
            path: path.to_path_buf(),
            reason: err.to_string(),
        })?;
    }
    write_atomically(path, text.as_bytes()).map_err(|err| SettingsError::WriteFailed {
        path: path.to_path_buf(),
        reason: err.to_string(),
    })
}

fn push_toml_string(out: &mut String, key: &str, value: &str) {
    out.push_str(&format!("{key} = {}\n", toml_string_literal(value)));
}

/// 把一个字符串写成 TOML 字面量：默认单引号（Windows 路径反斜杠不转义），
/// 含单引号时退回双引号并转义反斜杠与双引号。登记表（`library.rs`）复用同一规则。
pub(crate) fn toml_string_literal(value: &str) -> String {
    if value.contains('\'') {
        let escaped = value.replace('\\', "\\\\").replace('"', "\\\"");
        format!("\"{escaped}\"")
    } else {
        format!("'{value}'")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(tag: &str) -> Self {
            static SEQ: AtomicU64 = AtomicU64::new(0);
            let seq = SEQ.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!(
                "dnx-settings-test-{}-{seq}-{tag}",
                std::process::id()
            ));
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }

        fn join(&self, name: &str) -> PathBuf {
            self.0.join(name)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            std::fs::remove_dir_all(&self.0).ok();
        }
    }

    #[test]
    fn round_trips_all_four_keys_and_omitted_optional_keys_read_defaults() {
        let dir = TempDir::new("roundtrip");
        let path = dir.join("sub/ui.toml");

        let full = AppSettings {
            theme: ThemePreference::Dark,
            font_guide_dismissed: true,
            default_template: Some("内部稿".to_owned()),
            last_project: Some(r"D:\公文 项目\2026".to_owned()),
        };
        save_settings(&path, &full).expect("写入成功");
        assert_eq!(load_settings(&path).unwrap(), full);
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("font_guide_dismissed = true"), "{text}");

        let minimal = AppSettings::default();
        save_settings(&path, &minimal).expect("覆盖写入成功");
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(!text.contains("default_template"), "{text}");
        assert!(!text.contains("last_project"), "{text}");
        assert!(
            text.contains("font_guide_dismissed = false"),
            "font_guide_dismissed 总是写出：{text}"
        );
        let back = load_settings(&path).unwrap();
        assert_eq!(back.theme, ThemePreference::Light);
        assert!(!back.font_guide_dismissed);
        assert_eq!(back.default_template, None);
        assert_eq!(back.last_project, None);

        // 深色主题 + 省略可选键：theme 保留，两个可选键不写、读回为 None；关闭标记缺省 false
        let dark_only = AppSettings {
            theme: ThemePreference::Dark,
            font_guide_dismissed: false,
            default_template: None,
            last_project: None,
        };
        save_settings(&path, &dark_only).expect("写入深色配置成功");
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(!text.contains("default_template"), "{text}");
        assert!(!text.contains("last_project"), "{text}");
        assert_eq!(load_settings(&path).unwrap(), dark_only);

        // 旧版 ui.toml 没有 font_guide_dismissed：按 false 读回，不报错
        std::fs::write(&path, "theme = 'dark'\ndefault_template = '内部稿'\n").unwrap();
        let legacy = load_settings(&path).expect("旧配置应可读");
        assert_eq!(legacy.theme, ThemePreference::Dark);
        assert!(!legacy.font_guide_dismissed);
        assert_eq!(legacy.default_template.as_deref(), Some("内部稿"));
    }

    #[test]
    fn font_guide_dismissed_is_whitelisted_and_requires_bool() {
        let dir = TempDir::new("guide-key");
        let path = dir.join("ui.toml");
        std::fs::write(&path, "font_guide_dismissed = true\n").unwrap();
        let settings = load_settings(&path).expect("font_guide_dismissed 在白名单内");
        assert!(settings.font_guide_dismissed);

        std::fs::write(&path, "font_guide_dismissed = 'yes'\n").unwrap();
        let err = load_settings(&path).expect_err("非布尔值应报类型错");
        assert!(
            matches!(&err, SettingsError::InvalidType { key, expected, .. } if key == "font_guide_dismissed" && *expected == "布尔值"),
            "{err}"
        );
        assert!(err.to_string().contains("font_guide_dismissed"), "{err}");
    }

    #[test]
    fn unknown_key_is_rejected_and_error_names_the_key() {
        let dir = TempDir::new("unknown-key");
        let path = dir.join("ui.toml");
        std::fs::write(&path, "theme = 'light'\nfont_size = 14\n").unwrap();
        let err = load_settings(&path).expect_err("白名单外键应报错");
        assert!(matches!(&err, SettingsError::UnknownKey { key, .. } if key == "font_size"));
        assert!(err.to_string().contains("font_size"), "{err}");
    }

    #[test]
    fn missing_non_toml_and_bad_theme_values_return_explicit_errors() {
        let dir = TempDir::new("bad-inputs");
        let path = dir.join("ui.toml");

        assert!(matches!(
            load_settings(&path),
            Err(SettingsError::NotFound { .. })
        ));

        std::fs::write(&path, "theme = 'dark'\n[[broken").unwrap();
        assert!(matches!(
            load_settings(&path),
            Err(SettingsError::Corrupted { .. })
        ));

        std::fs::write(&path, "theme = 'blue'\n").unwrap();
        assert!(matches!(
            load_settings(&path),
            Err(SettingsError::InvalidThemeValue { .. })
        ));

        std::fs::write(&path, "theme = 1\n").unwrap();
        assert!(matches!(
            load_settings(&path),
            Err(SettingsError::InvalidType { .. })
        ));
    }

    #[test]
    fn default_template_pointing_to_nonexistent_name_is_accepted() {
        let dir = TempDir::new("template-name");
        let path = dir.join("ui.toml");
        std::fs::write(&path, "default_template = '这个模板并不存在'\n").unwrap();
        let settings = load_settings(&path).expect("不存在的模板名在读取时不报错");
        assert_eq!(
            settings.default_template.as_deref(),
            Some("这个模板并不存在")
        );
        assert_eq!(settings.theme, ThemePreference::Light);
    }
}
