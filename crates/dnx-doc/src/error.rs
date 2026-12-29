//! `dnx-doc` 的错误类型：属性或字体配置读不出来、TOML 不合法、键不在白名单、正文里有不支持的构造。
//!
//! 手写 `enum` + `Display`，不引 thiserror / anyhow——与 `dnx-font::FontError` 一致。
//! 每个变体带足上下文（哪个文件、哪个键、正文哪一段字节），错误消息直接给用户看。

use std::fmt;
use std::path::PathBuf;

use dnx_core::Span;

/// 属性、字体配置或正文解析失败的原因。
///
/// 前六个变体（`Unreadable` / `Toml` / `UnknownKey` / `WrongType` / `Missing` / `Blank`）
/// 是**通用配置层**错误，属性与字体配置共用，消息里只说"文件"——是哪一份由路径与
/// `allowed` 键表说明；`doc-id` 的两个变体只属于属性。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DocError {
    /// 配置文件读不出来（不存在、无权限、不是 UTF-8）。
    Unreadable {
        /// 出错的文件。
        path: PathBuf,
        /// 底层 IO 错误的消息。
        reason: String,
    },
    /// 配置文件不是合法的 TOML。
    Toml {
        /// 出错的文件。
        path: PathBuf,
        /// TOML 解析器给的消息。
        reason: String,
    },
    /// 配置文件里有白名单之外的键。
    UnknownKey {
        /// 出错的文件。
        path: PathBuf,
        /// 不认识的键。
        key: String,
        /// 这个文件允许的键。
        allowed: &'static [&'static str],
    },
    /// 配置项的值类型不对（属性与字体路径要字符串，face 索引要非负整数）。
    WrongType {
        /// 出错的文件。
        path: PathBuf,
        /// 出错的键。
        key: String,
        /// 期望的类型（中文，如"字符串"）。
        expected: &'static str,
        /// 实际类型（中文；`toml::Value::type_str()` 给的是英文，这里已经映射过）。
        found: &'static str,
    },
    /// 必填字段缺失（属性：两个文件都没有这个键；字体配置：五个角色缺一）。
    Missing {
        /// 必填字段以它为准的文件。
        path: PathBuf,
        /// 缺失的键。
        key: String,
    },
    /// 必填字段是空串。
    Blank {
        /// 值所在的那个文件。
        path: PathBuf,
        /// 为空的键。
        key: String,
    },
    /// `doc-id` 出现在项目级属性里。
    DocIdInProject {
        /// 项目级属性文件。
        path: PathBuf,
    },
    /// `doc-id` 的形式不能当目录名用（C-59、C-66）。
    InvalidDocId {
        /// 出错的文件。
        path: PathBuf,
        /// 出问题的值。
        doc_id: String,
        /// 为什么不合法。
        reason: &'static str,
    },
    /// 正文里有不支持的构造（C-75）。
    Unsupported {
        /// 构造所在的字节区间。
        span: Span,
        /// 是什么构造。
        what: &'static str,
        /// 怎么改。
        hint: &'static str,
    },
    /// 表格行里的单元格比表头多——解析器会把多出来的悄悄丢掉。
    TooManyCells {
        /// 那一行的字节区间。
        span: Span,
        /// 按源文本数出来的单元格个数。
        cells: usize,
        /// 表头（分隔行）定的列数。
        columns: usize,
    },
    /// 有一节是空的。
    EmptySection {
        /// 触发空节的那个分节符；空文件时没有分节符，为 `None`。
        span: Option<Span>,
        /// 第几节（从 0 数）。
        index: usize,
    },
    /// 附件节没有 `#` 标题，无从编号成"附件N"（C-25）。
    AttachmentWithoutTitle {
        /// 开启这个附件节的分节符。
        span: Span,
    },
    /// 写文件失败（保存属性、留底、导出或恢复备份）。
    WriteFailed {
        /// 没能写出的文件。
        path: PathBuf,
        /// 底层 IO 错误的消息。
        reason: String,
    },
    /// 属性备份文件有问题：版本号不对、键不在白名单、类型不对、`doc-id` 不合法或对不上。
    Backup {
        /// 备份文件。
        path: PathBuf,
        /// 哪里有问题。
        reason: String,
    },
}

