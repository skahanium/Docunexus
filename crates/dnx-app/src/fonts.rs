//! 公文字体状态（S5.8 §3.1，编排层，不依赖 cpui）。
//!
//! 把字体配置从启动门禁改为非阻断的全局设置项：统一记录“当前可用的公文字体集”与
//! “为何不可用”（未配置 / 配置异常），供编辑器降级、设置页状态、顶栏常驻提示与导出
//! 预检使用。导出与历史版本另存仍以磁盘读取为准（见 [`crate::export::font_block_reason`]），
//! 本模块的状态只用于界面显示。

use std::path::Path;

use dnx_doc::{load_font_config, load_fonts};
use dnx_font::FontSet;

/// 字体配置不可用的原因（成功可用时为 `None`）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FontIssue {
    /// `fonts.toml` 不存在（尚未配置）。
    NotConfigured,
    /// `fonts.toml` 存在但读不出、解析失败，或字体文件加载失败。
    Invalid(String),
}

impl FontIssue {
    /// 顶栏常驻提示的短文案（S5.8 §3.5）。
    pub fn badge_text(&self) -> &'static str {
        match self {
            Self::NotConfigured => "字体未配置",
            Self::Invalid(_) => "字体配置异常",
        }
    }

    /// 编辑器状态栏前缀（缺字检查未启用）。
    pub fn status_prefix(&self) -> &'static str {
        match self {
            Self::NotConfigured => "字体未配置：缺字检查未启用",
            Self::Invalid(_) => "字体配置异常：缺字检查未启用",
        }
    }
}

/// 统一字体状态：成功时 `fonts = Some` 且 `issue = None`，失败时 `fonts = None` 且
/// `issue = Some`；不存在两者皆空或两者皆有的中间态，`is_available()` 等价于 `issue().is_none()`。
#[derive(Debug)]
pub struct FontState {
    fonts: Option<FontSet>,
    issue: Option<FontIssue>,
}

impl FontState {
    /// 从磁盘读取 `fonts.toml` 与字体文件，得到当前字体状态。
    ///
    /// 文件不存在 → [`FontIssue::NotConfigured`]；`load_font_config` 失败或
    /// `load_fonts` 返回诊断 → [`FontIssue::Invalid`]（逐条原因合并）。
    pub fn load(fonts_toml: &Path) -> Self {
        if !fonts_toml.exists() {
            return Self::failed(FontIssue::NotConfigured);
        }
        let config = match load_font_config(fonts_toml) {
            Ok(config) => config,
            Err(err) => return Self::failed(FontIssue::Invalid(err.to_string())),
        };
        match load_fonts(&config) {
            Ok(set) => Self {
                fonts: Some(set),
                issue: None,
            },
            Err(diagnostics) => {
                let mut reasons: Vec<String> = diagnostics
                    .into_iter()
                    .map(|diagnostic| diagnostic.message)
                    .collect();
                if reasons.is_empty() {
                    reasons.push("字体文件加载失败".to_owned());
                }
                Self::failed(FontIssue::Invalid(reasons.join("；")))
            }
        }
    }

    fn failed(issue: FontIssue) -> Self {
        Self {
            fonts: None,
            issue: Some(issue),
        }
    }

    /// 当前可用的公文字体集（不可用时为 `None`）。
    pub fn fonts(&self) -> Option<&FontSet> {
        self.fonts.as_ref()
    }

    /// 当前不可用的原因（可用时为 `None`）。
    pub fn issue(&self) -> Option<&FontIssue> {
        self.issue.as_ref()
    }

    /// 字体是否可用（等价于 `issue().is_none()`）。
    pub fn is_available(&self) -> bool {
        self.issue.is_none()
    }

    /// 设置 → 字体子页顶部的状态文字（由本状态派生，不单独维护布尔值）。
    pub fn status_text(&self) -> String {
        match (&self.fonts, &self.issue) {
            (Some(_), None) => "通过（当前字体配置与字体文件均可加载）".to_owned(),
            (_, Some(FontIssue::NotConfigured)) => "未配置（尚未配置字体文件）".to_owned(),
            (_, Some(FontIssue::Invalid(reason))) => reason.clone(),
            _ => "字体状态未知".to_owned(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    use dnx_font::{FontConfig, FontFaceIndices};

    fn temp_dir(tag: &str) -> PathBuf {
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let seq = SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "dnx-fonts-{}-{seq}-{tag}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn load_missing_file_is_not_configured_without_fonts() {
        let dir = temp_dir("missing");
        let state = FontState::load(&dir.join("fonts.toml"));
        assert!(!state.is_available());
        assert!(state.fonts().is_none());
        assert_eq!(state.issue(), Some(&FontIssue::NotConfigured));
        assert!(!state.status_text().contains("通过"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn load_corrupt_toml_is_invalid_without_fonts() {
        let dir = temp_dir("corrupt");
        let fonts_toml = dir.join("fonts.toml");
        std::fs::write(&fonts_toml, "这不是合法的 TOML [[[").unwrap();
        let state = FontState::load(&fonts_toml);
        assert!(!state.is_available());
        assert!(state.fonts().is_none());
        assert!(
            matches!(state.issue(), Some(FontIssue::Invalid(reason)) if !reason.is_empty()),
            "损坏的 TOML 应给出 Invalid 原因: {:?}",
            state.issue()
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn load_readable_config_with_missing_font_file_is_invalid() {
        let dir = temp_dir("missing-font-file");
        let missing = dir.join("不存在的字体文件.ttf");
        let config = FontConfig {
            xiao_biao_song: missing.clone(),
            fang_song: missing.clone(),
            hei_ti: missing.clone(),
            kai_ti: missing.clone(),
            song_ti: missing,
            ext_b: None,
            face_indices: FontFaceIndices::default(),
        };
        let fonts_toml = dir.join("fonts.toml");
        dnx_doc::save_font_config(&fonts_toml, &config).unwrap();
        let state = FontState::load(&fonts_toml);
        assert!(!state.is_available());
        assert!(state.fonts().is_none());
        assert!(
            matches!(state.issue(), Some(FontIssue::Invalid(reason)) if reason.contains("不存在的字体文件.ttf")),
            "字体文件缺失应给出带路径的 Invalid 原因: {:?}",
            state.issue()
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn load_valid_config_has_fonts_and_no_issue() {
        let dir = temp_dir("valid");
        let fonts_toml = crate::test_support::write_fonts_toml(&dir);
        let state = FontState::load(&fonts_toml);
        assert!(state.is_available());
        assert!(state.fonts().is_some());
        assert!(state.issue().is_none());
        assert!(state.status_text().contains("通过"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
