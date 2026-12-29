//! 提交协议与改动检测（[版本管理设计 §4]，R-08）。
//!
//! 提交的顺序是固定的：
//!
//! 1. 校验 `doc-id`，取得写锁，清理暂存区；
//! 2. 扫描工作区，算出正文、属性与每个资源的对象 ID（这一步只读）；
//! 3. 与当前最新提交逐项比对，完全相同就拒绝提交，不写任何对象；
//! 4. 依次写入资源与正文、属性的对象，再写提交对象，**最后**才把 ref 指向新提交。
//!
//! 第 4 步之前任何时刻中断，ref 仍指向完整有效的旧提交；多出来的对象不被任何提交引用，
//! 由 GC 清理。
//!
//! [版本管理设计 §4]: ../../docs/长期/版本管理设计.md

use std::path::Path;

use crate::commit::{AssetEntry, COMMIT_VERSION, Commit};
use crate::error::VcsError;
use crate::id::{ObjectId, validate_doc_id};
use crate::snapshot::scan_workspace;
use crate::store::Repository;

/// 一次提交落在版本库里的结果：对象 ID 与提交内容。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommitRecord {
    /// 提交对象的对象 ID。
    pub id: ObjectId,
    /// 提交内容。
    pub commit: Commit,
}

impl Repository {
    /// 这份公文有没有尚未提交的改动。
    ///
    /// 纯只读：不写任何对象、不加锁。第一次提交之前恒为"有改动"；之后把工作区的
    /// 正文、属性、资源清单与最新提交逐项比对。最新提交损坏时报错，不当作"有改动"。
    pub fn has_changes(&self, doc_id: &str, doc_dir: &Path) -> Result<bool, VcsError> {
        let snapshot = scan_workspace(doc_id, doc_dir)?;
        match self.read_head(doc_id)? {
            None => Ok(true),
            Some(head) => Ok(!snapshot.matches(&self.read_commit(head)?)),
        }
    }

    /// 提交公文目录 `doc_dir` 的当前内容，提交说明可为空。
    ///
    /// 没有改动时返回 [`VcsError::NothingToCommit`]，不写任何对象。公文目录被移动或改名后，
    /// 传入它实际所在的目录即可，历史按 `doc_id` 延续。
    pub fn commit(
        &self,
        doc_id: &str,
        doc_dir: &Path,
        message: &str,
    ) -> Result<CommitRecord, VcsError> {
        let timestamp = Repository::unix_seconds_now().ok_or_else(|| VcsError::InvalidCommit {
            reason: "系统时钟早于 1970-01-01，无法确定提交时间；请校正系统时间后重试".to_string(),
        })?;
        self.commit_at_time(doc_id, doc_dir, message, timestamp)
    }

