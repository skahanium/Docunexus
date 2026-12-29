//! ref：`refs/docs/<doc-id>` 记录每份公文的最新提交，内容是一行对象 ID
//! （[版本管理设计 §2.2]、[§4][版本管理设计 §4]）。
//!
//! 读 ref 不加锁；写 ref 只能在持有写锁时进行，并且永远是提交协议的最后一步——
//! 先写对象、再写提交、最后改 ref，中途崩溃只会留下不被引用的孤儿对象，
//! 不会出现指向缺失对象的提交。
//!
//! [版本管理设计 §2.2]: ../../docs/长期/版本管理设计.md
//! [版本管理设计 §4]: ../../docs/长期/版本管理设计.md

use std::fs;
use std::io;

use crate::error::VcsError;
use crate::id::{ObjectId, validate_doc_id};
use crate::store::Repository;

impl Repository {
    /// 读某份公文的最新提交 ID；这份公文还没有提交过时为 `None`。
    pub(crate) fn read_head(&self, doc_id: &str) -> Result<Option<ObjectId>, VcsError> {
        validate_doc_id(doc_id)?;
        let path = self.ref_path(doc_id);
        let text = match fs::read_to_string(&path) {
            Ok(text) => text,
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(err) => return Err(VcsError::io(&path, "读取版本库引用", err)),
        };
        let value = text.trim();
        let id = ObjectId::parse(value).map_err(|_| VcsError::Io {
            path: path.clone(),
            action: "读取版本库引用",
            reason: format!("文件内容“{value}”不是合法的对象 ID"),
        })?;
        Ok(Some(id))
    }

    /// 把某份公文的最新提交指向 `commit_id`。只能在持有写锁时调用。
    pub(crate) fn write_head(&self, doc_id: &str, commit_id: ObjectId) -> Result<(), VcsError> {
        validate_doc_id(doc_id)?;
        self.write_via_tmp(&self.ref_path(doc_id), format!("{commit_id}\n").as_bytes())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_ref_means_the_document_has_no_history() {
        let scratch = crate::test_support::Scratch::new("refs-none");
        let repository = Repository::init(&scratch).expect("初始化应成功");
        assert_eq!(
            repository
                .read_head("notice-001")
                .expect("没有 ref 是正常情况"),
            None
        );
    }

    #[test]
    fn a_ref_holds_exactly_one_object_id_per_line() {
        let scratch = crate::test_support::Scratch::new("refs-format");
        let repository = Repository::init(scratch.path()).expect("初始化应成功");
        let id = ObjectId::hash("提交".as_bytes());

        let _lock = repository.acquire_lock().expect("取锁应成功");
        repository
            .write_head("notice-001", id)
            .expect("写 ref 应成功");
        let path = repository.ref_path("notice-001");
        assert_eq!(
            std::fs::read_to_string(&path).expect("ref 文件应存在"),
            format!("{id}\n")
        );
        assert_eq!(
            repository.read_head("notice-001").expect("应能读回"),
            Some(id)
        );

        // 首尾空白被容忍（手工整理过的文件），但内容必须是一个合法的对象 ID。
        std::fs::write(&path, format!("  {id}  \n")).expect("应能写入");
        assert_eq!(
            repository.read_head("notice-001").expect("应能读回"),
            Some(id)
        );
        std::fs::write(&path, "随便写的").expect("应能写入");
        let err = repository
            .read_head("notice-001")
            .expect_err("损坏的 ref 应报错");
        assert!(
            matches!(
                err,
                VcsError::Io {
                    action: "读取版本库引用",
                    ..
                }
            ),
            "{err}"
        );
    }

    #[test]
    fn refs_reject_an_invalid_doc_id_without_touching_disk() {
        let scratch = crate::test_support::Scratch::new("refs-bad-id");
        let repository = Repository::init(scratch.path()).expect("初始化应成功");
        let err = repository.read_head("../x").expect_err("应报错");
        assert!(
            matches!(err, VcsError::InvalidName { kind: "doc-id", .. }),
            "{err}"
        );
    }
}
