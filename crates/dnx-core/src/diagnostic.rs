//! 诊断：校验结果。任何 `Error` 级诊断都阻止导出（C-36）。

use crate::document::Span;

/// 诊断级别。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    /// 阻止导出。
    Error,
    /// 提示，不阻止导出。
    Warning,
}

/// 一条诊断。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diagnostic {
    /// 级别。
    pub level: Level,
    /// 正文字节跨度；属性渲染文本没有 markdown 跨度，此时为 `None`。
    pub span: Option<Span>,
    /// 可读原因。属性类错误把字段名写进消息（如"标题：缺字 𠀀"）。
    pub message: String,
}
