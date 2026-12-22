//! 文档模型：已校验、已编号、已分节的 `Document`。
//!
//! 落款不在这里（来自 [`crate::meta::Meta`]）；位置规则固定：正文节之后、
//! 第一个附件节之前，无附件节则在文末。

/// 正文字节偏移，用于诊断与编辑器色带。
///
/// 相对**整份 markdown 源串**的 UTF-8 字节偏移，半开区间 `[start, end)`。
/// 块级跨度取该块 `Event::Start` 的 range——覆盖整个块（含 `#` 与列表标记），
/// **也含块尾换行**（`pulldown-cmark` 的块级 range 就是这样；列表还会带上后面的空行）。
/// 图片块的跨度取它所在的那一段。属性渲染文本没有跨度。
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

/// 一个行内片段（C-75）。
///
/// **与 `dnx-docx::body::Run` 不是同一个类型**：那一个带 docx 的 run 属性（字体、字号），
/// 由 `dnx-docx` 从这里的片段加 `Spec` 构造。这里只承载语义——加粗、斜体、链接。
///
/// **片段不带 `Span`**：缺字诊断定位到所在的块（`Block` 的 `span`）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Run {
    /// 片段文本。段内软换行与硬换行保留为 `\n`，下游决定怎么落。
    pub text: String,
    /// 加粗（`**`）。
    pub bold: bool,
    /// 斜体（`*`）。
    pub italic: bool,
    /// 链接目标；不是链接时为 `None`。
    pub link: Option<String>,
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
        /// 标题文本（不含编号）。**纯文本**——出现行内格式或图片即报错，文字为空也报错。
        text: String,
        /// 正文字节跨度。
        span: Span,
    },
    /// 段落。
    Paragraph {
        /// 行内片段序列；相邻同格式片段在解析时已合并。
        runs: Vec<Run>,
        /// 正文字节跨度。
        span: Span,
    },
    /// 单层列表（有序 / 无序）。
    List {
        /// 有序列表为 `true`。
        ordered: bool,
        /// 每个列表项的行内片段序列。**项内只允许行内内容**，嵌套列表与块级构造在解析时报错。
        items: Vec<Vec<Run>>,
        /// 正文字节跨度。
        span: Span,
    },
    /// 简单表格。解析层保留；输出未实现时校验必须报错，**不得静默丢弃**。
    Table {
        /// 行列文本。`rows[0]` 是表头行；单元格纯文本；**各行按表头列数对齐**——
        /// 解析器把缺的单元格补成空串，多的**报错**（见核心管线 §4.2）。
        rows: Vec<Vec<String>>,
        /// 正文字节跨度。
        span: Span,
    },
    /// 图片引用。解析层保留；输出未实现时校验必须报错，**不得静默丢弃**。
    Image {
        /// 资源相对路径，相对公文目录（C-59）。
        src: String,
        /// 正文字节跨度：取它所在的那一段（图片必须独占一段）。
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
