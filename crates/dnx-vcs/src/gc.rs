//! 可达集合、垃圾回收与彻底清除历史（[版本管理设计 §6.4]、[§6.5][版本管理设计 §6.5]，R-01）。
//!
//! 可达集合从全部 ref 与标签出发，沿 `parent` 链走到头，收齐途经的提交及它们引用的正文、
//! 属性与资源对象。不在可达集合里的对象是孤儿，可以删。
//!
//! 清理有两条护栏，碰到任何一条都中止、一个对象都不删（宁可不清，也不能把读不到的活对象
//! 当成孤儿删掉）：
//!
//! - 可达集合算不出来：有 ref 或标签读不出合法的对象 ID，或某个可达对象缺失、损坏；
//! - 对象库里混入了不是对象的文件（`objects/` 下文件名不是合法的对象 ID）。
//!
//! [`Repository::purge`] 在动手之前先算出**其余全部公文**的可达集合，任一公文损坏就中止，
//! 此时 ref、标签、对象与工作区都还没动；被清除的这份公文自己损坏与否不影响清除。
//!
//! [版本管理设计 §6.4]: ../../docs/长期/版本管理设计.md
//! [版本管理设计 §6.5]: ../../docs/长期/版本管理设计.md

use std::collections::HashSet;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use crate::error::{ObjectKind, VcsError};
use crate::id::{ObjectId, validate_doc_id};
use crate::store::Repository;

/// 一次垃圾回收的结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GcReport {
    /// 删掉的不可达提交对象数。
    pub removed_commits: usize,
    /// 删掉的不可达 blob 数。
    pub removed_blobs: usize,
    /// 清理掉的 `.dnx/tmp/` 残留条目数。
    pub removed_tmp_files: usize,
    /// 删掉的对象文件总字节数（不含 `tmp/` 里的残留）。
    pub freed_bytes: u64,
}

/// 彻底清除历史时的工作区选项。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PurgeOptions {
    /// 是否同时删除工作区里的公文目录 `docs/<doc-id>/`（含正文、属性、资源，以及其中未跟踪的文件）。
    /// 每次执行由界面或命令行明确询问用户后传入，库层不做默认假设（C-61）。
    pub delete_workspace: bool,
}

/// 一次彻底清除历史的结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PurgeReport {
    /// 是否删掉了这份公文的 ref（原本就没有时为 `false`）。
    pub removed_ref: bool,
    /// 删掉的标签数。
    pub removed_tags: usize,
    /// 随之进行的对象清理的结果。
    pub gc: GcReport,
    /// 这份公文的历史曾经引用、但别的公文还在用、因此保留下来的对象，按对象 ID 升序。
    /// 调用方应把它明确告知用户。
    pub retained_shared_blobs: Vec<ObjectId>,
    /// 是否删除了工作区里的公文目录。
    pub deleted_workspace: bool,
}

/// 全部可达对象。
#[derive(Debug, Default)]
struct Reachable {
    commits: HashSet<ObjectId>,
    blobs: HashSet<ObjectId>,
}

impl Repository {
    /// 垃圾回收：删掉没有被任何 ref 或标签引用的提交与对象，清空 `.dnx/tmp/`。
    ///
    /// 可达集合算不出来、或对象库里混入了不是对象的文件时中止，一个对象都不删。
    pub fn gc(&self) -> Result<GcReport, VcsError> {
        let _lock = self.acquire_lock()?;
        let reachable = self.reachable(|_| true)?;
        self.sweep(&reachable)
    }

    /// 彻底清除公文 `doc_id` 的全部历史：删掉它的 ref 与全部标签，再把只有它在用的对象删掉。
    ///
    /// 别的公文还在引用的对象（内容相同的正文、属性或资源）会保留下来，列在
    /// [`PurgeReport::retained_shared_blobs`] 里。`delete_workspace` 为真时一并删除工作区里的
    /// `docs/<doc-id>/`。
    ///
    /// 其余任何一个公文的 ref、标签或可达对象损坏时中止，此时什么都没有删。
    pub fn purge(&self, doc_id: &str, options: PurgeOptions) -> Result<PurgeReport, VcsError> {
        validate_doc_id(doc_id)?;
        let _lock = self.acquire_lock()?;

        // 要删工作区的话，先确认那个路径确实是个普通目录：是链接或别的东西就拒绝，
        // 此时历史、标签、对象都还没动。
        let workspace = if options.delete_workspace {
            self.check_workspace(doc_id)?
        } else {
            None
        };

        // 先验其余公文的健康，再动手。
        let remaining = self.reachable(|other| other != doc_id)?;
        // 对象库里混入了不是对象的文件也在动手之前发现：此时 ref、标签、对象都还没删。
        let doomed = self.plan_sweep(&remaining)?;
        let mut target_blobs = HashSet::new();
        self.collect_blobs_best_effort(doc_id, &mut target_blobs);

        let ref_path = self.ref_path(doc_id);
        let removed_ref = match fs::remove_file(&ref_path) {
            Ok(()) => true,
            Err(err) if err.kind() == io::ErrorKind::NotFound => false,
            Err(err) => return Err(VcsError::io(&ref_path, "删除版本库引用", err)),
        };

        let tags_dir = self.tags_dir(doc_id);
        let removed_tags = match fs::read_dir(&tags_dir) {
            Ok(entries) => {
                let count = entries.count();
                fs::remove_dir_all(&tags_dir)
                    .map_err(|err| VcsError::io(&tags_dir, "删除标签目录", err))?;
                count
            }
            Err(err) if err.kind() == io::ErrorKind::NotFound => 0,
            Err(err) => return Err(VcsError::io(&tags_dir, "删除标签目录", err)),
        };

        let (removed_commits, removed_blobs, freed_bytes) = self.apply_sweep(&doomed)?;
        let gc = GcReport {
            removed_commits,
            removed_blobs,
            removed_tmp_files: self.clean_tmp()?,
            freed_bytes,
        };
        let mut retained_shared_blobs: Vec<ObjectId> = target_blobs
            .intersection(&remaining.blobs)
            .copied()
            .collect();
        retained_shared_blobs.sort();

        let deleted_workspace = match workspace {
            Some(dir) => {
                fs::remove_dir_all(&dir).map_err(|err| VcsError::io(&dir, "删除公文目录", err))?;
                true
            }
            None => false,
        };

        Ok(PurgeReport {
            removed_ref,
            removed_tags,
            gc,
            retained_shared_blobs,
            deleted_workspace,
        })
    }

