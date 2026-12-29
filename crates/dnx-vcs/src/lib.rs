//! Docunexus 产品内置版本管理：按公文独立历史的对象库（ADR-0001、ADR-0013）。
//!
//! 磁盘格式、对象模型与操作算法规定在 `docs/长期/版本管理设计.md`，本 crate 是这些规则的
//! 唯一实现。对外只暴露操作与结果数据，不暴露 `.dnx/` 的目录拼接和 commit 文本格式：
//! 调用方不需要知道版本库长什么样，格式变了也不该波及调用方
//! （见 `docs/长期/开发与解耦原则.md` §1）。
//!
//! 三条边界：
//!
//! - **内部零依赖**：不依赖 `dnx-core` / `dnx-doc` / `dnx-font` / `dnx-docx`。版本库独立于
//!   契约层与文档管线，可以单独替换（`docs/长期/总架构.md` §2），
//!   `scripts/check-core-deps.sh` 在构建时守住这一条。
//! - **明文、不加密、不压缩**：对象就是原始字节，靠涉密载体管控（C-10、C-13）。
//! - **不静默降级**：读任何对象都重算 BLAKE3，不匹配就报错，绝不自动修复（C-60）。
//!
//! 目前的组成：
//!
//! - [`ObjectId`]：对象 ID（BLAKE3），以及 `doc-id`、资源路径的入口校验
//! - [`Repository`]：对象库的读写；提交（[`Repository::commit`]）、改动检测
//!   （[`Repository::has_changes`]）、线性历史（[`Repository::log`]）、属性恢复
//!   （[`Repository::recover_meta`]）、差异对比（[`Repository::diff`]）、标签
//!   （[`Repository::create_tag`] / [`Repository::list_tags`] / [`Repository::delete_tag`]）、
//!   回滚（[`Repository::checkout`]）、检出历史版本（[`Repository::export_version`]）、
//!   垃圾回收（[`Repository::gc`]）、彻底清除历史（[`Repository::purge`]）与完整性校验
//!   （[`Repository::fsck`]）
//! - [`CommitDiff`]：两次提交之间的正文、属性与资源变化
//! - [`Commit`]：提交对象的编码与解析；[`CommitRecord`] 是落在版本库里的一次提交
//! - [`WriteLock`]：单写者写锁

#![forbid(unsafe_code)]
#![warn(missing_docs)]

pub mod checkout;
pub mod commit;
pub mod commit_op;
pub mod diff;
pub mod error;
pub mod fsck;
pub mod gc;
pub mod history;
pub mod id;
pub mod lock;
pub mod refs;
pub mod snapshot;
pub mod store;
pub mod tag;

pub use checkout::{CheckoutReport, ExportReport};
pub use commit::{AssetEntry, COMMIT_VERSION, Commit};
pub use commit_op::CommitRecord;
pub use diff::{AssetChange, CommitDiff, LineChange, MetaField, MetaFieldChange, MetaValue};
pub use error::{ObjectKind, VcsError};
pub use fsck::{FsckIssue, FsckReport};
pub use gc::{GcReport, PurgeOptions, PurgeReport};
pub use id::{ASSET_DIR_PREFIX, ObjectId, validate_asset_rel_path, validate_doc_id};
pub use lock::{LockInfo, WriteLock};
pub use snapshot::{BODY_FILE, META_FILE};
pub use store::{Repository, write_file_atomically};
pub use tag::{TagInfo, validate_tag_name};

