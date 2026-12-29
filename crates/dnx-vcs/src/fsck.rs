//! 全库完整性校验（[版本管理设计 §5]）。
//!
//! 只读：不加锁，不修改、不修复任何文件。一次报全——遇到一处损坏不停下，能继续的继续；
//! 走不下去的（提交对象读不出来，就无从知道它引用了哪些对象）只报那一处。
//!
//! 报告分两部分：`errors` 是问题（缺失、哈希不符、格式不对、混入了不是对象的文件），
//! 其余三个清单是孤儿与残留——它们不是损坏，可以由 GC 清理。
//!
//! [版本管理设计 §5]: ../../docs/长期/版本管理设计.md

use std::collections::HashSet;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use crate::error::{ObjectKind, VcsError};
use crate::id::{ObjectId, validate_doc_id};
use crate::store::Repository;
use crate::tag::validate_tag_name;

/// 完整性校验发现的一处问题。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FsckIssue {
    /// ref 文件的名字、类型或内容不合法。
    InvalidRef {
        /// 那个文件。
        path: PathBuf,
        /// 哪里不对。
        reason: String,
    },
    /// 标签文件的名字、类型或内容不合法。
    InvalidTag {
        /// 那个文件。
        path: PathBuf,
        /// 哪里不对。
        reason: String,
    },
    /// 提交引用的对象在对象库里不存在。
    MissingObject {
        /// 哪一种对象。
        kind: ObjectKind,
        /// 缺失的对象。
        id: ObjectId,
        /// 引用它的提交；对象是 ref 或标签直接指向的提交时为 `None`。
        referenced_by: Option<ObjectId>,
    },
    /// 对象文件的内容算出的哈希与文件名不一致。
    CorruptObject {
        /// 哪一种对象。
        kind: ObjectKind,
        /// 文件名所声明的对象 ID。
        id: ObjectId,
        /// 内容实际算出的对象 ID。
        actual: ObjectId,
    },
    /// 提交对象读得出来、哈希也对，但文本格式不合法。
    InvalidCommit {
        /// 那个提交。
        id: ObjectId,
        /// 哪里不合法。
        reason: String,
    },
    /// 属性对象不是合法的 UTF-8 或不是合法的 TOML。
    InvalidMeta {
        /// 那个属性对象。
        id: ObjectId,
        /// 哪里不合法。
        reason: String,
    },
    /// 对象库里混入了文件名不是合法对象 ID 的文件。
    ForeignObject {
        /// 那个文件。
        path: PathBuf,
    },
}

impl FsckIssue {
    /// 这处问题出在哪里，给命令行与界面用。
    pub fn path(&self) -> Option<&Path> {
        match self {
            FsckIssue::InvalidRef { path, .. } | FsckIssue::InvalidTag { path, .. } => Some(path),
            FsckIssue::ForeignObject { path } => Some(path),
            _ => None,
        }
    }
}

/// 一次完整性校验的结果。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FsckReport {
    /// 读过的 ref 文件数。
    pub checked_refs: usize,
    /// 读过的标签文件数。
    pub checked_tags: usize,
    /// 校验过的可达提交数。
    pub checked_commits: usize,
    /// 校验过的可达对象数（正文、属性、资源）。
    pub checked_blobs: usize,
    /// 问题。为空才算是干净的版本库。
    pub errors: Vec<FsckIssue>,
    /// 不被任何 ref 或标签引用的提交，按对象 ID 升序。
    pub unreachable_commits: Vec<ObjectId>,
    /// 不被任何 ref 或标签引用的对象，按对象 ID 升序。
    pub unreachable_blobs: Vec<ObjectId>,
    /// `.dnx/tmp/` 里残留的条目名。
    pub leftover_tmp_files: Vec<String>,
}

impl FsckReport {
    /// 没有任何问题。孤儿与残留不算问题，另行列出。
    pub fn is_clean(&self) -> bool {
        self.errors.is_empty()
    }

