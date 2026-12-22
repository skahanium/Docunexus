//! 字体层：按路径加载字体、读 family name 与度量、字形覆盖率、已安装检测。
//!
//! 契约层的 `FontRole` / `FontFamilies` / `FontId` 在 `dnx-core`，这里只负责**生产**
//! `FontFamilies` 并判定缺字、度量、已安装，不另立一套角色类型。
//!
//! 三个出口供下游用：
//! - [`FontSet::families`] → `FontFamilies` → `dnx-docx` 写 `w:rFonts`
//! - [`FontSet::missing_chars`] → `dnx-doc` 的缺字校验（C-20）
//! - [`is_resolvable`] → 导出前的已安装检测（C-62）
//!
//! [`FontSet`] 从 [`FontConfig`]（五个角色的文件路径 + 可选的扩展 B）加载：
//! [`FontSet::load`] 任一失败即整体失败，但每个坏掉的文件都带回来。
//!
//! **不做按 `FontId` 取值的访问器**：`FontId` 的唯一消费方 `DisplayList` 已随 ADR-0017
//! 标暂不实现，零消费方的东西不加（开发与解耦原则 §4）。
//!
//! `unsafe` 只关在已安装检测那一个模块里，理由见 [`resolve_face`] 的文档。

#![deny(unsafe_code)]
#![warn(missing_docs)]

mod error;
mod font;
mod installed;
mod set;

pub use error::FontError;
pub use font::{FontMetrics, LoadedFont};
pub use installed::{is_resolvable, resolve_face};
pub use set::{FontConfig, FontSet};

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
