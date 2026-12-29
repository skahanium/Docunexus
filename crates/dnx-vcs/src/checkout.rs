//! 回滚与历史版本检出（[版本管理设计 §6.2]，R-05）。
//!
//! 两个操作共用同一套"先把目标提交引用的全部对象读进内存并校验完，再动任何文件"的流程：
//! 对象缺失或损坏时，工作区或目标目录一个字节都不会被写。
//!
//! - **回滚**（[`Repository::checkout`]）：把历史提交的正文、属性与资源写回公文目录，
//!   删除 `资源/` 下不在该版本清单里的文件；只动这份公文，不改 ref。工作区有未提交改动时，
//!   除非调用方要求强制，否则拒绝。
//! - **检出**（[`Repository::export_version`]）：把历史版本写到一个空目录或尚不存在的目录，
//!   目标不得落在 `.dnx/` 之内；纯读版本库，不加锁。
//!
//! 文件逐个原子替换，但一次回滚涉及的多个文件之间不是整体原子的：中途崩溃会留下一部分新、
//! 一部分旧的工作区，重新回滚一次即可。
//!
//! [版本管理设计 §6.2]: ../../docs/长期/版本管理设计.md

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use crate::error::VcsError;
use crate::id::{ASSET_DIR_PREFIX, ObjectId, validate_doc_id};
use crate::snapshot::{BODY_FILE, META_FILE, ScannedAsset, list_asset_files};
use crate::store::{Repository, write_file_atomically};

/// 一次回滚的结果，供命令行或界面汇报。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CheckoutReport {
    /// 写回工作区的资源文件数。
    pub written_assets: usize,
    /// 从工作区删除的、目标版本里没有的资源文件数。
    pub removed_assets: usize,
}

/// 一次检出的结果，供命令行或界面汇报。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExportReport {
    /// 写到目标目录的资源文件数。
    pub written_assets: usize,
}

/// 一个提交引用的全部内容，已经读出并校验过。
struct LoadedVersion {
    body: Vec<u8>,
    meta: Vec<u8>,
    assets: Vec<ScannedAsset>,
}

impl Repository {
    /// 把公文 `doc_id` 回滚到提交 `commit_id`：正文、属性与资源都还原成那个版本的样子。
    ///
    /// 提交必须在这份公文自己的历史里。工作区有尚未提交的改动、或正文 / 属性缺失、损坏时，
    /// `force_if_dirty` 为 `false` 则返回 [`VcsError::DirtyWorkspace`]，不动任何文件；
    /// 为 `true` 则跳过这项检查，用于从误删文件的状态恢复。回滚不改 ref。
    pub fn checkout(
        &self,
        doc_id: &str,
        commit_id: ObjectId,
        doc_dir: &Path,
        force_if_dirty: bool,
    ) -> Result<CheckoutReport, VcsError> {
        validate_doc_id(doc_id)?;
        let _lock = self.acquire_lock()?;
        self.clean_tmp()?;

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
        if !force_if_dirty && self.has_changes(doc_id, doc_dir)? {
            return Err(VcsError::DirtyWorkspace {
                doc_id: doc_id.to_string(),
            });
        }

        let version = self.load_version(commit_id)?;
        // 写回任何文件前先扫描当前工作区的 `资源/`：若里面混有符号链接或不可读目录，
        // 立刻报错并保持工作区零改动，不留下“新正文 + 旧多余资源”的半截状态。
        let existing_assets = list_asset_files(doc_dir)?;

        fs::create_dir_all(doc_dir).map_err(|err| VcsError::io(doc_dir, "创建公文目录", err))?;
        let written_assets = write_version(doc_dir, &version)?;

        // `资源/` 下的文件都算受跟踪：不在目标版本清单里的一律删除。
        let kept: std::collections::HashSet<&str> = version
            .assets
            .iter()
            .map(|asset| asset.path.as_str())
            .collect();
        let mut removed_assets = 0;
        let resource_root = doc_dir.join(ASSET_DIR_PREFIX.trim_end_matches('/'));
        for (relative, path) in existing_assets {
            if kept.contains(&relative.as_str()) {
                continue;
            }
            fs::remove_file(&path).map_err(|err| VcsError::io(&path, "删除多余的资源", err))?;
            removed_assets += 1;
            prune_empty_dirs(&path, &resource_root);
        }

        Ok(CheckoutReport {
            written_assets,
            removed_assets,
        })
    }