    /// 给人看的汇总。
    pub fn summary(&self) -> String {
        let mut text = format!(
            "校验了 {} 个 ref、{} 个标签、{} 个提交、{} 个对象；",
            self.checked_refs, self.checked_tags, self.checked_commits, self.checked_blobs
        );
        if self.errors.is_empty() {
            text.push_str("没有发现问题。");
        } else {
            text.push_str(&format!("发现 {} 处问题：", self.errors.len()));
            for issue in &self.errors {
                text.push_str("\n  - ");
                text.push_str(&issue.to_string());
            }
        }
        if !self.unreachable_commits.is_empty() || !self.unreachable_blobs.is_empty() {
            text.push_str(&format!(
                "\n不可达对象：{} 个提交、{} 个对象（可用 gc 清理）",
                self.unreachable_commits.len(),
                self.unreachable_blobs.len()
            ));
        }
        if !self.leftover_tmp_files.is_empty() {
            text.push_str(&format!(
                "\n暂存区残留 {} 项（可用 gc 清理）",
                self.leftover_tmp_files.len()
            ));
        }
        text
    }
}

impl std::fmt::Display for FsckIssue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            FsckIssue::InvalidRef { path, reason } => {
                write!(f, "ref 文件 {} 有问题：{reason}", path.display())
            }
            FsckIssue::InvalidTag { path, reason } => {
                write!(f, "标签文件 {} 有问题：{reason}", path.display())
            }
            FsckIssue::MissingObject {
                kind,
                id,
                referenced_by,
            } => match referenced_by {
                Some(commit) => write!(f, "提交 {commit} 引用的 {kind} 对象 {id} 不存在"),
                None => write!(f, "ref 或标签直接指向的 {kind} 对象 {id} 不存在"),
            },
            FsckIssue::CorruptObject { kind, id, actual } => write!(
                f,
                "{kind} 对象 {id} 已损坏：内容算出的哈希是 {actual}，与文件名不一致"
            ),
            FsckIssue::InvalidCommit { id, reason } => {
                write!(f, "提交对象 {id} 的格式不合法：{reason}")
            }
            FsckIssue::InvalidMeta { id, reason } => {
                write!(f, "属性对象 {id} 不合法：{reason}")
            }
            FsckIssue::ForeignObject { path } => {
                write!(f, "对象库里混入了不是对象的文件 {}", path.display())
            }
        }
    }
}

/// 校验过程中的账本。
struct State {
    report: FsckReport,
    /// 走到过的提交（不论好坏），用来去重与防止死循环。
    visited_commits: HashSet<ObjectId>,
    /// 走到过的对象（已做过存在性与哈希校验）。
    visited_blobs: HashSet<ObjectId>,
    /// 已做过属性 UTF-8 / TOML 格式校验的 meta 对象（同一 blob 先当普通对象再当 meta 时仍须校验）。
    checked_meta_blobs: HashSet<ObjectId>,
}

impl Repository {
    /// 全库完整性校验。只读，不修改任何文件。
    ///
    /// 返回 `Err` 只有一种情况：连扫描本身都做不下去（例如对象目录读不出来）。
    /// 发现的问题一律放在报告的 `errors` 里。
    pub fn fsck(&self) -> Result<FsckReport, VcsError> {
        let mut state = State {
            report: FsckReport::default(),
            visited_commits: HashSet::new(),
            visited_blobs: HashSet::new(),
            checked_meta_blobs: HashSet::new(),
        };

        let roots = self.check_refs(&mut state)?;
        let roots = roots.into_iter().chain(self.check_tags(&mut state)?);
        for root in roots {
            self.check_commit_chain(root, &mut state);
        }
        self.check_object_store(&mut state)?;
        self.check_tmp(&mut state)?;

        state.report.unreachable_commits.sort();
        state.report.unreachable_blobs.sort();
        state.report.leftover_tmp_files.sort();
        Ok(state.report)
    }