    /// 从全部 ref 与标签出发算出可达集合。`include` 为假的公文不作为起点（purge 排除被清除的公文）。
    /// 任何一个起点读不出合法的对象 ID、或可达对象缺失、损坏都报错。
    fn reachable(&self, include: impl Fn(&str) -> bool) -> Result<Reachable, VcsError> {
        let mut reachable = Reachable::default();
        let refs_dir = self.dnx_dir().join("refs").join("docs");
        for doc_id in self.document_ids(&refs_dir, false, "读取版本库引用")? {
            if !include(&doc_id) {
                continue;
            }
            if let Some(head) = self.read_head(&doc_id)? {
                self.walk(head, &mut reachable, true)?;
            }
        }
        let tags_root = self.dnx_dir().join("tags").join("docs");
        for doc_id in self.document_ids(&tags_root, true, "读取标签目录")? {
            if !include(&doc_id) {
                continue;
            }
            for tag in self.list_tags(&doc_id)? {
                self.walk(tag.commit, &mut reachable, true)?;
            }
        }
        Ok(reachable)
    }

    /// 收集公文 `doc_id` 自己的历史引用过的全部对象。它的历史损坏时照样尽力收集：
    /// 读不出来的提交跳过，不报错——这份公文马上就要被清除，不该因为它自己坏了而清不掉。
    fn collect_blobs_best_effort(&self, doc_id: &str, out: &mut HashSet<ObjectId>) {
        let mut collected = Reachable::default();
        if let Ok(Some(head)) = self.read_head(doc_id) {
            let _ = self.walk(head, &mut collected, false);
        }
        if let Ok(tags) = self.list_tags(doc_id) {
            for tag in tags {
                let _ = self.walk(tag.commit, &mut collected, false);
            }
        }
        out.extend(collected.blobs);
    }

    /// 从 `root` 开始沿 `parent` 链遍历，把提交与它引用的对象记进 `reachable`。
    /// `strict` 为真时，提交或其引用的任一 blob 缺失、损坏都报错中止，防止在损坏仓库里执行清扫。
    /// `strict` 为假时跳过读不出来的提交（供被清除公文收集共享对象使用）。
    fn walk(
        &self,
        root: ObjectId,
        reachable: &mut Reachable,
        strict: bool,
    ) -> Result<(), VcsError> {
        let mut pending = vec![root];
        while let Some(id) = pending.pop() {
            if !reachable.commits.insert(id) {
                continue;
            }
            match self.read_commit(id) {
                Ok(commit) => {
                    let referenced = [commit.blob, commit.meta]
                        .into_iter()
                        .chain(commit.assets.iter().map(|asset| asset.blob));
                    for blob_id in referenced {
                        if reachable.blobs.insert(blob_id) && strict {
                            // 严格模式校验每个可达 blob 存在且哈希匹配（版本管理设计 §6.4 / §6.5），
                            // 同一 blob 只读盘校验一次。
                            self.read_blob(blob_id)?;
                        }
                    }
                    if let Some(parent) = commit.parent {
                        pending.push(parent);
                    }
                }
                Err(err) if strict => return Err(err),
                Err(_) => {}
            }
        }
        Ok(())
    }

