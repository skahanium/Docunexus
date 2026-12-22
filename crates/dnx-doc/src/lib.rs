//! 属性合并、markdown 解析、校验（唯一一次，C-57）、自动编号 → `Document`。
//!
//! 四个出口，各自独立、不做组合包装（开发与解耦原则禁止"再加一层包装"）：
//! - [`load_meta`]：读项目级与文档级属性 TOML，合并成契约层的 `Meta`
//! - [`parse`]：markdown 正文 → `Document`（标题的 `number` 一律空串）
//! - [`load_fonts`] / [`validate`]：按配置加载字体、校验（一次报全）
//! - [`number`]：自动编号
//!
//! 调用方自己串：`parse → load_fonts → validate →（无 error 时）number`。
//!
//! 规格出处：`docs/长期/核心管线.md` §4.1 ~ §4.4 / §5.2 / §5.3 / §5.6；约束见
//! `docs/长期/需求与约束总册.md` C-19 ~ C-27、C-35、C-36、C-57、C-62、C-75。
//!
//! **不用 serde**：`dnx-core` 零依赖（`scripts/check-core-deps.sh` 硬校验
//! `cargo tree -p dnx-core` 只有它自己），`Meta` 加不了 derive，属性手工走
//! `toml::Table` / `Value` 取值。

#![forbid(unsafe_code)]
#![warn(missing_docs)]

mod error;
mod meta;
mod number;
mod parse;
mod validate;

pub use error::DocError;
pub use meta::load_meta;
pub use number::number;
pub use parse::parse;
pub use validate::{load_fonts, validate};
