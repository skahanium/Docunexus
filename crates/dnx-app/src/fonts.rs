//! 公文字体状态（S5.8 §3.1，编排层，不依赖 cpui）。
//!
//! 把字体配置从启动门禁改为非阻断的全局设置项：统一记录“当前可用的公文字体集”与
//! “为何不可用”（未配置 / 配置异常），供编辑器降级、设置页状态、顶栏常驻提示与导出
//! 预检使用。导出与历史版本另存仍以磁盘读取为准（见 [`crate::export::font_block_reason`]），
//! 本模块的状态只用于界面显示。

use std::fmt;
use std::path::Path;
use std::sync::mpsc;

use dnx_doc::{load_font_config, load_fonts};
use dnx_font::{DetectionReport, FontSet};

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

/// 本机字体探测会话状态（S5.9 §3.2）。
///
/// 只在本次会话内缓存：不写入 `ui.toml`、不持久化；`DnxApp::new` 时为 `Idle`，
/// 启动不触发探测，首次进入设置 → 字体子页才启动后台线程。
pub enum FontDetectionState {
    /// 尚未触发探测（进入字体子页时自动启动一次）。
    Idle,
    /// 后台线程探测中（每帧 `try_recv` 轮询；运行中忽略重复触发）。
    Running {
        /// 后台线程回传结果的通道。
        receiver: mpsc::Receiver<Result<DetectionReport, String>>,
    },
    /// 探测完成，缓存本会话结果。
    Done(DetectionReport),
    /// 探测入口不可用；界面显示 `本机字体检测不可用：<原因>`，手动表单保持可用。
    Failed(String),
}

impl fmt::Debug for FontDetectionState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Idle => write!(f, "Idle"),
            Self::Running { .. } => write!(f, "Running"),
            Self::Done(report) => write!(
                f,
                "Done({} matches, {} notes)",
                report.matches.len(),
                report.notes.len()
            ),
            Self::Failed(reason) => write!(f, "Failed({reason})"),
        }
    }
}

impl FontDetectionState {
    /// 探测是否正在运行（运行中禁用“重新探测”并忽略重复点击）。
    pub fn is_running(&self) -> bool {
        matches!(self, Self::Running { .. })
    }

    /// 是否仍为初始未启动状态。
    pub fn is_idle(&self) -> bool {
        matches!(self, Self::Idle)
    }

    /// 已完成时的探测报告（缓存）。
    pub fn report(&self) -> Option<&DetectionReport> {
        match self {
            Self::Done(report) => Some(report),
            _ => None,
        }
    }

    /// 探测失败时的原因。
    pub fn failed_reason(&self) -> Option<&str> {
        match self {
            Self::Failed(reason) => Some(reason),
            _ => None,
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
