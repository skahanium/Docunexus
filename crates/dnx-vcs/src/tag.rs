//! 标签：`tags/docs/<doc-id>/<name>` 记一个提交 ID（[版本管理设计 §6.3]）。
//!
//! 标签只在所属公文内唯一，不同公文可以有同名标签。三条规则由这里守住：
//!
//! - 标签只能打在这份公文自己的提交上——提交不在这份公文的历史里就拒绝，
//!   防止把 A 公文的提交标到 B 公文名下；
//! - 同名标签已存在时拒绝创建，不悄悄改指向；要改指向，先删再建；
//! - 标签名是磁盘上的文件名，规则与 `doc-id` 一致，另外不许含 `..`。
//!
//! 创建与删除是写操作（持写锁）；列标签是读操作（不加锁），但读到的每个
//! 标签文件都要能解析成一个合法的对象 ID，否则报错，不跳过。
//!
//! [版本管理设计 §6.3]: ../../docs/长期/版本管理设计.md

use std::fs;
use std::io;

use crate::error::VcsError;
use crate::id::{ObjectId, validate_doc_id};
use crate::store::Repository;

/// 一个标签。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TagInfo {
    /// 标签名。
    pub name: String,
    /// 它指向的提交。
    pub commit: ObjectId,
}

/// 标签名是否可以当 `.dnx/tags/docs/<doc-id>/` 下的文件名。
pub fn validate_tag_name(name: &str) -> Result<(), VcsError> {
    let invalid = |reason: &'static str| VcsError::InvalidName {
        kind: "标签名",
        value: name.to_string(),
        reason,
    };
    if name.is_empty() {
        return Err(invalid("是空串"));
    }
    if name == "." || name == ".." {
        return Err(invalid("是 `.` 或 `..`，不是可用的文件名"));
    }
    if name.contains("..") {
        return Err(invalid("含有 `..`"));
    }
    if name.contains('/') || name.contains('\\') {
        return Err(invalid("含路径分隔符"));
    }
    if name.chars().any(char::is_control) {
        return Err(invalid("含控制字符"));
    }
    // 冒号在 Windows 上是盘符或备用数据流的写法，一律不许。
    if name.contains(':') {
        return Err(invalid("含 `:`（盘符或备用数据流的写法）"));
    }
    if name
        .chars()
        .any(|c| matches!(c, '<' | '>' | '"' | '|' | '?' | '*'))
    {
        return Err(invalid("含 Windows 文件名不允许的字符 `< > : \" | ? *`"));
    }
    if name.ends_with(' ') || name.ends_with('.') {
        return Err(invalid(
            "以空格或 `.` 结尾（Windows 会悄悄剥掉，标签文件就对不上名字）",
        ));
    }
    Ok(())
}

impl Repository {
    /// 给公文 `doc_id` 的提交 `commit_id` 打上名为 `name` 的标签。
    ///
    /// 提交必须在这份公文自己的历史里；同名标签已存在时报错，不改它的指向。
    pub fn create_tag(
        &self,
        doc_id: &str,
        name: &str,
        commit_id: ObjectId,
    ) -> Result<(), VcsError> {
        validate_doc_id(doc_id)?;
        validate_tag_name(name)?;
        let _lock = self.acquire_lock()?;
        self.clean_tmp()?;
        let path = self.tag_path(doc_id, name);
        match fs::symlink_metadata(&path) {
            Ok(_) => {
                return Err(VcsError::TagAlreadyExists {
                    doc_id: doc_id.to_string(),
                    name: name.to_string(),
                });
            }
            Err(err) if err.kind() == io::ErrorKind::NotFound => {}
            Err(err) => return Err(VcsError::io(&path, "检查标签是否已存在", err)),
        }
        let owns = self
            .log(doc_id)?
            .iter()
            .any(|record| record.id == commit_id);
        if !owns {
            return Err(VcsError::ForeignCommit {
                doc_id: doc_id.to_string(),
                commit_id,
            });
        }
        self.write_via_tmp(&path, format!("{commit_id}\n").as_bytes())
    }