    /// 列出 `root` 下的全部公文 ID。
    /// `expect_dir` 为真时要求每个条目是普通目录（标签目录）；为假时要求是普通文件（ref）。
    fn document_ids(
        &self,
        root: &Path,
        expect_dir: bool,
        action: &'static str,
    ) -> Result<Vec<String>, VcsError> {
        let entries = match fs::read_dir(root) {
            Ok(entries) => entries,
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(err) => return Err(VcsError::io(root, action, err)),
        };
        let mut ids = Vec::new();
        for entry in entries {
            let entry = entry.map_err(|err| VcsError::io(root, action, err))?;
            let name = entry.file_name().to_string_lossy().into_owned();
            validate_doc_id(&name)?;
            let kind = entry
                .file_type()
                .map_err(|err| VcsError::io(root, action, err))?;
            let valid_type = if expect_dir {
                kind.is_dir() && !kind.is_symlink()
            } else {
                kind.is_file() && !kind.is_symlink()
            };
            if !valid_type {
                let reason = if expect_dir {
                    "不是普通目录"
                } else {
                    "不是普通文件"
                };
                return Err(VcsError::io(
                    &entry.path(),
                    action,
                    io::Error::new(io::ErrorKind::InvalidInput, reason),
                ));
            }
            ids.push(name);
        }
        Ok(ids)
    }

    /// 删除不在 `reachable` 里的对象，清空 `tmp/`。对象库里混入了不是对象的文件时中止，
    /// 一个对象都不删。只能在持有写锁时调用。
    fn sweep(&self, reachable: &Reachable) -> Result<GcReport, VcsError> {
        let doomed = self.plan_sweep(reachable)?;
        let (removed_commits, removed_blobs, freed_bytes) = self.apply_sweep(&doomed)?;
        Ok(GcReport {
            removed_commits,
            removed_blobs,
            removed_tmp_files: self.clean_tmp()?,
            freed_bytes,
        })
    }

    /// 列出不在 `reachable` 里的全部对象文件，不删任何东西。对象库里混入了不是对象的文件时报错。
    /// 先列清单再动手：任何一个不认识的文件都在删除之前暴露出来。
    fn plan_sweep(
        &self,
        reachable: &Reachable,
    ) -> Result<Vec<(ObjectKind, PathBuf, u64)>, VcsError> {
        let mut doomed = Vec::new();
        for kind in [ObjectKind::Commit, ObjectKind::Blob] {
            let kept = match kind {
                ObjectKind::Commit => &reachable.commits,
                ObjectKind::Blob => &reachable.blobs,
            };
            let root = self.objects_dir(kind);
            let prefixes = match fs::read_dir(&root) {
                Ok(entries) => entries,
                Err(err) if err.kind() == io::ErrorKind::NotFound => continue,
                Err(err) => return Err(VcsError::io(&root, "扫描对象目录", err)),
            };
            for prefix in prefixes {
                let prefix = prefix.map_err(|err| VcsError::io(&root, "扫描对象目录", err))?;
                let prefix_name = prefix.file_name().to_string_lossy().into_owned();
                let prefix_dir = prefix.path();
                let foreign = |path: &Path| VcsError::ForeignObject {
                    path: path.to_path_buf(),
                };
                let is_dir = prefix
                    .file_type()
                    .map_err(|err| VcsError::io(&root, "扫描对象目录", err))?
                    .is_dir();
                if !is_dir
                    || prefix_name.len() != 2
                    || !prefix_name
                        .bytes()
                        .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
                {
                    return Err(foreign(&prefix_dir));
                }
                let objects = fs::read_dir(&prefix_dir)
                    .map_err(|err| VcsError::io(&prefix_dir, "扫描对象目录", err))?;
                for entry in objects {
                    let entry =
                        entry.map_err(|err| VcsError::io(&prefix_dir, "扫描对象目录", err))?;
                    let path = entry.path();
                    let name = entry.file_name().to_string_lossy().into_owned();
                    let id = ObjectId::parse(&format!("{prefix_name}{name}"))
                        .map_err(|_| foreign(&path))?;
                    let kind_of_file = entry
                        .file_type()
                        .map_err(|err| VcsError::io(&prefix_dir, "扫描对象目录", err))?;
                    if !kind_of_file.is_file() {
                        return Err(foreign(&path));
                    }
                    if kept.contains(&id) {
                        continue;
                    }
                    let size = entry
                        .metadata()
                        .map_err(|err| VcsError::io(&path, "扫描对象目录", err))?
                        .len();
                    doomed.push((kind, path, size));
                }
            }
        }

        Ok(doomed)
    }

    /// 按清单删除对象文件，顺手清掉因此变空的前缀目录。只能在持有写锁时调用。
    fn apply_sweep(
        &self,
        doomed: &[(ObjectKind, PathBuf, u64)],
    ) -> Result<(usize, usize, u64), VcsError> {
        let (mut removed_commits, mut removed_blobs, mut freed_bytes) = (0, 0, 0);
        for (kind, path, size) in doomed {
            fs::remove_file(path).map_err(|err| VcsError::io(path, "删除不可达对象", err))?;
            freed_bytes += size;
            match kind {
                ObjectKind::Commit => removed_commits += 1,
                ObjectKind::Blob => removed_blobs += 1,
            }
            // 前缀目录空了就一并删掉，保持对象库整洁；不空时 remove_dir 会失败，不用管。
            if let Some(prefix_dir) = path.parent() {
                let _ = fs::remove_dir(prefix_dir);
            }
        }
        Ok((removed_commits, removed_blobs, freed_bytes))
    }

