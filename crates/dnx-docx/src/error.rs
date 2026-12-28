//! 语义层的对外错误。

use std::fmt;

/// 语义层渲染失败的原因。
///
/// `dnx-docx` 信任进入的 `Document`（C-57），不做业务校验；这里只报**输出层自己的
/// 能力边界**——不支持的块与无法挂分节符的空节。校验期已由 `OutputCaps` 拦下的块
/// 正常不会走到这里，但真到了也不能静默丢弃。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DocxError {
    /// 文档里有输出后端不支持的块。
    UnsupportedBlock {
        /// 块的名字（"表格" / "图片"）。
        kind: &'static str,
    },
    /// 某一节没有任何块，`sectPr` 无处可挂。
    EmptySection {
        /// 节序号（从 0 起）。
        index: usize,
    },
}

impl fmt::Display for DocxError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            DocxError::UnsupportedBlock { kind } => {
                write!(f, "{kind}尚未支持输出（OutputCaps 已在校验期拦下，不应走到这里）")
            }
            DocxError::EmptySection { index } => {
                write!(f, "第 {index} 节（序号从 0 起）没有任何块，分节符无处可挂")
            }
        }
    }
}

impl std::error::Error for DocxError {}
