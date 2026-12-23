//! Docunexus 契约层：跨模块共享的**纯数据结构**，零外部依赖。
//!
//! 字段级定义见 `docs/长期/核心管线.md` §5；版式数值来源见 `docs/长期/公文版式规范.md`。
//!
//! 这里只有数据与纯函数：没有 trait，也不做校验——校验只在 `dnx-doc` 做一次（C-57），
//! `dnx-layout` 与 `dnx-docx` 信任进入的 `Document`。

#![forbid(unsafe_code)]
#![warn(missing_docs)]

pub mod caps;
pub mod diagnostic;
pub mod display;
pub mod document;
pub mod font;
pub mod meta;
pub mod spec;
pub mod template;
pub mod units;

pub use caps::OutputCaps;
pub use diagnostic::{Diagnostic, Level};
pub use display::{Color, DisplayList, Item, Page};
pub use document::{Block, Document, HeadingLevel, Run, Section, SectionKind, Span};
pub use font::{FontFamilies, FontId, FontRole};
pub use meta::Meta;
pub use spec::{Align, ElementStyle, ElementStyles, PageGeom, PageNumber, Spec, TwipsMargins};
pub use template::{
    Template, TemplateFonts, TemplatePage, TemplatePageNumber, TemplateStyle, TemplateStyles,
};