    /// 检查全部 ref 文件，返回它们指向的合法根提交。
    fn check_refs(&self, state: &mut State) -> Result<Vec<ObjectId>, VcsError> {
        let dir = self.dnx_dir().join("refs").join("docs");
        let mut roots = Vec::new();
        for entry in read_entries(&dir, "读取版本库引用")? {
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().into_owned();
            let invalid = |reason: String| FsckIssue::InvalidRef {
                path: path.clone(),
                reason,
            };
            if let Err(err) = validate_doc_id(&name) {
                state.report.errors.push(invalid(err.to_string()));
                continue;
            }
            match read_pointer(&path) {
                Ok(id) => {
                    state.report.checked_refs += 1;
                    roots.push(id);
                }
                Err(reason) => state.report.errors.push(invalid(reason)),
            }
        }
        Ok(roots)
    }

    /// 检查全部标签文件，返回它们指向的合法根提交。
    fn check_tags(&self, state: &mut State) -> Result<Vec<ObjectId>, VcsError> {
        let root = self.dnx_dir().join("tags").join("docs");
        let mut roots = Vec::new();
        for doc in read_entries(&root, "读取标签目录")? {
            let doc_path = doc.path();
            let doc_id = doc.file_name().to_string_lossy().into_owned();
            if let Err(err) = validate_doc_id(&doc_id) {
                state.report.errors.push(FsckIssue::InvalidTag {
                    path: doc_path.clone(),
                    reason: format!("公文目录名不合法（{err}）"),
                });
                continue;
            }
            if !is_dir(&doc_path)? {
                state.report.errors.push(FsckIssue::InvalidTag {
                    path: doc_path.clone(),
                    reason: "不是目录".to_string(),
                });
                continue;
            }
            for tag in read_entries(&doc_path, "读取标签目录")? {
                let path = tag.path();
                let name = tag.file_name().to_string_lossy().into_owned();
                let invalid = |reason: String| FsckIssue::InvalidTag {
                    path: path.clone(),
                    reason,
                };
                if let Err(err) = validate_tag_name(&name) {
                    state.report.errors.push(invalid(err.to_string()));
                    continue;
                }
                match read_pointer(&path) {
                    Ok(id) => {
                        state.report.checked_tags += 1;
                        roots.push(id);
                    }
                    Err(reason) => state.report.errors.push(invalid(reason)),
                }
            }
        }
        Ok(roots)
    }

    /// 从 `root` 沿 `parent` 链逐个校验提交及其引用的对象。
    /// 待查队列里带着"是谁引用了它"：根提交来自 ref 或标签，其余来自子提交。
    fn check_commit_chain(&self, root: ObjectId, state: &mut State) {
        let mut pending = vec![(root, None)];
        while let Some((id, referenced_by)) = pending.pop() {
            if !state.visited_commits.insert(id) {
                continue;
            }
            match self.read_commit(id) {
                Ok(commit) => {
                    state.report.checked_commits += 1;
                    self.check_blob(commit.blob, id, state);
                    self.check_meta(commit.meta, id, state);
                    for asset in &commit.assets {
                        self.check_blob(asset.blob, id, state);
                    }
                    if let Some(parent) = commit.parent {
                        pending.push((parent, Some(id)));
                    }
                }
                Err(err) => {
                    state
                        .report
                        .errors
                        .push(issue_for(&err, ObjectKind::Commit, id, referenced_by))
                }
            }
        }
    }

    /// 校验一个提交引用的对象：存在、哈希一致。
    fn check_blob(&self, id: ObjectId, referenced_by: ObjectId, state: &mut State) {
        if !state.visited_blobs.insert(id) {
            return;
        }
        state.report.checked_blobs += 1;
        if let Err(err) = self.read_blob(id) {
            state
                .report
                .errors
                .push(issue_for(&err, ObjectKind::Blob, id, Some(referenced_by)));
        }
    }