    /// 看一眼工作区里的公文目录 `docs/<doc-id>/`：不存在返回 `None`，是普通目录返回它的路径。
    /// 是符号链接（或目录联接）或别的类型的文件时拒绝，不跟随、不删除。
    fn check_workspace(&self, doc_id: &str) -> Result<Option<PathBuf>, VcsError> {
        let dir = self.doc_dir(doc_id)?;
        let meta = match fs::symlink_metadata(&dir) {
            Ok(meta) => meta,
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(err) => return Err(VcsError::io(&dir, "删除公文目录", err)),
        };
        let refused = |reason: &str| VcsError::Io {
            path: dir.clone(),
            action: "删除公文目录",
            reason: reason.to_string(),
        };
        if meta.file_type().is_symlink() {
            return Err(refused("是符号链接或目录联接，不跟随删除"));
        }
        if !meta.is_dir() {
            return Err(refused("不是目录"));
        }
        Ok(Some(dir))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::Project;

    const SHARED_PNG: &[u8] = b"\x89PNG-shared";
    const B_BODY: &str = "公文 B 的正文\n";
    const B_META: &str = "doc-id = \"doc-b\"\ntitle = \"B\"\n";
    const PROJECT_TOML: &str = "name = \"项目\"\n";
    const BODIES: [&str; 3] = ["第一版正文\n", "第二版正文\n", "第三版正文\n"];
    const METAS: [&str; 3] = [
        "doc-id = \"doc-a\"\ntitle = \"机密通知\"\n",
        "doc-id = \"doc-a\"\ntitle = \"绝密通知\"\n",
        "doc-id = \"doc-a\"\ntitle = \"绝密通知（修订）\"\n",
    ];
    const IMAGES: [&[u8]; 3] = [b"png-a-1", b"png-a-2", b"png-a-3"];
    const KEEP: PurgeOptions = PurgeOptions {
        delete_workspace: false,
    };
    const REMOVE: PurgeOptions = PurgeOptions {
        delete_workspace: true,
    };
    const NOTHING_LEFT: GcReport = GcReport {
        removed_commits: 0,
        removed_blobs: 0,
        removed_tmp_files: 0,
        freed_bytes: 0,
    };

    /// 写出公文 A 的第 n 版（从 1 起）并提交。
    fn commit_a(project: &Project, dir: &Path, n: usize) -> ObjectId {
        std::fs::write(dir.join(crate::snapshot::BODY_FILE), BODIES[n - 1]).expect("应能写入");
        std::fs::write(dir.join(crate::snapshot::META_FILE), METAS[n - 1]).expect("应能写入");
        std::fs::remove_dir_all(dir.join("资源")).ok();
        project.write_asset(dir, "图.png", IMAGES[n - 1]);
        project
            .repository
            .commit("doc-a", dir, &format!("公文 A 第 {n} 版"))
            .expect("应能提交")
            .id
    }

    /// 公文 A 三个版本加两个标签；公文 B 一个版本，与 A 没有共享内容。
    fn setup() -> (Project, PathBuf, PathBuf, ObjectId) {
        let project = Project::new("gc");
        let a = project.write_doc("doc-a", "", "");
        for n in 1..=3 {
            commit_a(&project, &a, n);
        }
        let log = project.repository.log("doc-a").expect("应能读取");
        project
            .repository
            .create_tag("doc-a", "v1", log[2].id)
            .expect("应能打标签");
        project
            .repository
            .create_tag("doc-a", "定稿", log[0].id)
            .expect("应能打标签");

        let b = project.write_doc("doc-b", B_BODY, "");
        std::fs::write(b.join(crate::snapshot::META_FILE), B_META).expect("应能写入");
        project.write_asset(&b, "共用.png", SHARED_PNG);
        let b_head = project
            .repository
            .commit("doc-b", &b, "公文 B")
            .expect("应能提交")
            .id;
        (project, a, b, b_head)
    }

    /// 对象库里全部文件的字节。
    fn all_object_bytes(project: &Project) -> Vec<Vec<u8>> {
        let mut out = Vec::new();
        for kind in ["blob", "commit"] {
            let root = project.scratch.path().join(format!(".dnx/objects/{kind}"));
            for prefix in std::fs::read_dir(&root).expect("应能读取") {
                let prefix = prefix.expect("条目应可读").path();
                for entry in std::fs::read_dir(&prefix).expect("应能读取") {
                    out.push(std::fs::read(entry.expect("条目应可读").path()).expect("应能读取"));
                }
            }
        }
        out
    }

    /// 哪些片段还能在对象库的某个文件里找到。
    fn still_present(project: &Project, needles: &[&[u8]]) -> Vec<String> {
        let everything = all_object_bytes(project);
        needles
            .iter()
            .filter(|needle| {
                let needle: &[u8] = needle;
                everything
                    .iter()
                    .any(|bytes| bytes.windows(needle.len()).any(|w| w == needle))
            })
            .map(|needle| String::from_utf8_lossy(needle).into_owned())
            .collect()
    }

    fn object_path(project: &Project, kind: &str, id: ObjectId) -> PathBuf {
        project
            .scratch
            .path()
            .join(format!(".dnx/objects/{kind}"))
            .join(id.prefix())
            .join(id.rest())
    }

    fn a_unique_bytes() -> u64 {
        BODIES.iter().map(|b| b.len() as u64).sum::<u64>()
            + METAS.iter().map(|m| m.len() as u64).sum::<u64>()
            + IMAGES.iter().map(|i| i.len() as u64).sum::<u64>()
    }

    #[test]
    fn purge_removes_every_trace_of_the_document_from_disk() {
        let (project, a, _b, b_head) = setup();
        let a_commits: Vec<ObjectId> = project
            .repository
            .log("doc-a")
            .expect("应能读取")
            .iter()
            .map(|record| record.id)
            .collect();
        assert_eq!(a_commits.len(), 3);
        let commit_bytes: u64 = a_commits
            .iter()
            .map(|id| {
                std::fs::metadata(object_path(&project, "commit", *id))
                    .expect("应能读取")
                    .len()
            })
            .sum();

        let report = project.repository.purge("doc-a", KEEP).expect("应能清除");

        assert!(report.removed_ref);
        assert_eq!(report.removed_tags, 2);
        assert_eq!(report.gc.removed_commits, 3);
        assert_eq!(report.gc.removed_blobs, 9, "三份正文、三份属性、三张图");
        assert_eq!(
            report.gc.freed_bytes,
            a_unique_bytes() + commit_bytes,
            "释放的字节数 = 被删的 blob 与提交对象的文件长度之和"
        );
        assert!(report.retained_shared_blobs.is_empty());
        assert!(!report.deleted_workspace);

        // 直接扫磁盘：公文 A 的正文、涉密标题、资源与提交说明都不在任何对象文件里。
        let hits = still_present(
            &project,
            &[
                BODIES[0].as_bytes(),
                BODIES[1].as_bytes(),
                BODIES[2].as_bytes(),
                "机密通知".as_bytes(),
                "绝密通知".as_bytes(),
                b"png-a-1",
                b"png-a-2",
                b"png-a-3",
                "公文 A 第 1 版".as_bytes(),
                "公文 A 第 3 版".as_bytes(),
            ],
        );
        assert!(hits.is_empty(), "对象库里仍能找到：{hits:?}");
        for id in &a_commits {
            assert!(
                !object_path(&project, "commit", *id).exists(),
                "提交 {id} 的文件还在"
            );
        }
        let dnx = project.scratch.path().join(".dnx");
        assert!(!dnx.join("refs/docs/doc-a").exists());
        assert!(!dnx.join("tags/docs/doc-a").exists());
        assert_eq!(project.repository.head("doc-a").expect("应能查询"), None);
        assert!(
            project
                .repository
                .list_tags("doc-a")
                .expect("应能查询")
                .is_empty()
        );

        // 工作区原样保留；公文 B 完好。
        assert_eq!(
            std::fs::read(a.join("正文.md")).expect("应能读取"),
            BODIES[2].as_bytes()
        );
        assert!(a.join("资源/图.png").is_file());
        assert_eq!(
            project
                .repository
                .head("doc-b")
                .expect("应能查询")
                .map(|h| h.id),
            Some(b_head)
        );
    }

    #[test]
    fn purge_can_delete_the_workspace_and_is_idempotent() {
        let (project, a, b, b_head) = setup();
        let project_file = project.scratch.path().join("project.toml");
        std::fs::write(&project_file, PROJECT_TOML).expect("应能写入");
        std::fs::write(a.join("作者随手放的.txt"), "x").expect("应能写入");

        let report = project.repository.purge("doc-a", REMOVE).expect("应能清除");
        assert!(report.deleted_workspace);
        assert!(!a.exists(), "公文目录整个删掉，包括未跟踪文件");
        assert!(b.join("正文.md").is_file(), "别的公文毫发无损");
        assert_eq!(
            std::fs::read(&project_file).expect("应能读取"),
            PROJECT_TOML.as_bytes()
        );
        assert_eq!(
            project
                .repository
                .head("doc-b")
                .expect("应能查询")
                .map(|h| h.id),
            Some(b_head)
        );

        // 已经清过：什么都不再删，也不报错。
        let again = project.repository.purge("doc-a", REMOVE).expect("应能清除");
        assert_eq!(
            again,
            PurgeReport {
                removed_ref: false,
                removed_tags: 0,
                gc: NOTHING_LEFT,
                retained_shared_blobs: Vec::new(),
                deleted_workspace: false,
            }
        );

        // 从来没有提交过的公文同样可以清，工作区按要求删除。
        let draft = project.write_doc("draft", "草稿\n", "");
        let report = project.repository.purge("draft", REMOVE).expect("应能清除");
        assert!(!report.removed_ref);
        assert_eq!(report.removed_tags, 0);
        assert!(report.deleted_workspace && !draft.exists());

        assert!(matches!(
            project.repository.purge("a/b", KEEP),
            Err(VcsError::InvalidName { kind: "doc-id", .. })
        ));
    }

    #[test]
    fn blobs_shared_with_another_document_are_kept_and_reported() {
        let (project, _a, b, b_head) = setup();
        // 公文 B 的第二个版本引用公文 A 第 1 版的正文与那张图。
        std::fs::write(b.join(crate::snapshot::BODY_FILE), BODIES[0]).expect("应能写入");
        project.write_asset(&b, "旧图.png", IMAGES[0]);
        let b_v2 = project
            .repository
            .commit("doc-b", &b, "B 引用了 A 的内容")
            .expect("应能提交")
            .id;
        let mut shared = vec![
            ObjectId::hash(BODIES[0].as_bytes()),
            ObjectId::hash(IMAGES[0]),
        ];
        shared.sort();

        let report = project.repository.purge("doc-a", KEEP).expect("应能清除");
        assert_eq!(
            report.retained_shared_blobs, shared,
            "共享对象按 ID 升序报告"
        );
        assert_eq!(report.gc.removed_blobs, 7, "九个独有对象里有两个是共享的");
        for id in &shared {
            assert!(
                object_path(&project, "blob", *id).exists(),
                "共享对象 {id} 仍在"
            );
        }

        // 公文 B 的历史、回滚照常。
        let log = project.repository.log("doc-b").expect("应能读取");
        assert_eq!(log.iter().map(|r| r.id).collect::<Vec<_>>(), [b_v2, b_head]);
        project
            .repository
            .checkout("doc-b", b_head, &b, true)
            .expect("B 应能回滚到自己的第一个版本");
        assert_eq!(
            std::fs::read(b.join("正文.md")).expect("应能读取"),
            B_BODY.as_bytes()
        );
        assert!(b.join("资源/共用.png").is_file());
    }

    #[test]
    fn a_tag_keeps_objects_alive_until_it_is_purged() {
        let (project, _a, _b, _b_head) = setup();
        // 一个不在任何 ref 链上的独立提交，只有标签指着它。
        let lone_blob = project
            .repository
            .write_blob("只在标签里的正文".as_bytes())
            .expect("应能写入");
        let lone_commit = project
            .repository
            .write_commit(&crate::Commit {
                version: 1,
                blob: lone_blob,
                meta: project
                    .repository
                    .write_blob(b"doc-id = \"doc-a\"\n")
                    .expect("应能写入"),
                assets: Vec::new(),
                parent: None,
                timestamp: 9,
                message: "独立提交".to_string(),
            })
            .expect("应能写入");
        // `create_tag` 只接受历史链上的提交，所以这个标签直接写到磁盘上，
        // 模拟"标签文件还在、指向的提交却不在任何 ref 链上"的局面。
        std::fs::create_dir_all(project.scratch.path().join(".dnx/tags/docs/doc-a"))
            .expect("应能建目录");
        std::fs::write(
            project.scratch.path().join(".dnx/tags/docs/doc-a/独立"),
            format!("{lone_commit}\n"),
        )
        .expect("应能写入");
        assert_eq!(
            project
                .repository
                .list_tags("doc-a")
                .expect("应能查询")
                .len(),
            3
        );

        let report = project.repository.gc().expect("应能回收");
        assert_eq!(
            (report.removed_commits, report.removed_blobs),
            (0, 0),
            "标签指着的东西都活着"
        );
        assert!(object_path(&project, "commit", lone_commit).exists());

        // 清掉公文 A：标签一删，只有它引用的对象随之消失。
        let report = project.repository.purge("doc-a", KEEP).expect("应能清除");
        assert_eq!(report.removed_tags, 3);
        assert_eq!(report.gc.removed_commits, 4, "三个版本加一个独立提交");
        assert!(!object_path(&project, "commit", lone_commit).exists());
        assert!(!object_path(&project, "blob", lone_blob).exists());
    }

    #[test]
    fn gc_removes_orphans_and_temp_files_but_keeps_live_objects() {
        let (project, _a, _b, b_head) = setup();
        let orphan_blob = project
            .repository
            .write_blob("没人引用的内容".as_bytes())
            .expect("应能写入");
        let orphan_commit = project
            .repository
            .write_commit(&crate::Commit {
                version: 1,
                blob: orphan_blob,
                meta: ObjectId::hash(b"m"),
                assets: Vec::new(),
                parent: None,
                timestamp: 1,
                message: String::new(),
            })
            .expect("应能写入");
        let tmp = project.scratch.path().join(".dnx/tmp");
        std::fs::write(tmp.join("中断.tmp"), b"x").expect("应能写入");
        std::fs::create_dir(tmp.join("子目录")).expect("应能建目录");

        let report = project.repository.gc().expect("应能回收");
        assert_eq!(report.removed_commits, 1);
        assert_eq!(report.removed_blobs, 1);
        assert_eq!(report.removed_tmp_files, 2);
        assert!(report.freed_bytes > 0);
        assert!(!object_path(&project, "commit", orphan_commit).exists());
        assert!(!object_path(&project, "blob", orphan_blob).exists());
        assert!(object_path(&project, "blob", ObjectId::hash(SHARED_PNG)).exists());
        assert_eq!(std::fs::read_dir(&tmp).expect("应能读取").count(), 0);
        assert_eq!(project.repository.log("doc-b").expect("应能读取").len(), 1);
        assert_eq!(
            project
                .repository
                .head("doc-b")
                .expect("应能查询")
                .map(|h| h.id),
            Some(b_head)
        );

        // 再回收一次没有可删的东西。
        let again = project.repository.gc().expect("应能回收");
        assert_eq!(again, NOTHING_LEFT);
    }

    #[test]
    fn damage_in_another_document_stops_gc_and_purge_before_anything_is_deleted() {
        let (project, a, _b, b_head) = setup();
        let path = object_path(&project, "commit", b_head);
        let mut bytes = std::fs::read(&path).expect("应能读取");
        bytes[0] ^= 0x01;
        std::fs::write(&path, &bytes).expect("应能篡改");
        let orphan = project
            .repository
            .write_blob("孤儿".as_bytes())
            .expect("应能写入");
        let dnx = project.scratch.path().join(".dnx");

        for err in [
            project.repository.gc().expect_err("有损坏时回收应中止"),
            project
                .repository
                .purge("doc-a", REMOVE)
                .expect_err("有损坏时清除应中止"),
        ] {
            assert!(matches!(err, VcsError::CorruptObject { .. }), "{err}");
        }
        assert!(
            object_path(&project, "blob", orphan).exists(),
            "连孤儿都没删"
        );
        assert!(dnx.join("refs/docs/doc-a").exists(), "ref 没删");
        assert!(dnx.join("tags/docs/doc-a/v1").exists(), "标签没删");
        assert!(a.exists(), "工作区没删");
    }

    #[test]
    fn a_damaged_or_missing_reachable_blob_stops_gc_and_purge_before_anything_is_deleted() {
        let (project, a, _b, b_head) = setup();
        let b_commit = project.repository.read_commit(b_head).expect("应能读取");
        let shared_path = object_path(&project, "blob", b_commit.assets[0].blob);
        let original = std::fs::read(&shared_path).expect("应能读取");
        let orphan = project
            .repository
            .write_blob("孤儿".as_bytes())
            .expect("应能写入");
        let dnx = project.scratch.path().join(".dnx");

        // 1. 篡改公文 B 可达的资源 blob：gc 与 purge("doc-a") 均须中止且零副作用。
        let mut tampered = original.clone();
        tampered[0] ^= 0x01;
        std::fs::write(&shared_path, &tampered).expect("应能篡改");
        for err in [
            project.repository.gc().expect_err("可达 blob 损坏应中止"),
            project
                .repository
                .purge("doc-a", REMOVE)
                .expect_err("其余公文可达 blob 损坏应中止"),
        ] {
            assert!(
                matches!(err, VcsError::CorruptObject { kind: ObjectKind::Blob, id, .. } if id == b_commit.assets[0].blob),
                "{err}"
            );
        }
        assert!(object_path(&project, "blob", orphan).exists());
        assert!(dnx.join("refs/docs/doc-a").exists());
        assert!(dnx.join("tags/docs/doc-a/v1").exists());
        assert!(a.exists());

        // 2. 删除公文 B 可达的资源 blob：同样中止且零副作用。
        std::fs::remove_file(&shared_path).expect("应能删除");
        for err in [
            project.repository.gc().expect_err("可达 blob 缺失应中止"),
            project
                .repository
                .purge("doc-a", REMOVE)
                .expect_err("其余公文可达 blob 缺失应中止"),
        ] {
            assert!(
                matches!(err, VcsError::ObjectNotFound { kind: ObjectKind::Blob, id } if id == b_commit.assets[0].blob),
                "{err}"
            );
        }
        assert!(object_path(&project, "blob", orphan).exists());
        assert!(dnx.join("refs/docs/doc-a").exists());
        assert!(a.exists());

        // 3. refs/docs 下混入目录、tags/docs 下混入普通文件：均应中止，不跳过也不误删。
        std::fs::write(&shared_path, &original).expect("应能恢复");
        let stray_ref_dir = dnx.join("refs/docs/stray-dir");
        std::fs::create_dir(&stray_ref_dir).expect("应能建目录");
        let err = project.repository.gc().expect_err("refs 下有目录应中止");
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
        std::fs::remove_dir(&stray_ref_dir).expect("应能删目录");

        let stray_tag_file = dnx.join("tags/docs/stray-file");
        std::fs::write(&stray_tag_file, "x").expect("应能写入");
        let err = project
            .repository
            .gc()
            .expect_err("tags 下有普通文件应中止");
        assert!(
            matches!(
                err,
                VcsError::Io {
                    action: "读取标签目录",
                    ..
                }
            ),
            "{err}"
        );
    }

    #[test]
    fn damage_in_the_purged_document_itself_does_not_block_the_purge() {
        let (project, _a, _b, b_head) = setup();
        // 把公文 A 最新提交的对象改坏：它自己坏了也应该能被清掉。
        let a_head = project
            .repository
            .head("doc-a")
            .expect("应能查询")
            .unwrap()
            .id;
        let path = object_path(&project, "commit", a_head);
        let mut bytes = std::fs::read(&path).expect("应能读取");
        bytes[0] ^= 0x01;
        std::fs::write(&path, &bytes).expect("应能篡改");

        let report = project.repository.purge("doc-a", KEEP).expect("应能清除");
        assert!(report.removed_ref);
        assert_eq!(
            report.gc.removed_commits, 3,
            "坏掉的提交对象也作为孤儿删掉了"
        );
        assert!(!path.exists());
        assert_eq!(
            project
                .repository
                .head("doc-b")
                .expect("应能查询")
                .map(|h| h.id),
            Some(b_head)
        );
    }

    #[test]
    fn stray_files_in_the_object_store_stop_the_sweep() {
        let (project, _a, _b, _b_head) = setup();
        let blob_root = project.scratch.path().join(".dnx/objects/blob");
        let orphan = project
            .repository
            .write_blob("孤儿".as_bytes())
            .expect("应能写入");

        // 直接放在 objects/blob/ 下的文件。
        std::fs::write(blob_root.join("随手放的.txt"), b"x").expect("应能写入");
        let err = project.repository.gc().expect_err("混入文件应中止");
        assert!(matches!(err, VcsError::ForeignObject { .. }), "{err}");
        assert!(err.to_string().contains("fsck"), "{err}");
        assert!(
            object_path(&project, "blob", orphan).exists(),
            "一个对象都没删"
        );
        std::fs::remove_file(blob_root.join("随手放的.txt")).expect("应能删除");

        // 前缀目录里文件名不是对象 ID 的文件。
        std::fs::create_dir(blob_root.join("ab")).expect("应能建目录");
        std::fs::write(blob_root.join("ab/不是对象"), b"x").expect("应能写入");
        let err = project.repository.gc().expect_err("混入文件应中止");
        assert!(matches!(err, VcsError::ForeignObject { .. }), "{err}");
        assert!(object_path(&project, "blob", orphan).exists());
    }

    #[test]
    fn a_stray_object_file_stops_purge_before_the_ref_and_tags_are_touched() {
        let (project, a, _b, b_head) = setup();
        std::fs::write(
            project
                .scratch
                .path()
                .join(".dnx/objects/blob/随手放的.txt"),
            b"x",
        )
        .expect("应能写入");
        let dnx = project.scratch.path().join(".dnx");

        let err = project
            .repository
            .purge("doc-a", REMOVE)
            .expect_err("混入文件应中止");
        assert!(matches!(err, VcsError::ForeignObject { .. }), "{err}");
        assert!(dnx.join("refs/docs/doc-a").exists(), "ref 没删");
        assert!(dnx.join("tags/docs/doc-a/v1").exists(), "标签没删");
        assert_eq!(
            project.repository.log("doc-a").expect("应能读取").len(),
            3,
            "对象没删"
        );
        assert!(a.exists(), "工作区没删");
        assert_eq!(
            project
                .repository
                .head("doc-b")
                .expect("应能查询")
                .map(|h| h.id),
            Some(b_head)
        );
    }

    #[test]
    fn a_workspace_that_is_a_link_is_not_followed() {
        let (project, a, _b, _b_head) = setup();
        let elsewhere = project.scratch.path().join("别处");
        std::fs::create_dir(&elsewhere).expect("应能建目录");
        std::fs::write(elsewhere.join("重要.txt"), "x").expect("应能写入");
        std::fs::rename(&a, project.scratch.path().join("移走的 doc-a")).expect("应能移走");
        if !make_junction(&elsewhere, &a) {
            eprintln!("本机建不了目录联接，跳过");
            return;
        }

        let err = project
            .repository
            .purge("doc-a", REMOVE)
            .expect_err("链接应被拒绝");
        assert!(
            matches!(err, VcsError::Io { action, .. } if action == "删除公文目录"),
            "{err}"
        );
        assert!(
            elsewhere.join("重要.txt").is_file(),
            "没有跟着链接删别处的东西"
        );
        // 拒绝时什么都没删：历史、标签、ref 都还在。
        assert!(project.scratch.path().join(".dnx/refs/docs/doc-a").exists());
        assert_eq!(project.repository.log("doc-a").expect("应能读取").len(), 3);
    }

    fn make_junction(target: &Path, link: &Path) -> bool {
        #[cfg(windows)]
        {
            std::process::Command::new("cmd")
                .args(["/c", "mklink", "/J"])
                .arg(link)
                .arg(target)
                .output()
                .map(|output| output.status.success())
                .unwrap_or(false)
        }
        #[cfg(not(windows))]
        {
            std::os::unix::fs::symlink(target, link).is_ok()
        }
    }
}