/// 测试共用的临时目录。
#[cfg(test)]
mod test_support {
    use std::ops::Deref;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU32, Ordering};

    use crate::id::ASSET_DIR_PREFIX;
    use crate::snapshot::{BODY_FILE, META_FILE};
    use crate::store::Repository;

    /// 每个用例一个独立目录（进程号 + 递增序号 + 标签），离开作用域时删除。
    pub(super) struct Scratch(PathBuf);

    impl Scratch {
        pub(super) fn new(tag: &str) -> Self {
            static COUNTER: AtomicU32 = AtomicU32::new(0);
            let dir = std::env::temp_dir().join(format!(
                "dnx-vcs-{}-{}-{}",
                std::process::id(),
                COUNTER.fetch_add(1, Ordering::Relaxed),
                tag
            ));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).expect("临时目录应能建");
            Scratch(dir)
        }

        /// 目录路径。
        pub(super) fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Deref for Scratch {
        type Target = Path;

        fn deref(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// 一个带版本库的临时项目，附上写公文与资源的辅助方法。
    pub(super) struct Project {
        /// 项目根目录（临时目录，离开作用域时删除）。
        pub scratch: Scratch,
        /// 这个项目的版本库。
        pub repository: Repository,
    }

    impl Project {
        pub(super) fn new(tag: &str) -> Self {
            let scratch = Scratch::new(tag);
            let repository = Repository::init(&scratch).expect("初始化应成功");
            Project {
                scratch,
                repository,
            }
        }

        /// 写出一份公文（`正文.md` 与 `属性.toml`），返回它的目录。`extra` 接在属性文件末尾。
        pub(super) fn write_doc(&self, doc_id: &str, body: &str, extra: &str) -> PathBuf {
            let dir = self.scratch.path().join("docs").join(doc_id);
            std::fs::create_dir_all(&dir).expect("公文目录应能建");
            std::fs::write(dir.join(BODY_FILE), body).expect("正文应能写入");
            let attributes = format!("doc-id = \"{doc_id}\"\ntitle = \"标题\"\n{extra}");
            std::fs::write(dir.join(META_FILE), attributes).expect("属性应能写入");
            dir
        }

        /// 往公文的 `资源/` 下写一个文件；`relative` 是相对 `资源/` 的路径。
        pub(super) fn write_asset(&self, doc_dir: &Path, relative: &str, bytes: &[u8]) {
            let path = doc_dir.join(ASSET_DIR_PREFIX).join(relative);
            std::fs::create_dir_all(path.parent().expect("资源文件路径有父目录"))
                .expect("资源目录应能建");
            std::fs::write(path, bytes).expect("资源文件应能写入");
        }
    }
}

#[cfg(test)]
mod tests {
    //! 冒烟测试：依赖能编译，且后续施工计划使用的 API 在所锁版本上真实存在。

    use similar::{ChangeTag, TextDiff};

    /// 对象 ID 是 BLAKE3 的小写 hex（64 个字符）。用两组公开的标准测试向量
    /// （空输入与 `"hello world"`）确认算出来的确实是 BLAKE3，而不只是"某个哈希"。
    #[test]
    fn blake3_hash_is_64_lowercase_hex() {
        let empty = blake3::hash(b"").to_hex().to_string();
        assert_eq!(
            empty,
            "af1349b9f5f9a1a6a0404dea36dcc9499bcb25c9adc112b7cc9a93cae41f3262"
        );

        let hello = blake3::hash(b"hello world").to_hex().to_string();
        assert_eq!(
            hello,
            "d74981efa70a0c880b8d8c1985d075dbcbf679b99a5f9914e5aaf96b831a9e24"
        );

        for hex in [&empty, &hello] {
            assert_eq!(hex.len(), 64);
            assert!(
                hex.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')),
                "{hex}"
            );
        }
    }

    /// 正文行级 diff：中文多行文本能分出保留、删除、插入三类，行尾换行符不丢，
    /// 两侧各自拼回去与原文逐字节一致。
    #[test]
    fn similar_line_diff_keeps_chinese_text_intact() {
        let old = "关于开展年度检查的通知\n\n各单位：\n请于本月底前完成自查。\n";
        let new = "关于开展年度检查的通知\n\n各单位：\n请于本月二十日前完成自查并报送材料。\n特此通知。\n";

        let diff = TextDiff::from_lines(old, new);
        let (mut old_side, mut new_side) = (String::new(), String::new());
        for change in diff.iter_all_changes() {
            let value = change.value();
            match change.tag() {
                ChangeTag::Equal => {
                    old_side.push_str(value);
                    new_side.push_str(value);
                }
                ChangeTag::Delete => old_side.push_str(value),
                ChangeTag::Insert => new_side.push_str(value),
            }
        }

        // 前 3 行未变；旧文第 4 行被删；新文第 4、5 行是新增。
        let tags: Vec<ChangeTag> = diff.iter_all_changes().map(|c| c.tag()).collect();
        assert_eq!(
            tags,
            [
                ChangeTag::Equal,
                ChangeTag::Equal,
                ChangeTag::Equal,
                ChangeTag::Delete,
                ChangeTag::Insert,
                ChangeTag::Insert,
            ]
        );
        assert_eq!(old_side, old);
        assert_eq!(new_side, new);
    }

    /// 属性 diff 要比较两份 `属性.toml` 快照：`toml::Table` 读得出字段，并且"键缺失"与
    /// "显式写成空串"是两种能区分的状态——前者回落项目级默认值，后者是作者主动清空
    /// （C-16），混为一谈 diff 就会漏报或误报。
    #[test]
    fn toml_table_keeps_missing_key_apart_from_blank_value() {
        let table: toml::Table =
            "doc-id = \"notice-001\"\ntitle = \"关于开展年度检查的通知\"\nsignature = \"\"\n"
                .parse()
                .expect("属性 TOML 应能解析");

        assert_eq!(table["doc-id"].as_str(), Some("notice-001"));
        assert_eq!(table["title"].as_str(), Some("关于开展年度检查的通知"));
        // 写了空串：键在，值是 ""。
        assert_eq!(
            table.get("signature").and_then(toml::Value::as_str),
            Some("")
        );
        // 没写 date：键不在。
        assert!(!table.contains_key("date"));
    }
}