    /// 把提交 `commit_id` 的正文、属性与资源写到 `target_dir`，不改 ref、不动工作区。
    ///
    /// `target_dir` 必须是尚不存在的目录或空目录，并且不得位于 `.dnx/` 之内
    /// （按解析掉 `..` 之后的真实路径判断）。写入中途失败时删除本次写出的文件。
    pub fn export_version(
        &self,
        commit_id: ObjectId,
        target_dir: &Path,
    ) -> Result<ExportReport, VcsError> {
        let version = self.load_version(commit_id)?;
        let rejected = |reason: String| VcsError::ExportTarget {
            path: target_dir.to_path_buf(),
            reason,
        };

        let resolved = resolve_path(target_dir)
            .map_err(|err| VcsError::io(target_dir, "解析目标目录", err))?;
        let dnx = resolve_path(&self.dnx_dir())
            .map_err(|err| VcsError::io(target_dir, "解析目标目录", err))?;
        if resolved.starts_with(&dnx) {
            return Err(rejected("目标目录在版本库的 `.dnx/` 之内".to_string()));
        }

        match fs::symlink_metadata(target_dir) {
            Ok(meta) if !meta.is_dir() => return Err(rejected("已存在，但不是目录".to_string())),
            Ok(_) => {
                let empty = fs::read_dir(target_dir)
                    .map_err(|err| VcsError::io(target_dir, "读取目标目录", err))?
                    .next()
                    .is_none();
                if !empty {
                    return Err(rejected("目录不是空的，检出会覆盖里面的文件".to_string()));
                }
            }
            Err(err) if err.kind() == io::ErrorKind::NotFound => {}
            Err(err) => return Err(VcsError::io(target_dir, "读取目标目录", err)),
        }

        let created_target = !target_dir.exists();
        match write_version(target_dir, &version) {
            Ok(written_assets) => Ok(ExportReport { written_assets }),
            Err(err) => {
                // 不留半截的版本：这次写出的文件与建出来的目录都撤掉。
                let _ = remove_written(target_dir, &version, created_target);
                Err(err)
            }
        }
    }

    /// 读出提交引用的全部对象并逐个校验哈希。任何一个缺失或损坏都报错。
    fn load_version(&self, commit_id: ObjectId) -> Result<LoadedVersion, VcsError> {
        let commit = self.read_commit(commit_id)?;
        let body = self.read_blob(commit.blob)?;
        let meta = self.read_blob(commit.meta)?;
        let mut assets = Vec::with_capacity(commit.assets.len());
        for entry in &commit.assets {
            assets.push(ScannedAsset {
                path: entry.path.clone(),
                bytes: self.read_blob(entry.blob)?,
                id: entry.blob,
            });
        }
        Ok(LoadedVersion { body, meta, assets })
    }
}

/// 把一个版本写进 `dir`：正文、属性与全部资源（`dir` 与资源的子目录按需创建），返回写出的资源数。
fn write_version(dir: &Path, version: &LoadedVersion) -> Result<usize, VcsError> {
    fs::create_dir_all(dir).map_err(|err| VcsError::io(dir, "创建目标目录", err))?;
    let write = |path: &Path, bytes: &[u8]| {
        write_file_atomically(path, bytes).map_err(|err| VcsError::io(path, "写入文件", err))
    };
    write(&dir.join(BODY_FILE), &version.body)?;
    write(&dir.join(META_FILE), &version.meta)?;

    for asset in &version.assets {
        let path = dir.join(asset.path.replace('/', std::path::MAIN_SEPARATOR_STR));
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|err| VcsError::io(parent, "创建资源目录", err))?;
        }
        write(&path, &asset.bytes)?;
    }
    Ok(version.assets.len())
}

