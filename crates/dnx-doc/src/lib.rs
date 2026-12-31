//! 属性合并、markdown 解析、校验（唯一一次，C-57）、自动编号 → `Document`；字体配置与
//! 导出模板的加载、校验、转换与保存。
//!
//! 出口各自独立、不做组合包装（开发与解耦原则禁止"再加一层包装"）：
//! - [`load_meta`]：读项目级与文档级属性 TOML，合并成契约层的 `Meta`；[`load_project_meta`] 只读项目级；[`load_doc_meta`] 只读文档级原始键；[`new_doc_id`] 生成新建公文的 `doc-id`；[`format_utc_timestamp`] 把 Unix 秒格式成 UTC 日期时间
//! - [`load_font_config`] / [`save_font_config`]：读写用户字体配置 TOML（公文版式规范 §5.1.1）→ `FontConfig`
//! - [`parse`]：markdown 正文 → `Document`（标题的 `number` 一律空串）
//! - [`load_fonts`] / [`validate`]：按配置加载字体、校验（一次报全）
//! - [`number`]：自动编号
//! - [`load_template`] / [`validate_template`] / [`to_spec`] / [`save_template`]：
//!   导出模板（C-70 ~ C-74、[ADR-0018]）；模板校验**不属于**正文校验，也不产出 `Diagnostic`；
//!   [`default_template_dir`] 给出默认模板目录，`template_dir` 模块的 [`template_path`] / [`template_name_problem`]
//!   把模板名拼成 `<目录>/<名字>.toml` 并拒绝越出模板目录的名字，[`BUILTIN_TEMPLATE_NAME`] 是内置默认模板
//!   `标准公文` 的名字；数值白名单的范围表见 [`TEMPLATE_RANGES`] 与 [`template_range`]（与校验共用）
//! - [`write_atomically`]：原子写（临时文件 + fsync + rename），模板保存与 docx 导出共用
//!
//! 调用方自己串：`parse → load_fonts → validate →（无 error 时）number`；导出时再
//! `load_template → to_spec`，把 `Spec` + `FontFamilies` 交给 `dnx-docx`。
//!
//! 规格出处：`docs/长期/核心管线.md` §4.1 ~ §4.4 / §5.2 / §5.3 / §5.6 与
//! `docs/长期/公文版式规范.md` §5.1.1 / §11；约束见 `docs/长期/需求与约束总册.md`
//! C-18 ~ C-27、C-35、C-36、C-57、C-58、C-62、C-70 ~ C-75。
//!
//! **不用 serde**：`dnx-core` 零依赖（`scripts/check-core-deps.sh` 硬校验
//! `cargo tree -p dnx-core` 只有它自己），`Meta` 与 `Template` 加不了 derive，属性与模板
//! 都手工走 `toml::Table` / `Value` 取值。
//!
//! [ADR-0018]: ../../docs/长期/ADR/0018-导出模板全局库只影响docx.md

#![forbid(unsafe_code)]
#![warn(missing_docs)]

mod atomic;
mod error;
mod font_config;
mod meta;
mod meta_store;
mod number;
mod parse;
mod template;
mod template_dir;
mod template_error;
mod validate;

#[cfg(test)]
mod test_fonts;

pub use atomic::write_atomically;
pub use error::DocError;
pub use font_config::{load_font_config, save_font_config};
pub use meta::{format_utc_timestamp, load_meta, new_doc_id};
pub use meta_store::{
    BACKUP_FORMAT_VERSION, BackupSummary, DocMeta, ProjectMeta, RestoreSummary, export_meta_backup,
    load_doc_meta, load_project_meta, normalize_project_tags, restore_meta_backup, save_doc_meta,
    save_project_meta,
};
pub use number::number;
pub use parse::parse;
pub use template::{
    BUILTIN_TEMPLATE_NAME, MM_RANGE, LINE_PT_RANGE, SIZE_PT_RANGE, CHARS_RANGE, TEMPLATE_RANGES,
    TemplateRangeSpec, load_template, parse_template, save_template, template_range,
    template_range_default, to_spec, validate_template,
};
pub use template_dir::{default_template_dir, template_name_problem, template_path};
pub use template_error::TemplateError;
pub use validate::{load_fonts, validate};
