//! 字体层的失败原因。
//!
//! 手写 enum，不引 `thiserror` / `anyhow`：全仓库只有一个先例（`dnx-docx::zip::ZipError`），
//! 风格是 `#[derive(Debug, Clone, PartialEq, Eq)]` + 每个变体一条中文文档 + 中文消息。
//!
//! 与 `ZipError` 的一处**不同**：这里实现了 `Display`。S1.2 要求"错误信息带路径"，
//! 而路径是运行时数据、放不进 `&'static str`；`Debug` 输出对用户不可读
//! （`dnx-cli::inspect` 现在只能 `{err:?}` 打印 `ZipError`，正是因为它没有 `Display`）。

use std::fmt;
use std::path::PathBuf;

/// 字体层失败的原因。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FontError {
    /// 字体文件不存在。
    NotFound {
        /// 出错的文件路径。
        path: PathBuf,
    },
    /// 文件存在但读不出来（权限、IO 错误）。
    Unreadable {
        /// 出错的文件路径。
        path: PathBuf,
        /// 底层 IO 错误的原因。
        reason: String,
    },
    /// 读出来了但不是能解析的字体（或者集合里一个 face 都没有）。
    Unparsable {
        /// 出错的文件路径。
        path: PathBuf,
    },
    /// 文件能解析，但没有任何 face 带 name ID 1 的家族名。
    NoFamilyName {
        /// 出错的文件路径。
        path: PathBuf,
    },
    /// 请求的 face 索引超出范围；`faces` 是这个文件里实际有哪些家族名。
    NoSuchFace {
        /// 出错的文件路径。
        path: PathBuf,
        /// 请求的索引。
        index: u32,
        /// 文件里实际存在的家族名，按索引顺序。
        faces: Vec<String>,
    },
    /// 家族名超过 `LOGFONTW.lfFaceName` 的容量。
    ///
    /// **不能静默截断**：拿半个名字去问 GDI，会得到一个假的"能解析"，
    /// 而 C-62 要防的正是这种假阳性。
    FaceNameTooLong {
        /// 请求的家族名。
        family: String,
        /// `LF_FACESIZE`，单位是 UTF-16 码元。
        limit: usize,
    },
    /// 家族名在本机未安装（GDI 解析被静默替换为别的字体）。
    NotInstalled {
        /// 请求的家族名。
        family: String,
    },
    /// GDI 调用失败。
    Gdi {
        /// 失败的调用名。
        call: &'static str,
    },
    /// 本机字体探测入口不可用（注册表与字体目录都读不出来）。
    DetectUnavailable {
        /// 不可用的原因。
        reason: String,
    },
}

impl fmt::Display for FontError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FontError::NotFound { path } => {
                write!(f, "字体文件不存在：{}", path.display())
            }
            FontError::Unreadable { path, reason } => {
                write!(f, "字体文件读不出来：{}（{reason}）", path.display())
            }
            FontError::Unparsable { path } => {
                write!(f, "不是能解析的字体文件：{}", path.display())
            }
            FontError::NoFamilyName { path } => {
                write!(f, "字体文件里没有家族名：{}", path.display())
            }
            FontError::NoSuchFace { path, index, faces } => {
                write!(
                    f,
                    "{} 里没有第 {index} 个字体；这个文件里有：{}",
                    path.display(),
                    faces.join("、")
                )
            }
            FontError::FaceNameTooLong { family, limit } => {
                write!(
                    f,
                    "字体名「{family}」超过 {limit} 个字符的上限，无法问操作系统"
                )
            }
            FontError::NotInstalled { family } => {
                write!(f, "字体「{family}」在本机未安装，无法读取字形表")
            }
            FontError::Gdi { call } => write!(f, "GDI 调用失败：{call}"),
            FontError::DetectUnavailable { reason } => {
                write!(f, "本机字体检测不可用：{reason}")
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_names_the_path() {
        let err = FontError::NotFound {
            path: PathBuf::from(r"C:\Fonts\缺这个.ttf"),
        };
        assert!(err.to_string().contains("缺这个.ttf"));
    }

    #[test]
    fn no_such_face_lists_what_the_file_has() {
        let err = FontError::NoSuchFace {
            path: PathBuf::from("simsun.ttc"),
            index: 9,
            faces: vec!["宋体".to_string(), "新宋体".to_string()],
        };
        let message = err.to_string();
        assert!(message.contains("宋体"), "消息里没有家族名：{message}");
        assert!(message.contains("新宋体"), "消息里没有家族名：{message}");
    }

    #[test]
    fn face_name_too_long_reports_the_limit() {
        let err = FontError::FaceNameTooLong {
            family: "一二三四五六七八九十一二三四五六七八九十一二三四五六七八九十".to_string(),
            limit: 31,
        };
        assert!(err.to_string().contains("31"));
    }
}