impl fmt::Display for DocError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            DocError::Unreadable { path, reason } => {
                write!(f, "读不出文件 {}：{reason}", path.display())
            }
            DocError::Toml { path, reason } => {
                write!(f, "文件 {} 不是合法的 TOML：{reason}", path.display())
            }
            DocError::UnknownKey { path, key, allowed } => write!(
                f,
                "文件 {} 里有不认识的键 `{key}`；允许的键：{}",
                path.display(),
                allowed.join("、")
            ),
            DocError::WrongType {
                path,
                key,
                expected,
                found,
            } => write!(
                f,
                "文件 {} 的 `{key}` 必须是{expected}，实际是{found}",
                path.display()
            ),
            DocError::Missing { path, key } => {
                write!(f, "文件 {} 缺必填字段 `{key}`", path.display())
            }
            DocError::Blank { path, key } => {
                write!(f, "文件 {} 的必填字段 `{key}` 是空串", path.display())
            }
            DocError::DocIdInProject { path } => write!(
                f,
                "项目属性文件 {} 里出现了 `doc-id`：公文身份只属于文档级属性（C-59）",
                path.display()
            ),
            DocError::InvalidDocId {
                path,
                doc_id,
                reason,
            } => write!(
                f,
                "属性文件 {} 的 `doc-id` 不能当目录名用：{reason}（值：{doc_id}）",
                path.display()
            ),
            DocError::Unsupported { span, what, hint } => write!(
                f,
                "正文第 {}–{} 字节处出现了不支持的构造：{what}。{hint}",
                span.start, span.end
            ),
            DocError::TooManyCells {
                span,
                cells,
                columns,
            } => write!(
                f,
                "正文第 {}–{} 字节处的表格行有 {cells} 个单元格，表头只有 {columns} 列：补齐表头，或删掉多余的单元格（多出来的会被解析器悄悄丢掉）",
                span.start, span.end
            ),
            DocError::EmptySection {
                span: Some(span),
                index,
            } => write!(
                f,
                "第 {} 节是空的：正文第 {}–{} 字节处的分节符之前没有内容",
                index + 1,
                span.start,
                span.end
            ),
            DocError::EmptySection { span: None, index } => {
                write!(f, "第 {} 节是空的：正文没有任何内容", index + 1)
            }
            DocError::AttachmentWithoutTitle { span } => write!(
                f,
                "附件节没有 `#` 标题（分节符在正文第 {}–{} 字节）：附件必须有标题才能编号成“附件N”（C-25）",
                span.start, span.end
            ),
            DocError::WriteFailed { path, reason } => {
                write!(f, "写不出文件 {}：{reason}", path.display())
            }
            DocError::Backup { path, reason } => {
                write!(f, "备份文件 {} 有问题：{reason}", path.display())
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unsupported_error_names_the_bytes_and_the_fix() {
        let err = DocError::Unsupported {
            span: Span { start: 3, end: 8 },
            what: "行内代码",
            hint: "公文正文不使用行内代码",
        };
        let text = err.to_string();
        assert!(text.contains("3–8"), "{text}");
        assert!(text.contains("行内代码"), "{text}");
        assert!(text.contains("不使用行内代码"), "{text}");
    }

    #[test]
    fn unknown_key_lists_what_is_allowed() {
        let err = DocError::UnknownKey {
            path: PathBuf::from("属性.toml"),
            key: "作者".to_string(),
            allowed: &["doc-id", "title"],
        };
        let text = err.to_string();
        assert!(text.contains("作者"), "{text}");
        assert!(text.contains("doc-id、title"), "{text}");
    }

    #[test]
    fn missing_field_names_the_file_and_the_key() {
        let err = DocError::Missing {
            path: PathBuf::from("属性.toml"),
            key: "title".to_string(),
        };
        let text = err.to_string();
        assert!(text.contains("属性.toml"), "{text}");
        assert!(text.contains("title"), "{text}");
    }

    #[test]
    fn empty_section_without_a_break_still_reads() {
        let err = DocError::EmptySection {
            span: None,
            index: 0,
        };
        assert!(err.to_string().contains("正文没有任何内容"), "{err}");
    }

    #[test]
    fn too_many_cells_reports_both_counts() {
        let err = DocError::TooManyCells {
            span: Span { start: 20, end: 34 },
            cells: 3,
            columns: 2,
        };
        let text = err.to_string();
        assert!(text.contains("3 个单元格"), "{text}");
        assert!(text.contains("2 列"), "{text}");
        assert!(text.contains("20–34"), "{text}");
    }
}
