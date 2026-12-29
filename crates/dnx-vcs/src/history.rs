//! 线性历史的读取与属性恢复（[版本管理设计 §6.1]、[§3][版本管理设计 §3]）。
//!
//! 全部是只读操作，不加锁；读到的每个提交都经过哈希校验。
//!
//! [版本管理设计 §6.1]: ../../docs/长期/版本管理设计.md
//! [版本管理设计 §3]: ../../docs/长期/版本管理设计.md

use std::collections::HashSet;

use crate::commit_op::CommitRecord;
use crate::error::VcsError;
use crate::store::Repository;

impl Repository {
    /// 某份公文的最新提交；还没有提交过时为 `None`。
    pub fn head(&self, doc_id: &str) -> Result<Option<CommitRecord>, VcsError> {
        match self.read_head(doc_id)? {
            None => Ok(None),
            Some(id) => Ok(Some(self.record(id)?)),
        }
    }

    /// 某份公文的全部提交，从新到旧。
    ///
    /// 沿 `parent` 一直走到首个提交。提交链因磁盘被篡改而出现环时返回
    /// [`VcsError::InvalidCommitFormat`]，不会死循环。
    pub fn log(&self, doc_id: &str) -> Result<Vec<CommitRecord>, VcsError> {
        let mut records = Vec::new();
        let mut seen = HashSet::new();
        let mut next = self.read_head(doc_id)?;
        while let Some(id) = next {
            if !seen.insert(id) {
                return Err(VcsError::InvalidCommitFormat {
                    id,
                    reason: "提交链出现了环：同一个提交在链里出现两次".to_string(),
                });
            }
            let commit = self.read_commit(id)?;
            next = commit.parent;
            records.push(CommitRecord { id, commit });
        }
        Ok(records)
    }

    /// 取回某份公文最近一次提交里的 `属性.toml` 原始字节。
    ///
    /// 工作区的 `属性.toml` 被误删或改坏时，用它恢复；还没有提交过时为 `None`。
    pub fn recover_meta(&self, doc_id: &str) -> Result<Option<Vec<u8>>, VcsError> {
        match self.read_head(doc_id)? {
            None => Ok(None),
            Some(id) => Ok(Some(self.read_blob(self.read_commit(id)?.meta)?)),
        }
    }

    /// 读出并校验一个提交，包成 [`CommitRecord`]。
    fn record(&self, id: crate::id::ObjectId) -> Result<CommitRecord, VcsError> {
        Ok(CommitRecord {
            id,
            commit: self.read_commit(id)?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::Project;

    #[test]
    fn a_document_without_commits_has_an_empty_history_and_nothing_to_recover() {
        let project = Project::new("history-empty");
        assert_eq!(
            project.repository.head("notice-001").expect("应能查询"),
            None
        );
        assert!(
            project
                .repository
                .log("notice-001")
                .expect("应能读历史")
                .is_empty()
        );
        assert_eq!(
            project
                .repository
                .recover_meta("notice-001")
                .expect("应能查询"),
            None
        );
    }

    #[test]
    fn deleted_attributes_are_recovered_from_the_last_commit_byte_for_byte() {
        let project = Project::new("history-recover");
        let dir = project.write_doc(
            "notice-001",
            "正文",
            "signature = \"某单位\"\ndate = \"2026年12月29日\"\n",
        );
        let attributes = std::fs::read(dir.join(crate::snapshot::META_FILE)).expect("应能读取");
        project
            .repository
            .commit("notice-001", &dir, "首次")
            .expect("应能提交");

        std::fs::remove_file(dir.join(crate::snapshot::META_FILE)).expect("应能删除");
        assert_eq!(
            project
                .repository
                .recover_meta("notice-001")
                .expect("应能恢复"),
            Some(attributes),
            "恢复出来的是最近一次提交里的原始字节"
        );
    }

    #[test]
    fn a_corrupt_commit_in_the_history_is_reported_not_skipped() {
        let project = Project::new("history-corrupt");
        let dir = project.write_doc("notice-001", "正文", "");
        let first = project
            .repository
            .commit_at_time("notice-001", &dir, "首次", 1_000)
            .expect("应能提交");
        std::fs::write(dir.join(crate::snapshot::BODY_FILE), "改过的正文").expect("应能写入");
        let second = project
            .repository
            .commit_at_time("notice-001", &dir, "第二次", 2_000)
            .expect("应能提交");

        // 篡改较早的那个提交：历史在读到它时报损坏，而不是悄悄少一条。
        let path = project
            .scratch
            .path()
            .join(".dnx/objects/commit")
            .join(first.id.prefix())
            .join(first.id.rest());
        let mut bytes = std::fs::read(&path).expect("对象文件应存在");
        bytes[0] ^= 0x01;
        std::fs::write(&path, &bytes).expect("应能写入");

        let err = project
            .repository
            .log("notice-001")
            .expect_err("损坏的提交应报错");
        assert_eq!(
            err,
            VcsError::CorruptObject {
                kind: crate::ObjectKind::Commit,
                id: first.id,
                actual: crate::ObjectId::hash(&bytes),
            }
        );
        assert_eq!(
            project
                .repository
                .head("notice-001")
                .expect("最新的提交完好")
                .map(|r| r.id),
            Some(second.id)
        );
    }

    #[test]
    fn history_queries_reject_an_invalid_doc_id() {
        let project = Project::new("history-bad-id");
        let err = project.repository.log("../x").expect_err("应报错");
        assert!(
            matches!(err, VcsError::InvalidName { kind: "doc-id", .. }),
            "{err}"
        );
    }
}
