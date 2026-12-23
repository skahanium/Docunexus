//! 属性合并、markdown 解析、校验（唯一一次，C-57）、自动编号 → `Document`；导出模板的
//! 加载、校验、转换与保存。
//!
//! 出口各自独立、不做组合包装（开发与解耦原则禁止"再加一层包装"）：
//! - [`load_meta`]：读项目级与文档级属性 TOML，合并成契约层的 `Meta`
//! - [`parse`]：markdown 正文 → `Document`（标题的 `number` 一律空串）
//! - [`load_fonts`] / [`validate`]：按配置加载字体、校验（一次报全）
//! - [`number`]：自动编号
//! - [`load_template`] / [`validate_template`] / [`to_spec`] / [`save_template`]：
//!   导出模板（C-70 ~ C-74、[ADR-0018]）；模板校验**不属于**正文校验，也不产出 `Diagnostic`
//!
//! 调用方自己串：`parse → load_fonts → validate →（无 error 时）number`；导出时再
//! `load_template → to_spec`，把 `Spec` + `FontFamilies` 交给 `dnx-docx`。
//!
//! 规格出处：`docs/长期/核心管线.md` §4.1 ~ §4.4 / §5.2 / §5.3 / §5.6 与
//! `docs/长期/公文版式规范.md` §11；约束见 `docs/长期/需求与约束总册.md`
//! C-19 ~ C-27、C-35、C-36、C-57、C-62、C-70 ~ C-75。
//!
//! **不用 serde**：`dnx-core` 零依赖（`scripts/check-core-deps.sh` 硬校验
//! `cargo tree -p dnx-core` 只有它自己），`Meta` 与 `Template` 加不了 derive，属性与模板
//! 都手工走 `toml::Table` / `Value` 取值。
//!
//! [ADR-0018]: ../../docs/长期/ADR/0018-导出模板全局库只影响docx.md

#![forbid(unsafe_code)]
#![warn(missing_docs)]

mod error;
mod meta;
mod number;
mod parse;
mod template;
mod template_error;
mod validate;

pub use error::DocError;
pub use meta::load_meta;
pub use number::number;
pub use parse::parse;
pub use template::{load_template, parse_template, save_template, to_spec, validate_template};
pub use template_error::TemplateError;
pub use validate::{load_fonts, validate};
