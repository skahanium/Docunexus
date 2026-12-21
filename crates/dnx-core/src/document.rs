//! 文档模型：已校验、已编号、已分节的 `Document`。
//!
//! 落款不在这里（来自 [`crate::meta::Meta`]）；位置规则固定：正文节之后、
//! 第一个附件节之前，无附件节则在文末。

/// 正文字节偏移，用于诊断与编辑器色带。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Span {
    /// 起始字节偏移（含）。
    pub start: usize,
    /// 结束字节偏移（不含）。
    pub end: usize,
}

/// 节的种类。`sections[0]` 恒为正文节。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SectionKind {
    /// 正文节。
    Body,
    /// 附件节（`---` 之后的每一节）。
    Attachment,
}

/// 正文四级标题（C-22）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum HeadingLevel {
    /// `#`：编号"一、"。
    H1,
    /// `##`：编号"（一）"。
    H2,
    /// `###`：编号"1."。
    H3,
    /// `####`：编号"（1）"。
    H4,
}

/// 块。标题是 block 的一种变体，不另维护 `headings` 列表。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Block {
    /// 标题。`number` 由 `dnx-doc` 编号后写入；附件节标题为"附件N"。
    Heading {
        /// 层级。
        level: HeadingLevel,
        /// 自动编号前缀（"一、" "（一）" "1." "（1）" 或 "附件N"）。
        number: String,
        /// 标题文本（不含编号）。
        text: String,
        /// 正文字节跨度。
        span: Span,
    },
    /// 段落。
    Paragraph {
        /// 段落文本。
        text: String,
        /// 正文字节跨度。
        span: Span,
    },
    /// 简单表格。解析层保留；输出未实现时校验必须报错，**不得静默丢弃**。
    Table {
        /// 行列文本。
        rows: Vec<Vec<String>>,
        /// 正文字节跨度。
        span: Span,
    },
    /// 图片引用。解析层保留；输出未实现时校验必须报错，**不得静默丢弃**。
    Image {
        /// 资源相对路径。
        src: String,
        /// 正文字节跨度。
        span: Span,
    },
}

/// 一节。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Section {
    /// 正文节或附件节。
    pub kind: SectionKind,
    /// 块序列。
    pub blocks: Vec<Block>,
}

/// 文档。草稿与最终文档是同一个类型：校验通过是调用下游的前提，不靠类型区分。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Document {
    /// 节序列，`sections[0]` 恒为正文节。
    pub sections: Vec<Section>,
}
