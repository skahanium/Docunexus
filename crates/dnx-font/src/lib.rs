//! 字体层：按路径加载字体、读 family name 与度量、字形覆盖率、已安装检测。
//!
//! 契约层的 `FontRole` / `FontFamilies` 在 `dnx-core`，这里只负责**生产**
//! `FontFamilies` 并判定缺字、度量、已安装，不另立一套角色类型。
//!
//! 四个出口供下游用：
//! - [`FontSet::families`] → `FontFamilies` → `dnx-docx` 写 `w:rFonts`（写的是**注册显示名**）
//! - [`FontSet::missing_chars`] → `dnx-doc` 的缺字校验（C-20）
//! - [`FontSet::with_family_overrides`] → 模板覆盖字体后经 GDI `GetFontData` 替换字形数据源（C-20 闭环）
//! - [`is_installed`] → 导出前的已安装检测（C-62），判据是注册显示名（Word 字体表口径）
//!
//! [`FontSet`] 从 [`FontConfig`]（五个角色的文件路径 + 可选的扩展 B + [`FontFaceIndices`]
//! 可选 face 索引）加载：[`FontSet::load`] 任一失败即整体失败，但每个坏掉的文件都带回来。
//!
//! `unsafe` 只关在已安装检测与字体注册表读取那一个模块（`installed`）里，理由见该模块的文档。

#![deny(unsafe_code)]
#![warn(missing_docs)]

mod detect;
mod error;
mod font;
mod installed;
mod set;

#[cfg(test)]
mod test_fonts;

pub use detect::{DetectionReport, DetectedFont, FontTarget, detect_fonts};
pub use error::FontError;
pub use font::{FontMetrics, LoadedFont};
pub use installed::{is_installed, load_installed_font_bytes, registered_names};
pub use set::{FontConfig, FontFaceIndices, FontSet};

#[cfg(test)]
use std::path::{Path, PathBuf};

/// 测试用的系统字体路径。
///
/// **不做"字体不在就跳过"**：S1.2 的出口要求这些用例真的跑过，缺字体就让它失败，
/// 而不是悄悄绿过去。
#[cfg(test)]
pub(crate) fn fixture(name: &str) -> PathBuf {
    let windir = std::env::var("WINDIR").unwrap_or_else(|_| r"C:\Windows".to_string());
    Path::new(&windir).join("Fonts").join(name)
}