    /// 校验属性对象：除了存在、哈希一致，还必须是合法 UTF-8 与合法 TOML（宽容 BOM）。
    fn check_meta(&self, id: ObjectId, referenced_by: ObjectId, state: &mut State) {
        if !state.checked_meta_blobs.insert(id) {
            return;
        }
        let first_blob_visit = state.visited_blobs.insert(id);
        if first_blob_visit {
            state.report.checked_blobs += 1;
        }
        let bytes = match self.read_blob(id) {
            Ok(bytes) => bytes,
            Err(err) => {
                // 第一次见到该 blob 时才报缺失/哈希错，避免同对象既作正文又作属性时重复报错。
                if first_blob_visit {
                    state.report.errors.push(issue_for(
                        &err,
                        ObjectKind::Blob,
                        id,
                        Some(referenced_by),
                    ));
                }
                return;
            }
        };
        let problem = match std::str::from_utf8(&bytes) {
            Err(_) => Some("不是合法的 UTF-8".to_string()),
            Ok(text) => match text.parse::<toml::Table>() {
                Ok(_) => None,
                Err(err) => Some(format!("不是合法的 TOML（{err}）")),
            },
        };
        if let Some(reason) = problem {
            state
                .report
                .errors
                .push(FsckIssue::InvalidMeta { id, reason });
        }
    }

    /// 扫描对象库里的全部文件：混入的文件、损坏的对象、不可达的对象。
    fn check_object_store(&self, state: &mut State) -> Result<(), VcsError> {
        for kind in [ObjectKind::Commit, ObjectKind::Blob] {
            let root = self.objects_dir(kind);
            for prefix in read_entries(&root, "扫描对象目录")? {
                let prefix_name = prefix.file_name().to_string_lossy().into_owned();
                let prefix_path = prefix.path();
                let prefix_ok = prefix_name.len() == 2
                    && prefix_name
                        .bytes()
                        .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
                    && is_dir(&prefix_path)?;
                if !prefix_ok {
                    state
                        .report
                        .errors
                        .push(FsckIssue::ForeignObject { path: prefix_path });
                    continue;
                }
                for entry in read_entries(&prefix_path, "扫描对象目录")? {
                    let path = entry.path();
                    let name = entry.file_name().to_string_lossy().into_owned();
                    let Ok(id) = ObjectId::parse(&format!("{prefix_name}{name}")) else {
                        state.report.errors.push(FsckIssue::ForeignObject { path });
                        continue;
                    };
                    if !entry
                        .file_type()
                        .map_err(|err| VcsError::io(&path, "扫描对象目录", err))?
                        .is_file()
                    {
                        state.report.errors.push(FsckIssue::ForeignObject { path });
                        continue;
                    }
                    let reached = match kind {
                        ObjectKind::Commit => state.visited_commits.contains(&id),
                        ObjectKind::Blob => state.visited_blobs.contains(&id),
                    };
                    // 可达对象在沿链校验时已经读过并校验过，不再重复读盘。
                    if !reached {
                        let bytes =
                            fs::read(&path).map_err(|err| VcsError::io(&path, "读取对象", err))?;
                        let actual = ObjectId::hash(&bytes);
                        if actual != id {
                            state
                                .report
                                .errors
                                .push(FsckIssue::CorruptObject { kind, id, actual });
                        } else if kind == ObjectKind::Commit
                            && crate::Commit::decode(id, &bytes).is_err()
                        {
                            state.report.errors.push(FsckIssue::InvalidCommit {
                                id,
                                reason: "提交对象读得出来，但格式不合法".to_string(),
                            });
                        }
                        match kind {
                            ObjectKind::Commit => state.report.unreachable_commits.push(id),
                            ObjectKind::Blob => state.report.unreachable_blobs.push(id),
                        }
                    }
                }
            }
        }
        Ok(())
    }