    /// 与 [`Repository::commit`] 相同，但提交时间由调用方指定（Unix 秒）。
    ///
    /// 供需要确定结果的场景使用：测试、导入既有历史。
    pub fn commit_at_time(
        &self,
        doc_id: &str,
        doc_dir: &Path,
        message: &str,
        timestamp: u64,
    ) -> Result<CommitRecord, VcsError> {
        validate_doc_id(doc_id)?;

        let lock = self.acquire_lock()?;
        self.clean_tmp()?;

        let snapshot = scan_workspace(doc_id, doc_dir)?;
        let parent = self.read_head(doc_id)?;
        if let Some(head) = parent {
            if snapshot.matches(&self.read_commit(head)?) {
                return Err(VcsError::NothingToCommit {
                    doc_id: doc_id.to_string(),
                });
            }
        }

        // 固定写顺序：对象 → 提交 → ref。扫描时已算好哈希，这里直接复用。
        self.write_blob_with_id(snapshot.body_id, &snapshot.body)?;
        self.write_blob_with_id(snapshot.meta_id, &snapshot.meta)?;
        let mut assets = Vec::with_capacity(snapshot.assets.len());
        for asset in &snapshot.assets {
            self.write_blob_with_id(asset.id, &asset.bytes)?;
            assets.push(AssetEntry {
                path: asset.path.clone(),
                blob: asset.id,
            });
        }
        let commit = Commit {
            version: COMMIT_VERSION,
            blob: snapshot.body_id,
            meta: snapshot.meta_id,
            assets,
            parent,
            timestamp,
            message: message.to_string(),
        };
        let id = self.write_commit(&commit)?;
        self.write_head(doc_id, id)?;

        drop(lock);
        Ok(CommitRecord { id, commit })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::Project;

    const BODY_V1: &str = "# 关于开展年度检查的通知\n\n各单位：\n请于本月底前完成自查。\n";
    const BODY_V2: &str =
        "# 关于开展年度检查的通知\n\n各单位：\n请于本月二十日前完成自查并报送材料。\n";

    /// 数一数对象库某一种对象下了多少个文件。
    fn object_count(project: &Project, kind: &str) -> usize {
        let mut count = 0;
        let root = project.scratch.path().join(format!(".dnx/objects/{kind}"));
        for prefix in std::fs::read_dir(&root).expect("对象目录应可读") {
            let prefix = prefix.expect("条目应可读").path();
            count += std::fs::read_dir(prefix).expect("子目录应可读").count();
        }
        count
    }

    #[test]
    fn a_first_and_a_second_commit_form_a_linear_history() {
        let project = Project::new("commit-linear");
        let dir = project.write_doc("notice-001", BODY_V1, "");
        project.write_asset(&dir, "图1.png", b"png-1");

        let first = project
            .repository
            .commit_at_time("notice-001", &dir, "首次提交\n补充说明一行", 1_000)
            .expect("首次提交应成功");
        assert_eq!(first.commit.parent, None);
        assert_eq!(first.commit.timestamp, 1_000);
        assert_eq!(first.commit.message, "首次提交\n补充说明一行");
        assert_eq!(first.commit.blob, ObjectId::hash(BODY_V1.as_bytes()));
        assert_eq!(first.commit.assets.len(), 1);
        assert_eq!(
            first.id,
            ObjectId::hash(&first.commit.encode().expect("应能编码"))
        );

        // 对象、提交、ref 都已落盘，ref 指向新提交。
        let dnx = project.scratch.path().join(".dnx");
        assert!(
            dnx.join("objects/commit")
                .join(first.id.prefix())
                .join(first.id.rest())
                .is_file()
        );
        assert_eq!(
            std::fs::read_to_string(dnx.join("refs/docs/notice-001")).expect("ref 应存在"),
            format!("{}\n", first.id)
        );
        assert_eq!(object_count(&project, "commit"), 1);
        // 正文、属性、一张图片：三个 blob。
        assert_eq!(object_count(&project, "blob"), 3);

        std::fs::write(dir.join(crate::snapshot::BODY_FILE), BODY_V2).expect("应能写入");
        let second = project
            .repository
            .commit_at_time("notice-001", &dir, "", 2_000)
            .expect("第二次提交应成功，说明可以为空");
        assert_eq!(second.commit.parent, Some(first.id));
        assert_eq!(second.commit.message, "");

        let history = project.repository.log("notice-001").expect("应能读历史");
        assert_eq!(
            history.iter().map(|r| r.id).collect::<Vec<_>>(),
            [second.id, first.id],
            "新的在前"
        );
        assert_eq!(history[0].commit, second.commit);
        assert_eq!(history[1].commit, first.commit);
    }

    #[test]
    fn committing_without_changes_is_rejected_and_writes_nothing() {
        let project = Project::new("commit-unchanged");
        let dir = project.write_doc("notice-001", BODY_V1, "");
        project.write_asset(&dir, "图1.png", b"png-1");
        project
            .repository
            .commit("notice-001", &dir, "首次")
            .expect("首次提交应成功");
        let blobs_before = object_count(&project, "blob");
        let commits_before = object_count(&project, "commit");
        let head_before = project.repository.read_head("notice-001").expect("应能读");

        assert!(
            !project
                .repository
                .has_changes("notice-001", &dir)
                .expect("应能判断")
        );

        let err = project
            .repository
            .commit("notice-001", &dir, "再次提交")
            .expect_err("没有改动应拒绝提交");
        assert_eq!(
            err,
            VcsError::NothingToCommit {
                doc_id: "notice-001".to_string()
            }
        );
        assert_eq!(object_count(&project, "blob"), blobs_before, "不写新对象");
        assert_eq!(object_count(&project, "commit"), commits_before);
        assert_eq!(
            project.repository.read_head("notice-001").expect("应能读"),
            head_before
        );
    }

    #[test]
    fn changing_the_body_the_attributes_or_the_assets_is_a_change() {
        let dir_change = |tag: &str, change: fn(&Project, &std::path::Path)| {
            let project = Project::new(tag);
            let dir = project.write_doc("notice-001", BODY_V1, "");
            project.write_asset(&dir, "图1.png", b"png-1");
            project
                .repository
                .commit("notice-001", &dir, "首次")
                .expect("首次提交应成功");
            assert!(
                !project
                    .repository
                    .has_changes("notice-001", &dir)
                    .expect("应能判断")
            );

            change(&project, &dir);

            assert!(
                project
                    .repository
                    .has_changes("notice-001", &dir)
                    .expect("应能判断"),
                "{tag} 之后应判断为有改动"
            );
            project
                .repository
                .commit("notice-001", &dir, "第二次")
                .expect("有改动就应能提交");
        };

        dir_change("change-body", |_, dir| {
            std::fs::write(dir.join(crate::snapshot::BODY_FILE), BODY_V2).expect("应能写入");
        });
        dir_change("change-meta", |_, dir| {
            std::fs::write(
                dir.join(crate::snapshot::META_FILE),
                "doc-id = \"notice-001\"\ntitle = \"改过的标题\"\n",
            )
            .expect("应能写入");
        });
        dir_change("change-asset", |project, dir| {
            project.write_asset(dir, "图1.png", b"png-2");
        });
        dir_change("add-asset", |project, dir| {
            project.write_asset(dir, "图2.png", b"png-3");
        });
        dir_change("remove-asset", |_, dir| {
            std::fs::remove_file(dir.join("资源/图1.png")).expect("应能删除");
        });
    }

    #[test]
    fn files_outside_the_snapshot_do_not_count_as_changes() {
        let project = Project::new("commit-untracked");
        let dir = project.write_doc("notice-001", BODY_V1, "");
        project
            .repository
            .commit("notice-001", &dir, "首次")
            .expect("首次提交应成功");

        std::fs::write(
            project.scratch.path().join("project.toml"),
            "name = \"改名后的项目\"\n",
        )
        .expect("应能写入");
        std::fs::write(dir.join("草稿.tmp"), "随手记").expect("应能写入");
        std::fs::write(dir.join("属性.toml.bak"), "上一版属性").expect("应能写入");
        std::fs::write(dir.join("成品.docx"), b"PK\x05\x06").expect("应能写入");

        assert!(
            !project
                .repository
                .has_changes("notice-001", &dir)
                .expect("应能判断"),
            "project.toml 与未跟踪文件不进快照（C-12）"
        );
        assert!(matches!(
            project.repository.commit("notice-001", &dir, "提交"),
            Err(VcsError::NothingToCommit { .. })
        ));
    }

    #[test]
    fn histories_are_independent_for_each_document() {
        let project = Project::new("commit-independent");
        let dir_a = project.write_doc("doc-a", "A 的正文", "");
        let dir_b = project.write_doc("doc-b", "B 的正文", "");
        project
            .repository
            .commit_at_time("doc-a", &dir_a, "A-1", 1_000)
            .expect("应能提交");
        project
            .repository
            .commit_at_time("doc-b", &dir_b, "B-1", 2_000)
            .expect("应能提交");
        std::fs::write(dir_a.join(crate::snapshot::BODY_FILE), "A 改过了").expect("应能写入");
        std::fs::write(dir_b.join(crate::snapshot::BODY_FILE), "B 也改了").expect("应能写入");
        let a2 = project
            .repository
            .commit_at_time("doc-a", &dir_a, "A-2", 3_000)
            .expect("应能提交");

        let log_a = project.repository.log("doc-a").expect("应能读历史");
        let log_b = project.repository.log("doc-b").expect("应能读历史");
        assert_eq!(
            log_a
                .iter()
                .map(|r| r.commit.message.as_str())
                .collect::<Vec<_>>(),
            ["A-2", "A-1"]
        );
        assert_eq!(
            log_b
                .iter()
                .map(|r| r.commit.message.as_str())
                .collect::<Vec<_>>(),
            ["B-1"]
        );
        assert_eq!(
            a2.commit.blob,
            ObjectId::hash("A 改过了".as_bytes()),
            "提交 A 不会带上 B 的改动"
        );
        assert!(
            project
                .repository
                .has_changes("doc-b", &dir_b)
                .expect("应能判断"),
            "提交 A 之后 B 的改动仍在"
        );
    }

    #[test]
    fn moving_the_document_directory_keeps_its_history() {
        let project = Project::new("commit-moved");
        let dir = project.write_doc("notice-001", BODY_V1, "");
        let first = project
            .repository
            .commit_at_time("notice-001", &dir, "首次", 1_000)
            .expect("应能提交");

        // 公文目录被改名或移动：目录名不再等于 doc-id。
        let moved = project.scratch.path().join("docs/改名后的目录");
        std::fs::rename(&dir, &moved).expect("应能移动");
        std::fs::write(moved.join(crate::snapshot::BODY_FILE), BODY_V2).expect("应能写入");
        assert!(
            project
                .repository
                .has_changes("notice-001", &moved)
                .expect("应能判断")
        );
        let second = project
            .repository
            .commit_at_time("notice-001", &moved, "移动之后", 2_000)
            .expect("应能提交");

        assert_eq!(second.commit.parent, Some(first.id), "历史链延续");
        assert_eq!(
            project
                .repository
                .log("notice-001")
                .expect("应能读历史")
                .len(),
            2
        );
        assert_eq!(
            project
                .repository
                .doc_dir("notice-001")
                .expect("合法 doc-id"),
            project.scratch.path().join("docs").join("notice-001"),
            "默认目录只按 doc-id 解析，调用方需要自己传移动后的目录"
        );
    }

    #[test]
    fn an_invalid_doc_id_or_a_missing_document_is_rejected() {
        let project = Project::new("commit-bad-input");
        for doc_id in ["", "../x", "a/b", "abc."] {
            let err = project
                .repository
                .commit(doc_id, project.scratch.path(), "说明")
                .expect_err("非法 doc-id 应被拒绝");
            assert!(
                matches!(err, VcsError::InvalidName { kind: "doc-id", .. }),
                "{err}"
            );
        }

        let err = project
            .repository
            .commit(
                "notice-001",
                &project.scratch.path().join("不存在的目录"),
                "说明",
            )
            .expect_err("公文目录不存在应报错");
        assert!(
            matches!(
                err,
                VcsError::Io {
                    action: "读取属性文件",
                    ..
                }
            ),
            "{err}"
        );
    }

    #[test]
    fn a_held_lock_blocks_the_commit_before_anything_is_written() {
        let project = Project::new("commit-locked");
        let dir = project.write_doc("notice-001", BODY_V1, "");

        // 另一个写操作正占着锁。
        let held = project.repository.acquire_lock().expect("取锁应成功");
        let err = project
            .repository
            .commit("notice-001", &dir, "说明")
            .expect_err("锁被占用应拒绝提交");
        assert!(
            matches!(err, VcsError::Locked { pid: Some(pid), timestamp: Some(_) } if pid == std::process::id()),
            "{err}"
        );
        assert_eq!(object_count(&project, "blob"), 0, "不写任何对象");
        assert_eq!(object_count(&project, "commit"), 0);
        assert_eq!(
            project.repository.read_head("notice-001").expect("应能读"),
            None
        );
        assert!(held.path().is_file(), "不会删掉别人的锁");

        drop(held);
        project
            .repository
            .commit("notice-001", &dir, "说明")
            .expect("锁释放后应能提交");
        assert!(
            !project.scratch.path().join(".dnx/lock").exists(),
            "提交结束后锁被释放"
        );
    }

    #[test]
    fn a_commit_cleans_leftovers_in_the_staging_area_under_the_lock() {
        let project = Project::new("commit-clean-tmp");
        let dir = project.write_doc("notice-001", BODY_V1, "");
        let tmp = project.scratch.path().join(".dnx/tmp");
        std::fs::write(tmp.join("123-7.tmp"), "中断留下的".as_bytes()).expect("应能写入");

        project
            .repository
            .commit("notice-001", &dir, "说明")
            .expect("应能提交");

        assert_eq!(std::fs::read_dir(&tmp).expect("暂存区应可读").count(), 0);
    }

    #[test]
    fn unreferenced_objects_do_not_disturb_the_history() {
        let project = Project::new("commit-orphans");
        let dir = project.write_doc("notice-001", BODY_V1, "");
        let first = project
            .repository
            .commit_at_time("notice-001", &dir, "首次", 1_000)
            .expect("应能提交");

        // 模拟提交在改 ref 之前中断：对象已写出，ref 还指向旧提交。
        let orphan = Commit {
            version: 1,
            blob: project
                .repository
                .write_blob(BODY_V2.as_bytes())
                .expect("应能写入"),
            meta: first.commit.meta,
            assets: Vec::new(),
            parent: Some(first.id),
            timestamp: 1_500,
            message: "不会被引用的提交".to_string(),
        };
        project.repository.write_commit(&orphan).expect("应能写入");

        assert_eq!(
            project.repository.read_head("notice-001").expect("应能读"),
            Some(first.id)
        );
        let history = project.repository.log("notice-001").expect("应能读历史");
        assert_eq!(history.iter().map(|r| r.id).collect::<Vec<_>>(), [first.id]);
        assert!(
            !project
                .repository
                .has_changes("notice-001", &dir)
                .expect("应能判断"),
            "改动只与最新提交比对，不被引用的孤儿对象不参与"
        );
    }
}
