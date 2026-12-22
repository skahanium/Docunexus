//! 属性合并、markdown 解析、校验（唯一一次，C-57）、自动编号 → `Document`。
//!
//! 本步（S1.3）做前两段：[`load_meta`] 读项目级与文档级属性 TOML 并合并成契约层的
//! `Meta`，[`parse`] 把 markdown 正文解析成 `Document`（分节、标题、段落、列表、
//! 表格、图片）。校验与编号是 S1.4。
//!
//! 规格出处：`docs/长期/核心管线.md` §4.1 / §4.2 / §5.2 / §5.3；约束见
//! `docs/长期/需求与约束总册.md` C-22 ~ C-27、C-75。
//!
//! **不用 serde**：`dnx-core` 零依赖（`scripts/check-core-deps.sh` 硬校验
//! `cargo tree -p dnx-core` 只有它自己），`Meta` 加不了 derive，属性手工走
//! `toml::Table` / `Value` 取值。

#![forbid(unsafe_code)]
#![warn(missing_docs)]

mod error;
mod meta;
mod parse;

pub use error::DocError;
pub use meta::load_meta;
pub use parse::parse;