    /// 列出公文 `doc_id` 的全部标签，按标签名的 UTF-8 字节序升序。没有标签时为空。
    pub fn list_tags(&self, doc_id: &str) -> Result<Vec<TagInfo>, VcsError> {
        validate_doc_id(doc_id)?;
        let dir = self.tags_dir(doc_id);
        let entries = match fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(err) => return Err(VcsError::io(&dir, "读取标签目录", err)),
        };
        let mut tags = Vec::new();
        for entry in entries {
            let entry = entry.map_err(|err| VcsError::io(&dir, "读取标签目录", err))?;
            let name = entry.file_name().to_string_lossy().into_owned();
            let path = entry.path();
            if !entry
                .file_type()
                .map(|kind| kind.is_file())
                .unwrap_or(false)
            {
                return Err(VcsError::io(
                    &path,
                    "读取标签",
                    io::Error::new(io::ErrorKind::InvalidInput, "不是普通文件"),
                ));
            }
            validate_tag_name(&name)?;
            let text =
                fs::read_to_string(&path).map_err(|err| VcsError::io(&path, "读取标签", err))?;
            let value = text.trim();
            let commit = ObjectId::parse(value).map_err(|_| VcsError::Io {
                path: path.clone(),
                action: "读取标签",
                reason: format!("文件内容“{value}”不是合法的对象 ID"),
            })?;
            tags.push(TagInfo { name, commit });
        }
        tags.sort_by(|a, b| a.name.as_bytes().cmp(b.name.as_bytes()));
        Ok(tags)
    }

    /// 删除公文 `doc_id` 的标签 `name`。标签不存在时报错。
    pub fn delete_tag(&self, doc_id: &str, name: &str) -> Result<(), VcsError> {
        validate_doc_id(doc_id)?;
        validate_tag_name(name)?;
        let _lock = self.acquire_lock()?;
        self.clean_tmp()?;
        let path = self.tag_path(doc_id, name);
        match fs::remove_file(&path) {
            Ok(()) => Ok(()),
            Err(err) if err.kind() == io::ErrorKind::NotFound => Err(VcsError::TagNotFound {
                doc_id: doc_id.to_string(),
                name: name.to_string(),
            }),
            Err(err) => Err(VcsError::io(&path, "删除标签", err)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::Project;

    fn commit(project: &Project, doc_id: &str, dir: &std::path::Path, body: &str) -> ObjectId {
        std::fs::write(dir.join(crate::snapshot::BODY_FILE), body).expect("正文应能写入");
        project
            .repository
            .commit(doc_id, dir, "说明")
            .expect("应能提交")
            .id
    }

    fn tags_path(project: &Project, doc_id: &str) -> std::path::PathBuf {
        project.scratch.path().join(".dnx/tags/docs").join(doc_id)
    }

    #[test]
    fn tags_are_created_listed_and_deleted_per_document() {
        let project = Project::new("tag-roundtrip");
        let notice = project.write_doc("notice-001", "第一版\n", "");
        let order = project.write_doc("order-007", "命令\n", "");
        let v1 = commit(&project, "notice-001", &notice, "第一版\n");
        let v2 = commit(&project, "notice-001", &notice, "第二版\n");
        let order_head = commit(&project, "order-007", &order, "命令\n");

        assert!(
            project
                .repository
                .list_tags("notice-001")
                .expect("应能查询")
                .is_empty()
        );

        project
            .repository
            .create_tag("notice-001", "v1", v1)
            .expect("应能打标签");
        project
            .repository
            .create_tag("notice-001", "定稿", v2)
            .expect("应能打标签");
        project
            .repository
            .create_tag("order-007", "v1", order_head)
            .expect("应能打标签");

        // 落盘形态：一行提交 ID 加换行。
        assert_eq!(
            std::fs::read_to_string(tags_path(&project, "notice-001").join("v1"))
                .expect("应能读取"),
            format!("{v1}\n")
        );
        assert_eq!(
            project
                .repository
                .list_tags("notice-001")
                .expect("应能查询"),
            vec![
                // 按 UTF-8 字节序：`v1` 排在 `定稿` 前面。
                TagInfo {
                    name: "v1".to_string(),
                    commit: v1
                },
                TagInfo {
                    name: "定稿".to_string(),
                    commit: v2
                },
            ]
        );
        // 不同公文互不影响。
        assert_eq!(
            project.repository.list_tags("order-007").expect("应能查询"),
            vec![TagInfo {
                name: "v1".to_string(),
                commit: order_head
            }]
        );

        project
            .repository
            .delete_tag("notice-001", "v1")
            .expect("应能删除");
        assert_eq!(
            project
                .repository
                .list_tags("notice-001")
                .expect("应能查询"),
            vec![TagInfo {
                name: "定稿".to_string(),
                commit: v2
            }]
        );
        assert!(!tags_path(&project, "notice-001").join("v1").exists());

        // 同名标签在另一份公文下原样保留。
        assert!(tags_path(&project, "order-007").join("v1").exists());
    }

    #[test]
    fn creating_a_tag_is_refused_when_a_lock_is_held() {
        let project = Project::new("tag-locked");
        let notice = project.write_doc("notice-001", "第一版\n", "");
        let v1 = commit(&project, "notice-001", &notice, "第一版\n");
        std::fs::write(
            project.scratch.path().join(".dnx/lock"),
            "pid=1\ntimestamp=1\n",
        )
        .expect("应能放置锁文件");

        let err = project
            .repository
            .create_tag("notice-001", "v1", v1)
            .expect_err("应报已锁定");
        assert_eq!(
            err,
            VcsError::Locked {
                pid: Some(1),
                timestamp: Some(1)
            }
        );
        let err = project
            .repository
            .delete_tag("notice-001", "v1")
            .expect_err("应报已锁定");
        assert!(matches!(err, VcsError::Locked { .. }), "{err}");
        // 读操作不受锁影响。
        assert!(
            project
                .repository
                .list_tags("notice-001")
                .expect("应能查询")
                .is_empty()
        );
    }

    #[test]
    fn invalid_names_are_rejected_and_nothing_is_written() {
        let project = Project::new("tag-names");
        let notice = project.write_doc("notice-001", "第一版\n", "");
        let v1 = commit(&project, "notice-001", &notice, "第一版\n");

        let cases: &[(&str, &str)] = &[
            ("", "空串"),
            (".", "`.` 或 `..`"),
            ("..", "`.` 或 `..`"),
            ("v1..v2", "`..`"),
            ("a/b", "路径分隔符"),
            ("a\\b", "路径分隔符"),
            ("tag\n", "控制字符"),
            ("a:b", "`:`"),
            ("a<b", "Windows"),
            ("v1.", "结尾"),
            ("v1 ", "结尾"),
        ];
        for (name, expected) in cases {
            let err = project
                .repository
                .create_tag("notice-001", name, v1)
                .expect_err("非法标签名应被拒绝");
            assert!(
                matches!(err, VcsError::InvalidName { kind: "标签名", ref value, reason }
                    if value == name && reason.contains(expected)),
                "{name:?}: {err}"
            );
            let err = project
                .repository
                .delete_tag("notice-001", name)
                .expect_err("应被拒绝");
            assert!(
                matches!(err, VcsError::InvalidName { .. }),
                "{name:?}: {err}"
            );
        }
        // doc-id 入口同样先校验，不读盘。
        let err = project.repository.list_tags("a/b").expect_err("应被拒绝");
        assert!(
            matches!(err, VcsError::InvalidName { kind: "doc-id", .. }),
            "{err}"
        );
        // 普通名字可用：中文、空格、`=`、单个点在中间。
        for name in ["v1.0", "内部稿 定稿", "a=b", "甲"] {
            project
                .repository
                .create_tag("notice-001", name, v1)
                .expect("合法标签名应能创建");
        }
        assert_eq!(
            project
                .repository
                .list_tags("notice-001")
                .expect("应能查询")
                .len(),
            4
        );
    }

    #[test]
    fn a_tag_must_point_at_a_commit_of_the_same_document() {
        let project = Project::new("tag-foreign");
        let notice = project.write_doc("notice-001", "公文\n", "");
        let order = project.write_doc("order-007", "命令\n", "");
        let notice_head = commit(&project, "notice-001", &notice, "公文\n");
        commit(&project, "order-007", &order, "命令\n");
        // 这份公文还没有任何提交。
        project.write_doc("draft-000", "草稿\n", "");

        for doc_id in ["order-007", "draft-000"] {
            let err = project
                .repository
                .create_tag(doc_id, "错标", notice_head)
                .expect_err("别的公文的提交应被拒绝");
            assert_eq!(
                err,
                VcsError::ForeignCommit {
                    doc_id: doc_id.to_string(),
                    commit_id: notice_head,
                }
            );
            assert!(
                !tags_path(&project, doc_id).exists(),
                "拒绝时不留下任何文件"
            );
        }

        // 历史里的非最新提交也能标。
        let v2 = commit(&project, "notice-001", &notice, "公文改\n");
        project
            .repository
            .create_tag("notice-001", "旧版", notice_head)
            .expect("应能打标签");
        project
            .repository
            .create_tag("notice-001", "新版", v2)
            .expect("应能打标签");
        assert_eq!(
            project
                .repository
                .list_tags("notice-001")
                .expect("应能查询")
                .len(),
            2
        );
    }

    #[test]
    fn an_existing_tag_is_never_silently_moved() {
        let project = Project::new("tag-exists");
        let notice = project.write_doc("notice-001", "第一版\n", "");
        let v1 = commit(&project, "notice-001", &notice, "第一版\n");
        let v2 = commit(&project, "notice-001", &notice, "第二版\n");
        project
            .repository
            .create_tag("notice-001", "定稿", v1)
            .expect("应能打标签");

        let err = project
            .repository
            .create_tag("notice-001", "定稿", v2)
            .expect_err("同名标签应被拒绝");
        assert_eq!(
            err,
            VcsError::TagAlreadyExists {
                doc_id: "notice-001".to_string(),
                name: "定稿".to_string(),
            }
        );
        assert_eq!(
            project
                .repository
                .list_tags("notice-001")
                .expect("应能查询"),
            vec![TagInfo {
                name: "定稿".to_string(),
                commit: v1
            }],
            "标签仍指向原来的提交"
        );

        // 先删再建才能改指向。
        project
            .repository
            .delete_tag("notice-001", "定稿")
            .expect("应能删除");
        project
            .repository
            .create_tag("notice-001", "定稿", v2)
            .expect("应能重新打标签");
        assert_eq!(
            project
                .repository
                .list_tags("notice-001")
                .expect("应能查询")[0]
                .commit,
            v2
        );

        project
            .repository
            .delete_tag("notice-001", "定稿")
            .expect("应能删除");
        let err = project
            .repository
            .delete_tag("notice-001", "定稿")
            .expect_err("再删一次应报不存在");
        assert_eq!(
            err,
            VcsError::TagNotFound {
                doc_id: "notice-001".to_string(),
                name: "定稿".to_string(),
            }
        );
    }

    #[test]
    fn unreadable_tag_files_are_reported_not_skipped() {
        let project = Project::new("tag-corrupt");
        let notice = project.write_doc("notice-001", "第一版\n", "");
        let v1 = commit(&project, "notice-001", &notice, "第一版\n");
        project
            .repository
            .create_tag("notice-001", "好的", v1)
            .expect("应能打标签");

        // 内容不是对象 ID。
        std::fs::write(
            tags_path(&project, "notice-001").join("坏的"),
            "not-an-id\n",
        )
        .expect("应能写入");
        let err = project
            .repository
            .list_tags("notice-001")
            .expect_err("应报错");
        assert!(
            matches!(err, VcsError::Io { action, ref reason, .. } if action == "读取标签" && reason.contains("not-an-id")),
            "{err}"
        );

        std::fs::remove_file(tags_path(&project, "notice-001").join("坏的")).expect("应能删除");
        // 目录里混进了子目录。
        std::fs::create_dir(tags_path(&project, "notice-001").join("目录")).expect("应能建目录");
        let err = project
            .repository
            .list_tags("notice-001")
            .expect_err("应报错");
        assert!(
            matches!(err, VcsError::Io { action, .. } if action == "读取标签"),
            "{err}"
        );
    }
}
