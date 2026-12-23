//! 导出模板的错误类型。
//!
//! 手写 `enum` + `Display`，不引 thiserror / anyhow——与 `dnx-doc::DocError`、
//! `dnx-font::FontError` 一致。**不产出 `Diagnostic`**：模板错误没有正文 span，
//! 混进正文诊断会让"哪一条护栏"与"正文哪一段"两类消息缠在一起（核心管线 §4.3）。
//!
//! **两类变体**：带 `path` 的是文件层问题（读不出来、TOML 语法、白名单外键、类型、
//! 保留名、写盘）；不带 `path` 的是值层问题（越界、关系校验、页码格式、字体未安装）——
//! 后者由 `validate_template(&Template)` 产出，它拿不到路径，调用方知道自己在校验哪个模板。

use std::fmt;
use std::path::PathBuf;

/// 模板加载、校验或保存失败的原因。
///
/// 不派生 `Eq`：越界与关系校验的变体带 `f64`。
#[derive(Debug, Clone, PartialEq)]
pub enum TemplateError {
    /// 模板文件读不出来（不存在、无权限、不是 UTF-8）。
    Unreadable {
        /// 出错的文件。
        path: PathBuf,
        /// 底层 IO 错误的消息。
        reason: String,
    },
    /// 模板文件不是合法的 TOML。
    Toml {
        /// 出错的文件。
        path: PathBuf,
        /// TOML 解析器给的消息。
        reason: String,
    },
    /// 模板里有白名单之外的键（公文版式规范 §11.1 键名表）。
    UnknownKey {
        /// 出错的文件。
        path: PathBuf,
        /// 键所在的节：`[page]`、`[styles.body]`、`[顶层]`……
        section: &'static str,
        /// 不认识的键。
        key: String,
        /// 这一节允许的键。
        allowed: &'static [&'static str],
    },
    /// 键的值类型不对。
    WrongType {
        /// 出错的文件。
        path: PathBuf,
        /// 键的完整标签，如 `[page] line_pt`。
        key: String,
        /// 应该是什么类型（中文）。
        expected: &'static str,
        /// 实际类型（中文）。
        found: &'static str,
    },
    /// 数值越界（闭区间；NaN 与无穷大也走这里）。
    OutOfRange {
        /// 键的完整标签。
        key: String,
        /// 模板里写的值。
        value: f64,
        /// 允许的最小值（含）。
        min: f64,
        /// 允许的最大值（含）。
        max: f64,
    },
    /// 对齐取值不在 `left` / `center` / `right` / `justify` 里。
    BadAlign {
        /// 键的完整标签。
        key: String,
        /// 模板里写的值。
        value: String,
    },
    /// 页码格式不是恰好一个 `{n}`。
    BadFormat {
        /// 模板里写的值。
        value: String,
    },
    /// 两条边距之和没有小于页宽 / 页高。
    MarginSum {
        /// 哪两条边距（如"左边距 + 右边距"）。
        which: &'static str,
        /// 两条边距之和（毫米）。
        sum: f64,
        /// 页宽或页高（毫米）。
        limit: f64,
        /// `limit` 是页宽还是页高。
        page: &'static str,
    },
    /// 页脚距没有小于下边距。
    FooterBeyondMargin {
        /// 模板里的页脚距（毫米）。
        footer_mm: f64,
        /// 合并默认值后的下边距（毫米）。
        margin_bottom_mm: f64,
    },
    /// 模板里的字体在本机没有安装（C-62）。
    FontNotInstalled {
        /// 键，如 `fang_song`。
        key: &'static str,
        /// 模板里写的 family name。
        family: String,
    },
    /// 已安装检测本身失败（与"未安装"区分开）。
    FontCheckFailed {
        /// 键，如 `fang_song`。
        key: &'static str,
        /// 模板里写的 family name。
        family: String,
        /// 底层错误的消息。
        reason: String,
    },
    /// 文件用了内置默认模板的名字。
    ReservedName {
        /// 出错的文件。
        path: PathBuf,
    },
    /// 模板写不进磁盘。
    Save {
        /// 出错的文件。
        path: PathBuf,
        /// 底层 IO 错误的消息。
        reason: String,
    },
}

impl fmt::Display for TemplateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            TemplateError::Unreadable { path, reason } => {
                write!(f, "读不出模板文件 {}：{reason}", path.display())
            }
            TemplateError::Toml { path, reason } => {
                write!(f, "模板文件 {} 不是合法的 TOML：{reason}", path.display())
            }
            TemplateError::UnknownKey {
                path,
                section,
                key,
                allowed,
            } => write!(
                f,
                "模板文件 {} 的 {section} 里有不认识的键 `{key}`；这一节允许的键：{}",
                path.display(),
                allowed.join("、")
            ),
            TemplateError::WrongType {
                path,
                key,
                expected,
                found,
            } => write!(
                f,
                "模板文件 {} 的 {key} 应为{expected}，实际是{found}",
                path.display()
            ),
            TemplateError::OutOfRange {
                key,
                value,
                min,
                max,
            } => write!(
                f,
                "模板的 {key} = {value} 越界：允许 {min} ~ {max}（含两端）"
            ),
            TemplateError::BadAlign { key, value } => write!(
                f,
                "模板的 {key} 不认识取值 `{value}`；允许：left、center、right、justify"
            ),
            TemplateError::BadFormat { value } => write!(
                f,
                "模板的 [page_number] format 必须恰好含一个 `{{n}}`（没有则页码不出数字，两个则第二个会被印成字面文本）；实际是 `{value}`"
            ),
            TemplateError::MarginSum {
                which,
                sum,
                limit,
                page,
            } => write!(
                f,
                "模板的{which}是 {sum} 毫米，必须小于{page} {limit} 毫米（相等也不行）：版心没有空间"
            ),
            TemplateError::FooterBeyondMargin {
                footer_mm,
                margin_bottom_mm,
            } => write!(
                f,
                "模板的 [page] footer_mm = {footer_mm} 毫米，必须小于下边距 {margin_bottom_mm} 毫米（相等也不行）"
            ),
            TemplateError::FontNotInstalled { key, family } => write!(
                f,
                "模板的 [fonts] {key} 字体「{family}」在本机没有安装：Word 会静默替换成别的字体（C-62）"
            ),
            TemplateError::FontCheckFailed {
                key,
                family,
                reason,
            } => write!(
                f,
                "模板的 [fonts] {key} 字体「{family}」的已安装检测本身失败：{reason}"
            ),
            TemplateError::ReservedName { path } => write!(
                f,
                "模板文件 {} 用了内置默认模板的名字「标准公文」：内置模板是纯代码内置，磁盘上不允许同名文件",
                path.display()
            ),
            TemplateError::Save { path, reason } => {
                write!(f, "模板文件 {} 写不进去：{reason}", path.display())
            }
        }
    }
}
