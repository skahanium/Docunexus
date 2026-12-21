//! 语义路径 docx 生成：手写 OOXML + 最小 ZIP writer（ADR-0005、ADR-0007）。
//!
//! 分两层：
//!
//! - **机制层**（本步实现）：[`package::Docx`] → [`package::Package`] → ZIP 字节。
//!   页面设置、样式、页脚、段落各是一个模块，元素顺序严格按 OOXML 调研 §8。
//! - **语义层**（S1.7 起）：`Document` + `Spec` + 字体 → docx，把文档模型翻译成机制层。
//!
//! S1.1 只做机制层：探针直接喂段落，不经过 `Document`。

#![forbid(unsafe_code)]
#![warn(missing_docs)]

pub mod body;
pub mod footer;
pub mod package;
pub mod page;
pub mod settings;
pub mod styles;
pub mod xml;
pub mod zip;

pub use body::{LineRule, ParaProps, Paragraph, Run, RunProps};
pub use footer::{Footer, FooterIndent};
pub use package::{Docx, Package};
pub use page::PageSetup;
pub use styles::DocDefaults;