    /// 列出 `.dnx/tmp/` 里的残留条目。
    fn check_tmp(&self, state: &mut State) -> Result<(), VcsError> {
        let tmp = self.dnx_dir().join("tmp");
        for entry in read_entries(&tmp, "读取暂存目录")? {
            state
                .report
                .leftover_tmp_files
                .push(entry.file_name().to_string_lossy().into_owned());
        }
        Ok(())
    }
}

/// 把读对象时的错误转成一条问题。
fn issue_for(
    err: &VcsError,
    kind: ObjectKind,
    id: ObjectId,
    referenced_by: Option<ObjectId>,
) -> FsckIssue {
    match err {
        VcsError::ObjectNotFound { .. } => FsckIssue::MissingObject {
            kind,
            id,
            referenced_by,
        },
        VcsError::CorruptObject { actual, .. } => FsckIssue::CorruptObject {
            kind,
            id,
            actual: *actual,
        },
        VcsError::InvalidCommitFormat { reason, .. } => FsckIssue::InvalidCommit {
            id,
            reason: reason.clone(),
        },
        other => FsckIssue::InvalidCommit {
            id,
            reason: other.to_string(),
        },
    }
}

/// 读出一个文件或目录的全部条目；目录不存在时视为空。
fn read_entries(dir: &Path, action: &'static str) -> Result<Vec<fs::DirEntry>, VcsError> {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(err) => return Err(VcsError::io(dir, action, err)),
    };
    entries
        .map(|entry| entry.map_err(|err| VcsError::io(dir, action, err)))
        .collect()
}

fn is_dir(path: &Path) -> Result<bool, VcsError> {
    fs::symlink_metadata(path)
        .map(|meta| meta.is_dir())
        .map_err(|err| VcsError::io(path, "读取目录", err))
}

