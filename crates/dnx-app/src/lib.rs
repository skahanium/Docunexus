//! Docunexus 桌面应用（阶段 4）。
//!
//! 分两层（《界面与交互规范》§2.1）：
//!
//! - **编排层**（本 crate 根模块，不导入 cpui）：用库层类型与纯数据表达项目、公文、编辑
//!   草稿、自动保存、版本历史与导出。`src/` 下 `ui/` 之外不得导入或引用 cpui（由
//!   `scripts/check-core-deps.sh` 机械检查）。
//! - **界面层**（[`ui`] 模块，唯一导入 cpui 的地方）：负责显示与把用户操作转交给编排层，
//!   不定义包装 cpui 的 trait（C-56）。

#![forbid(unsafe_code)]
#![warn(missing_docs)]

pub mod attrs;
pub mod autosave;
pub mod draft;
pub mod export;
pub mod fonts;
pub mod history;
pub mod library;
pub mod project;
pub mod settings;
pub mod ui;

#[cfg(test)]
mod test_support;