/// 撤掉一次写出的全部文件；`remove_root` 为真时连目录本身一起删。尽力而为，失败不报。
fn remove_written(dir: &Path, version: &LoadedVersion, remove_root: bool) -> io::Result<()> {
    let mut paths = vec![dir.join(BODY_FILE), dir.join(META_FILE)];
    paths.extend(
        version
            .assets
            .iter()
            .map(|asset| dir.join(asset.path.replace('/', std::path::MAIN_SEPARATOR_STR))),
    );
    for path in &paths {
        match fs::remove_file(path) {
            Ok(()) => {}
            // 从最深的文件往上逐级清掉因此变空的目录。
            Err(err) if err.kind() == io::ErrorKind::NotFound => {}
            Err(err) => return Err(err),
        }
        if let Some(parent) = path.parent() {
            let mut empty = parent;
            while empty.starts_with(dir) && empty != dir {
                if fs::remove_dir(empty).is_err() {
                    break;
                }
                match empty.parent() {
                    Some(higher) => empty = higher,
                    None => break,
                }
            }
        }
    }
    if remove_root {
        fs::remove_dir(dir)?;
    }
    Ok(())
}

/// 删掉文件之后，把它上面因此变空的子目录逐级清掉，直到（不含）`root`。
fn prune_empty_dirs(file: &Path, root: &Path) {
    let Some(mut dir) = file.parent() else {
        return;
    };
    while dir.starts_with(root) && dir != root {
        if fs::remove_dir(dir).is_err() {
            // 不空、或者已经不在了：到此为止。
            return;
        }
        match dir.parent() {
            Some(parent) => dir = parent,
            None => return,
        }
    }
}