/// 读一个 ref 或标签文件，要求它是普通文件、内容是一个合法的对象 ID。
fn read_pointer(path: &Path) -> Result<ObjectId, String> {
    let meta = fs::symlink_metadata(path).map_err(|err| err.to_string())?;
    if !meta.is_file() {
        return Err("不是普通文件".to_string());
    }
    let text = fs::read_to_string(path).map_err(|err| err.to_string())?;
    let value = text.trim();
    ObjectId::parse(value).map_err(|_| format!("内容“{value}”不是合法的对象 ID"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::Project;

    const B_BODY: &str = "公文 B 的正文\n";

    /// 公文 A 三个版本（每版改正文、属性与图片）加两个标签；公文 B 一个版本，带一张图片。
    fn setup() -> (Project, PathBuf, Vec<ObjectId>, ObjectId) {
        let project = Project::new("fsck");
        let a = project.write_doc("doc-a", "", "");
        let mut versions = Vec::new();
        for n in 1..=3 {
            std::fs::write(
                a.join(crate::snapshot::BODY_FILE),
                format!("第 {n} 版正文\n"),
            )
            .expect("应能写入");
            std::fs::write(
                a.join(crate::snapshot::META_FILE),
                format!("doc-id = \"doc-a\"\ntitle = \"第 {n} 版标题\"\n"),
            )
            .expect("应能写入");
            std::fs::remove_dir_all(a.join("资源")).ok();
            project.write_asset(&a, "图.png", format!("png-{n}").as_bytes());
            versions.push(
                project
                    .repository
                    .commit("doc-a", &a, "说明")
                    .expect("应能提交")
                    .id,
            );
        }
        project
            .repository
            .create_tag("doc-a", "v1", versions[0])
            .expect("应能打标签");
        project
            .repository
            .create_tag("doc-a", "定稿", versions[2])
            .expect("应能打标签");

        let b = project.write_doc("doc-b", B_BODY, "");
        project.write_asset(&b, "共用.png", b"png-shared");
        let b_head = project
            .repository
            .commit("doc-b", &b, "说明")
            .expect("应能提交")
            .id;
        (project, a, versions, b_head)
    }

    fn object_path(project: &Project, kind: &str, id: ObjectId) -> PathBuf {
        project
            .scratch
            .path()
            .join(format!(".dnx/objects/{kind}"))
            .join(id.prefix())
            .join(id.rest())
    }

    /// 篡改一个对象文件的第一个字节。
    fn tamper(path: &Path) {
        let mut bytes = fs::read(path).expect("应能读取");
        bytes[0] ^= 0x01;
        fs::write(path, bytes).expect("应能写入");
    }

    /// `.dnx/` 下全部文件及其字节，用来证明 fsck 没有动过磁盘。
    fn snapshot_dir(root: &Path) -> Vec<(PathBuf, Vec<u8>)> {
        let mut out = Vec::new();
        fn walk(dir: &Path, out: &mut Vec<(PathBuf, Vec<u8>)>) {
            let Ok(entries) = fs::read_dir(dir) else {
                return;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_dir() {
                    walk(&path, out);
                } else {
                    out.push((path.clone(), fs::read(&path).expect("应能读取")));
                }
            }
        }
        walk(root, &mut out);
        out.sort_by(|a, b| a.0.cmp(&b.0));
        out
    }

    fn commit_of(project: &Project, id: ObjectId) -> crate::Commit {
        project.repository.read_commit(id).expect("应能读取")
    }

    #[test]
    fn a_healthy_repository_is_clean_with_exact_counts() {
        let (project, _a, _versions, _b_head) = setup();
        let report = project.repository.fsck().expect("应能校验");
        assert!(report.is_clean(), "{}", report.summary());
        assert_eq!(report.checked_refs, 2, "两份公文各一个 ref");
        assert_eq!(report.checked_tags, 2);
        assert_eq!(report.checked_commits, 4, "A 三个版本加 B 一个");
        assert_eq!(
            report.checked_blobs, 12,
            "A 九个（三正文、三属性、三图）加 B 三个"
        );
        assert!(report.unreachable_commits.is_empty());
        assert!(report.unreachable_blobs.is_empty());
        assert!(report.leftover_tmp_files.is_empty());
        assert!(
            report.summary().contains("没有发现问题"),
            "{}",
            report.summary()
        );

        // 只读打开的版本库同样能校验。
        let read_only = Repository::open(project.scratch.path()).expect("应能打开");
        assert!(read_only.fsck().expect("应能校验").is_clean());
    }

    #[test]
    fn every_kind_of_damage_is_reported() {
        // 正文对象被篡改。
        let (project, _a, versions, _b) = setup();
        let v1 = commit_of(&project, versions[0]);
        tamper(&object_path(&project, "blob", v1.blob));
        let report = project.repository.fsck().expect("应能校验");
        assert_eq!(
            report.errors,
            vec![FsckIssue::CorruptObject {
                kind: ObjectKind::Blob,
                id: v1.blob,
                actual: ObjectId::hash(
                    &fs::read(object_path(&project, "blob", v1.blob)).expect("应能读取")
                )
            }]
        );
        assert!(!report.is_clean());

        // 属性对象被篡改。
        let (project, _a, versions, _b) = setup();
        let v2 = commit_of(&project, versions[1]);
        tamper(&object_path(&project, "blob", v2.meta));
        let report = project.repository.fsck().expect("应能校验");
        assert!(
            matches!(report.errors.as_slice(), [FsckIssue::CorruptObject { kind: ObjectKind::Blob, id, .. }] if *id == v2.meta),
            "{:?}",
            report.errors
        );

        // 资源对象被篡改。
        let (project, _a, versions, _b) = setup();
        let v3 = commit_of(&project, versions[2]);
        let asset = v3.assets[0].blob;
        tamper(&object_path(&project, "blob", asset));
        let report = project.repository.fsck().expect("应能校验");
        assert!(
            matches!(report.errors.as_slice(), [FsckIssue::CorruptObject { kind: ObjectKind::Blob, id, .. }] if *id == asset),
            "{:?}",
            report.errors
        );

        // 历史里的一个提交文件被删。
        let (project, _a, versions, _b) = setup();
        fs::remove_file(object_path(&project, "commit", versions[0])).expect("应能删除");
        let report = project.repository.fsck().expect("应能校验");
        assert_eq!(
            report.errors,
            vec![FsckIssue::MissingObject {
                kind: ObjectKind::Commit,
                id: versions[0],
                referenced_by: Some(versions[1])
            }]
        );
        assert_eq!(
            report.checked_commits, 3,
            "A 剩下的两个提交与 B 的提交照常校验"
        );

        // 提交文件被篡改。
        let (project, _a, versions, _b) = setup();
        let path = object_path(&project, "commit", versions[2]);
        tamper(&path);
        let report = project.repository.fsck().expect("应能校验");
        assert!(
            matches!(report.errors.as_slice(), [FsckIssue::CorruptObject { kind: ObjectKind::Commit, id, .. }] if *id == versions[2]),
            "{:?}",
            report.errors
        );

        // ref 文件内容不是对象 ID。
        let (project, _a, _versions, _b) = setup();
        let bad_ref = project.scratch.path().join(".dnx/refs/docs/doc-b");
        fs::write(&bad_ref, "不是十六进制").expect("应能写入");
        let report = project.repository.fsck().expect("应能校验");
        assert!(
            matches!(&report.errors[..], [FsckIssue::InvalidRef { path, .. }] if path == &bad_ref),
            "{:?}",
            report.errors
        );
        assert_eq!(report.checked_refs, 1, "坏掉的那个不计入");

        // 属性对象哈希正确但不是 TOML：提交对象直接写进对象库，用标签文件指向它。
        let (project, _a, _versions, _b) = setup();
        let bad_meta = project
            .repository
            .write_blob("这不是 = [合法的".as_bytes())
            .expect("应能写入");
        let commit = project
            .repository
            .write_commit(&crate::Commit {
                version: 1,
                blob: project
                    .repository
                    .write_blob("正文".as_bytes())
                    .expect("应能写入"),
                meta: bad_meta,
                assets: Vec::new(),
                parent: None,
                timestamp: 1,
                message: String::new(),
            })
            .expect("应能写入");
        fs::write(
            project.scratch.path().join(".dnx/refs/docs/doc-c"),
            format!("{commit}\n"),
        )
        .expect("应能写入");
        let report = project.repository.fsck().expect("应能校验");
        assert!(
            matches!(&report.errors[..], [FsckIssue::InvalidMeta { id, .. }] if *id == bad_meta),
            "{:?}",
            report.errors
        );

        // 同一对象既作为正文又作为属性且不是合法 TOML：先走 check_blob 后走 check_meta 时
        // 仍须检出 InvalidMeta，且对象只计入 checked_blobs 一次。
        let (project, _a, _versions, _b) = setup();
        let bad_shared = project
            .repository
            .write_blob("既不是 TOML = [ 也是正文".as_bytes())
            .expect("应能写入");
        let commit = project
            .repository
            .write_commit(&crate::Commit {
                version: 1,
                blob: bad_shared,
                meta: bad_shared,
                assets: Vec::new(),
                parent: None,
                timestamp: 1,
                message: String::new(),
            })
            .expect("应能写入");
        fs::write(
            project.scratch.path().join(".dnx/refs/docs/doc-d"),
            format!("{commit}\n"),
        )
        .expect("应能写入");
        let report = project.repository.fsck().expect("应能校验");
        assert!(
            matches!(&report.errors[..], [FsckIssue::InvalidMeta { id, .. }] if *id == bad_shared),
            "{:?}",
            report.errors
        );
        assert_eq!(
            report.checked_blobs, 13,
            "原有 12 个加新对象 1 个（不重复计数）"
        );
    }

    #[test]
    fn all_damage_is_reported_at_once_and_nothing_on_disk_changes() {
        let (project, _a, versions, b_head) = setup();
        let v1 = commit_of(&project, versions[0]);
        let v3 = commit_of(&project, versions[2]);
        let b = commit_of(&project, b_head);
        tamper(&object_path(&project, "blob", v1.blob));
        tamper(&object_path(&project, "blob", v3.assets[0].blob));
        tamper(&object_path(&project, "blob", b.meta));
        fs::write(project.scratch.path().join(".dnx/refs/docs/坏 ref"), "x").expect("应能写入");
        std::fs::write(
            project
                .scratch
                .path()
                .join(".dnx/objects/blob/随手放的.txt"),
            b"x",
        )
        .expect("应能写入");
        let dnx = project.scratch.path().join(".dnx");
        let before = snapshot_dir(&dnx);

        let report = project.repository.fsck().expect("应能校验");
        assert_eq!(report.errors.len(), 5, "一次报全：{}", report.summary());
        assert_eq!(
            report
                .errors
                .iter()
                .filter(|e| matches!(e, FsckIssue::CorruptObject { .. }))
                .count(),
            3
        );
        assert_eq!(
            report
                .errors
                .iter()
                .filter(|e| matches!(e, FsckIssue::InvalidRef { .. }))
                .count(),
            1,
            "内容不是对象 ID 的 ref"
        );
        assert_eq!(
            report
                .errors
                .iter()
                .filter(|e| matches!(e, FsckIssue::ForeignObject { .. }))
                .count(),
            1
        );
        assert!(!report.is_clean());
        assert!(
            report.summary().contains("5 处问题"),
            "{}",
            report.summary()
        );

        // 只读：磁盘上一个字节都没变。
        assert_eq!(snapshot_dir(&dnx), before);
    }

    #[test]
    fn orphans_and_leftovers_are_listed_and_cleared_by_gc() {
        let (project, _a, _versions, _b) = setup();
        let orphan_blob = project
            .repository
            .write_blob("没人引用".as_bytes())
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
        let broken_blob = project
            .repository
            .write_blob("坏了的孤儿".as_bytes())
            .expect("应能写入");
        tamper(&object_path(&project, "blob", broken_blob));
        fs::write(project.scratch.path().join(".dnx/tmp/中断.tmp"), b"x").expect("应能写入");
        fs::create_dir(project.scratch.path().join(".dnx/tmp/子目录")).expect("应能建目录");

        let report = project.repository.fsck().expect("应能校验");
        assert_eq!(
            report.errors,
            vec![FsckIssue::CorruptObject {
                kind: ObjectKind::Blob,
                id: broken_blob,
                actual: ObjectId::hash(
                    &fs::read(object_path(&project, "blob", broken_blob)).expect("应能读取")
                )
            }]
        );
        assert_eq!(report.unreachable_commits, vec![orphan_commit]);
        let mut expected_blobs = vec![orphan_blob, broken_blob];
        expected_blobs.sort();
        assert_eq!(
            report.unreachable_blobs, expected_blobs,
            "坏掉的孤儿同样列出来"
        );
        assert_eq!(
            report.leftover_tmp_files,
            vec!["中断.tmp".to_string(), "子目录".to_string()]
        );
        assert_eq!(report.checked_commits, 4, "孤儿不算进校验过的提交");
        assert!(
            report.summary().contains("不可达对象：1 个提交、2 个对象"),
            "{}",
            report.summary()
        );

        project.repository.gc().expect("应能回收");
        let report = project.repository.fsck().expect("应能校验");
        assert!(report.is_clean());
        assert!(report.unreachable_commits.is_empty());
        assert!(report.unreachable_blobs.is_empty());
        assert!(report.leftover_tmp_files.is_empty());
    }
}