/// 解析出 `path` 的真实路径：先按路径段展开 `.` 与 `..`（已存在的父路径先做规范化，
/// 避免借不存在目录后的 `..` 绕过检查），再把最长的已存在祖先解析成文件系统的规范路径，
/// 并接回尚未存在的尾段。这样无论 `docs/../.dnx/x`、`不存在/../.dnx/x` 还是经符号链接指向
/// `.dnx/` 的目标，都无法绕过"目标不得位于 `.dnx/` 之内"的检查。
fn resolve_path(path: &Path) -> io::Result<PathBuf> {
    let mut normalized = if path.is_absolute() {
        PathBuf::new()
    } else {
        std::env::current_dir()?
    };
    for component in path.components() {
        match component {
            std::path::Component::Prefix(prefix) => normalized.push(prefix.as_os_str()),
            std::path::Component::RootDir => {
                normalized.push(std::path::Component::RootDir.as_os_str())
            }
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                if let Ok(resolved) = fs::canonicalize(&normalized) {
                    normalized = resolved;
                }
                normalized.pop();
            }
            std::path::Component::Normal(segment) => normalized.push(segment),
        }
    }

    let mut existing = normalized.as_path();
    let mut tail = Vec::new();
    loop {
        if let Ok(resolved) = fs::canonicalize(existing) {
            let mut out = resolved;
            for segment in tail.into_iter().rev() {
                out.push(segment);
            }
            return Ok(out);
        }
        let Some(name) = existing.file_name() else {
            return Ok(normalized);
        };
        tail.push(name.to_os_string());
        match existing.parent() {
            Some(parent) if !parent.as_os_str().is_empty() => existing = parent,
            _ => return Ok(normalized),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::Project;

    const BODY_V1: &str = "# 通知\n\n第一版正文。\n";
    const BODY_V2: &str = "# 通知\n\n第二版正文，改过了。\n";
    const META_V1: &str = "doc-id = \"notice-001\"\ntitle = \"第一版标题\"\n";
    const META_V2: &str =
        "doc-id = \"notice-001\"\ntitle = \"第二版标题\"\ndate = \"2026-12-29\"\n";

    fn read(path: &Path) -> Vec<u8> {
        fs::read(path).unwrap_or_else(|err| panic!("{} 应能读取：{err}", path.display()))
    }

    /// 把公文目录写成 v1 或 v2 的样子并提交。
    fn commit_version(project: &Project, dir: &Path, version: u8) -> ObjectId {
        let (body, meta, assets): (&str, &str, &[(&str, &[u8])]) = match version {
            1 => (
                BODY_V1,
                META_V1,
                &[("图1.png", b"png-1"), ("附/说明.txt", "说明一".as_bytes())],
            ),
            2 => (BODY_V2, META_V2, &[("图2.png", b"png-2")]),
            _ => panic!("没有这个版本"),
        };
        fs::write(dir.join(BODY_FILE), body).expect("正文应能写入");
        fs::write(dir.join(META_FILE), meta).expect("属性应能写入");
        fs::remove_dir_all(dir.join("资源")).ok();
        for (relative, bytes) in assets {
            project.write_asset(dir, relative, bytes);
        }
        project
            .repository
            .commit("notice-001", dir, &format!("v{version}"))
            .expect("应能提交")
            .id
    }

    fn setup() -> (Project, PathBuf, ObjectId, ObjectId) {
        let project = Project::new("checkout");
        let dir = project.write_doc("notice-001", "", "");
        let v1 = commit_version(&project, &dir, 1);
        let v2 = commit_version(&project, &dir, 2);
        (project, dir, v1, v2)
    }

    fn assert_is_v1(dir: &Path) {
        assert_eq!(read(&dir.join(BODY_FILE)), BODY_V1.as_bytes());
        assert_eq!(read(&dir.join(META_FILE)), META_V1.as_bytes());
        assert_eq!(read(&dir.join("资源/图1.png")), b"png-1");
        assert_eq!(read(&dir.join("资源/附/说明.txt")), "说明一".as_bytes());
        assert!(!dir.join("资源/图2.png").exists());
        assert!(
            fs::read_dir(dir.join("资源"))
                .expect("应能读取")
                .filter_map(|entry| entry.ok())
                .all(|entry| !entry.file_name().to_string_lossy().ends_with(".tmp")),
            "资源目录里不应留下临时文件"
        );
    }

    #[test]
    fn checkout_restores_the_whole_document_and_keeps_the_history() {
        let (project, dir, v1, v2) = setup();
        assert_eq!(read(&dir.join("资源/图2.png")), b"png-2");

        let report = project
            .repository
            .checkout("notice-001", v1, &dir, false)
            .expect("干净的工作区应能回滚");
        assert_eq!(
            report,
            CheckoutReport {
                written_assets: 2,
                removed_assets: 1,
            }
        );
        assert_is_v1(&dir);

        // ref 仍指向 v2：回滚不改历史。
        assert_eq!(
            project
                .repository
                .head("notice-001")
                .expect("应能查询")
                .map(|h| h.id),
            Some(v2)
        );
        assert!(
            project
                .repository
                .has_changes("notice-001", &dir)
                .expect("应能比对"),
            "回滚到旧版本后，工作区与最新提交不同"
        );

        // 回滚到最新版本：工作区与 ref 重新一致。
        let report = project
            .repository
            .checkout("notice-001", v2, &dir, true)
            .expect("应能回滚到最新版本");
        assert_eq!(report.removed_assets, 2, "v1 的两个资源被删掉");
        assert_eq!(read(&dir.join("资源/图2.png")), b"png-2");
        assert!(!dir.join("资源/附").exists(), "清空的子目录一并删除");
        assert!(dir.join("资源").is_dir(), "`资源/` 目录本身保留");
        assert!(
            !project
                .repository
                .has_changes("notice-001", &dir)
                .expect("应能比对")
        );
    }

    #[test]
    fn a_dirty_workspace_is_refused_unless_forced() {
        let (project, dir, v1, _v2) = setup();
        fs::write(dir.join(BODY_FILE), "作者还没提交的修改\n").expect("应能写入");
        fs::write(dir.join("资源/新图.png"), b"new").expect("应能写入");

        let err = project
            .repository
            .checkout("notice-001", v1, &dir, false)
            .expect_err("有未提交改动应被拒绝");
        assert_eq!(
            err,
            VcsError::DirtyWorkspace {
                doc_id: "notice-001".to_string()
            }
        );
        assert_eq!(
            read(&dir.join(BODY_FILE)),
            "作者还没提交的修改\n".as_bytes(),
            "正文原样保留"
        );
        assert_eq!(
            read(&dir.join(META_FILE)),
            META_V2.as_bytes(),
            "属性原样保留"
        );
        assert_eq!(
            read(&dir.join("资源/新图.png")),
            b"new",
            "未提交的资源原样保留"
        );

        let report = project
            .repository
            .checkout("notice-001", v1, &dir, true)
            .expect("强制回滚应成功");
        assert_eq!(report.removed_assets, 2, "图2 与未提交的新图都被清掉");
        assert_is_v1(&dir);
        assert!(!dir.join("资源/新图.png").exists());
    }

    #[test]
    fn a_damaged_workspace_is_refused_but_forcing_recovers_it() {
        let (project, dir, v1, _v2) = setup();
        fs::remove_file(dir.join(META_FILE)).expect("应能删除");

        // 不强制：属性缺失同样算"有问题"，报错且不写任何文件。
        let err = project
            .repository
            .checkout("notice-001", v1, &dir, false)
            .expect_err("属性缺失应被拒绝");
        assert!(
            matches!(err, VcsError::Io { action, .. } if action == "读取属性文件"),
            "{err}"
        );
        assert!(!dir.join(META_FILE).exists(), "拒绝时不补写文件");

        project
            .repository
            .checkout("notice-001", v1, &dir, true)
            .expect("强制回滚应能从误删属性的状态恢复");
        assert_is_v1(&dir);

        // 整个公文目录都没了：强制回滚把它建回来。
        fs::remove_dir_all(&dir).expect("应能删除");
        project
            .repository
            .checkout("notice-001", v1, &dir, true)
            .expect("强制回滚应能重建公文目录");
        assert_is_v1(&dir);
    }

    #[test]
    fn untracked_files_other_documents_and_the_project_file_are_untouched() {
        let (project, dir, v1, _v2) = setup();
        let other = project.write_doc("order-007", "命令\n", "");
        let other_head = project
            .repository
            .commit("order-007", &other, "命令")
            .expect("应能提交")
            .id;
        let project_file = project.scratch.path().join("project.toml");
        fs::write(&project_file, "name = \"测试项目\"\n").expect("应能写入");
        let note = dir.join("备注.txt");
        let docx = dir.join("成品.docx");
        let bak = dir.join("属性.toml.bak");
        fs::write(&note, "作者自己放的").expect("应能写入");
        fs::write(&docx, b"docx").expect("应能写入");
        fs::write(&bak, "上一次保存的留底").expect("应能写入");
        let other_before = read(&other.join(BODY_FILE));

        project
            .repository
            .checkout("notice-001", v1, &dir, false)
            .expect("应能回滚");

        assert_eq!(read(&note), "作者自己放的".as_bytes());
        assert_eq!(read(&docx), b"docx");
        assert_eq!(
            read(&bak),
            "上一次保存的留底".as_bytes(),
            "回滚不写也不删 .bak"
        );
        assert_eq!(
            read(&other.join(BODY_FILE)),
            other_before,
            "别的公文原封不动"
        );
        assert_eq!(read(&project_file), "name = \"测试项目\"\n".as_bytes());
        assert_eq!(
            project
                .repository
                .head("order-007")
                .expect("应能查询")
                .map(|h| h.id),
            Some(other_head),
        );
    }

    #[test]
    fn a_corrupt_or_missing_object_stops_the_checkout_before_anything_is_written() {
        let (project, dir, v1, _v2) = setup();
        let asset = ObjectId::hash(b"png-1");
        let object = project
            .scratch
            .path()
            .join(".dnx/objects/blob")
            .join(asset.prefix())
            .join(asset.rest());

        // 工作区先弄脏，才能看出"拒绝时一个字节都没动"。
        fs::write(dir.join(BODY_FILE), "脏\n").expect("应能写入");
        let mut bytes = read(&object);
        bytes[0] ^= 0x01;
        fs::write(&object, &bytes).expect("应能篡改");

        let err = project
            .repository
            .checkout("notice-001", v1, &dir, true)
            .expect_err("资源对象损坏应报错");
        assert!(
            matches!(err, VcsError::CorruptObject { kind: crate::ObjectKind::Blob, id, .. } if id == asset),
            "{err}"
        );
        assert_eq!(
            read(&dir.join(BODY_FILE)),
            "脏\n".as_bytes(),
            "正文没有被改写"
        );
        assert_eq!(
            read(&dir.join(META_FILE)),
            META_V2.as_bytes(),
            "属性没有被改写"
        );
        assert_eq!(
            read(&dir.join("资源/图2.png")),
            b"png-2",
            "多余的资源没有被删"
        );

        fs::remove_file(&object).expect("应能删除");
        let err = project
            .repository
            .checkout("notice-001", v1, &dir, true)
            .expect_err("资源对象缺失应报错");
        assert!(
            matches!(err, VcsError::ObjectNotFound { kind: crate::ObjectKind::Blob, id } if id == asset),
            "{err}"
        );
        assert_eq!(read(&dir.join(BODY_FILE)), "脏\n".as_bytes());

        // 对象修好之后回滚成功。
        project.repository.write_blob(b"png-1").expect("应能写入");
        project
            .repository
            .checkout("notice-001", v1, &dir, true)
            .expect("应能回滚");
        assert_is_v1(&dir);
    }

    #[test]
    fn a_commit_of_another_document_cannot_be_checked_out() {
        let (project, dir, _v1, _v2) = setup();
        let other = project.write_doc("order-007", "命令\n", "");
        let foreign = project
            .repository
            .commit("order-007", &other, "命令")
            .expect("应能提交")
            .id;
        let before = read(&dir.join(BODY_FILE));

        let err = project
            .repository
            .checkout("notice-001", foreign, &dir, true)
            .expect_err("别的公文的提交应被拒绝");
        assert_eq!(
            err,
            VcsError::ForeignCommit {
                doc_id: "notice-001".to_string(),
                commit_id: foreign,
            }
        );
        assert_eq!(read(&dir.join(BODY_FILE)), before);

        // 这份公文还没有任何提交：同样拒绝。
        let draft = project.write_doc("draft-000", "草稿\n", "");
        let err = project
            .repository
            .checkout("draft-000", _v1, &draft, true)
            .expect_err("没有历史时应被拒绝");
        assert!(
            matches!(err, VcsError::ForeignCommit { ref doc_id, .. } if doc_id == "draft-000"),
            "{err}"
        );
    }

    #[test]
    fn checkout_needs_the_write_lock_and_a_valid_doc_id() {
        let (project, dir, v1, _v2) = setup();
        let err = project
            .repository
            .checkout("a/b", v1, &dir, true)
            .expect_err("doc-id 不合法应被拒绝");
        assert!(
            matches!(err, VcsError::InvalidName { kind: "doc-id", .. }),
            "{err}"
        );

        fs::write(
            project.scratch.path().join(".dnx/lock"),
            "pid=1\ntimestamp=1\n",
        )
        .expect("应能放置锁文件");
        let err = project
            .repository
            .checkout("notice-001", v1, &dir, true)
            .expect_err("锁被占用应被拒绝");
        assert!(matches!(err, VcsError::Locked { .. }), "{err}");
        assert_eq!(read(&dir.join(BODY_FILE)), BODY_V2.as_bytes());
    }

    #[test]
    fn export_version_writes_a_copy_and_leaves_the_workspace_alone() {
        let (project, dir, v1, v2) = setup();
        let target = project.scratch.path().join("导出/v1");

        let report = project
            .repository
            .export_version(v1, &target)
            .expect("应能检出");
        assert_eq!(report, ExportReport { written_assets: 2 });
        assert_is_v1(&target);

        // 工作区与 ref 纹丝不动。
        assert_eq!(read(&dir.join(BODY_FILE)), BODY_V2.as_bytes());
        assert_eq!(read(&dir.join("资源/图2.png")), b"png-2");
        assert!(!dir.join("资源/图1.png").exists());
        assert_eq!(
            project
                .repository
                .head("notice-001")
                .expect("应能查询")
                .map(|h| h.id),
            Some(v2)
        );

        // 已存在的空目录也可以。
        let empty = project.scratch.path().join("空目录");
        fs::create_dir(&empty).expect("应能建目录");
        project
            .repository
            .export_version(v2, &empty)
            .expect("应能检出");
        assert_eq!(read(&empty.join(BODY_FILE)), BODY_V2.as_bytes());
        assert_eq!(read(&empty.join("资源/图2.png")), b"png-2");

        // 只读打开的版本库也能检出。
        let read_only = Repository::open(project.scratch.path()).expect("应能打开");
        read_only
            .export_version(v1, &project.scratch.path().join("只读/v1"))
            .expect("应能检出");
    }

    #[test]
    fn export_version_refuses_unsafe_or_occupied_targets() {
        let (project, _dir, v1, _v2) = setup();
        let root = project.scratch.path();
        let export = |target: &Path| project.repository.export_version(v1, target);

        let occupied = root.join("已有内容");
        fs::create_dir(&occupied).expect("应能建目录");
        fs::write(occupied.join("别动我.txt"), "x").expect("应能写入");
        let err = export(&occupied).expect_err("非空目录应被拒绝");
        assert!(
            matches!(err, VcsError::ExportTarget { ref path, ref reason } if path == &occupied && reason.contains("不是空")),
            "{err}"
        );
        assert_eq!(read(&occupied.join("别动我.txt")), b"x");

        let a_file = root.join("是个文件");
        fs::write(&a_file, "x").expect("应能写入");
        let err = export(&a_file).expect_err("目标是文件应被拒绝");
        assert!(
            matches!(err, VcsError::ExportTarget { ref reason, .. } if reason.contains("不是目录")),
            "{err}"
        );
        assert_eq!(read(&a_file), b"x");

        // `.dnx/` 之内：直接写、借 `..` 绕、藏在更深一层，都按真实路径拦住。
        let inside = root.join(".dnx/tmp/导出");
        let err = export(&inside).expect_err(".dnx 之内应被拒绝");
        assert!(
            matches!(err, VcsError::ExportTarget { ref path, ref reason } if path == &inside && reason.contains(".dnx")),
            "{err}"
        );
        let err = export(&root.join("docs/../.dnx/导出")).expect_err("`..` 穿越应被拒绝");
        assert!(matches!(err, VcsError::ExportTarget { .. }), "{err}");
        let err = export(&root.join("不存在的目录/../.dnx/导出"))
            .expect_err("借不存在目录加 `..` 穿越进 `.dnx/` 应被拒绝");
        assert!(matches!(err, VcsError::ExportTarget { .. }), "{err}");
        let err = export(&root.join(".dnx/不存在/../../.dnx/objects/导出"))
            .expect_err("多段 `..` 穿越进 `.dnx/` 应被拒绝");
        assert!(matches!(err, VcsError::ExportTarget { .. }), "{err}");
        let err = export(&root.join(".dnx")).expect_err(".dnx 本身应被拒绝");
        assert!(matches!(err, VcsError::ExportTarget { .. }), "{err}");
        assert!(!root.join(".dnx/导出").exists());
        assert!(!root.join(".dnx/tmp/导出").exists());
        assert!(!root.join(".dnx/objects/导出").exists());

        // `.dnx-别的东西` 不在 `.dnx/` 之内，是合法的目标。
        export(&root.join(".dnx-备份")).expect("名字相近但在外面，应能检出");
    }

    #[test]
    fn a_corrupt_object_stops_the_export_before_anything_is_written() {
        let (project, _dir, v1, _v2) = setup();
        let meta = ObjectId::hash(META_V1.as_bytes());
        let object = project
            .scratch
            .path()
            .join(".dnx/objects/blob")
            .join(meta.prefix())
            .join(meta.rest());
        let mut bytes = read(&object);
        bytes[0] ^= 0x01;
        fs::write(&object, &bytes).expect("应能篡改");

        let target = project.scratch.path().join("导出/v1");
        let err = project
            .repository
            .export_version(v1, &target)
            .expect_err("属性对象损坏应报错");
        assert!(
            matches!(err, VcsError::CorruptObject { kind: crate::ObjectKind::Blob, id, .. } if id == meta),
            "{err}"
        );
        assert!(!target.exists(), "目标目录没有被建出来");
    }

    #[test]
    fn checkout_rejects_a_symlink_in_resources_before_writing_anything() {
        let (project, dir, v1, _v2) = setup();
        let outside = project.scratch.path().join("外部目录");
        fs::create_dir(&outside).expect("应能建目录");
        fs::write(outside.join("别动.txt"), "外部内容").expect("应能写入");
        let link = dir.join("资源/链接");
        #[cfg(windows)]
        let created = std::process::Command::new("cmd")
            .args(["/c", "mklink", "/J"])
            .arg(&link)
            .arg(&outside)
            .output()
            .map(|output| output.status.success())
            .unwrap_or(false);
        #[cfg(not(windows))]
        let created = std::os::unix::fs::symlink(&outside, &link).is_ok();
        if !created {
            eprintln!("本机建不了链接，跳过");
            return;
        }

        let err = project
            .repository
            .checkout("notice-001", v1, &dir, true)
            .expect_err("资源目录里含符号链接应被拒绝");
        assert!(
            matches!(
                err,
                VcsError::InvalidName {
                    kind: "资源路径",
                    ..
                }
            ),
            "{err}"
        );
        // 拒绝发生在写回正文与属性之前，工作区一字节未动。
        assert_eq!(read(&dir.join(BODY_FILE)), BODY_V2.as_bytes());
        assert_eq!(read(&dir.join(META_FILE)), META_V2.as_bytes());
        assert_eq!(read(&outside.join("别动.txt")), "外部内容".as_bytes());
    }

    #[test]
    fn a_commit_after_a_checkout_continues_the_history() {
        let (project, dir, v1, v2) = setup();
        project
            .repository
            .checkout("notice-001", v1, &dir, false)
            .expect("应能回滚");

        let v3 = project
            .repository
            .commit("notice-001", &dir, "改回第一版")
            .expect("回滚后应能提交");
        assert_eq!(v3.commit.parent, Some(v2), "新提交接在 v2 之后");
        let v1_commit = project.repository.read_commit(v1).expect("应能读取");
        assert_eq!(v3.commit.blob, v1_commit.blob, "正文与 v1 相同");
        assert_eq!(v3.commit.meta, v1_commit.meta, "属性与 v1 相同");
        assert_eq!(v3.commit.assets, v1_commit.assets, "资源清单与 v1 相同");
        assert!(
            project
                .repository
                .diff(v1, v3.id)
                .expect("应能比较")
                .is_empty()
        );
        let log = project.repository.log("notice-001").expect("应能读取");
        assert_eq!(
            log.iter().map(|r| r.id).collect::<Vec<_>>(),
            [v3.id, v2, v1]
        );
    }
}
