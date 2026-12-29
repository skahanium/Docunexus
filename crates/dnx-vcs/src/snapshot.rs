//! 公文工作区的扫描：把 `正文.md`、`属性.toml` 与 `资源/` 读成一份待提交的快照。
//!
//! 只跟踪这三样（C-11）。`project.toml`、公文目录下的其他文件（`.bak`、导出的 docx）、
//! 以及原子写中断留下的临时文件，一律不进快照（C-12）。
//!
//! 读之前先核对 `属性.toml` 里的 `doc-id` 与被提交的公文一致，防止把 A 公文的内容记到
//! B 公文的历史里。`资源/` 下只收普通文件，遇到符号链接直接报错、不跟随
//! （[版本管理设计 §2.2]、[§4][版本管理设计 §4]）。
//!
//! [版本管理设计 §2.2]: ../../docs/长期/版本管理设计.md
//! [版本管理设计 §4]: ../../docs/长期/版本管理设计.md

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

#[cfg(test)]
use crate::commit::AssetEntry;
use crate::commit::Commit;
use crate::error::VcsError;
use crate::id::{ASSET_DIR_PREFIX, ObjectId, validate_asset_rel_path, validate_doc_id};

/// 正文文件名。
pub const BODY_FILE: &str = "正文.md";
/// 属性文件名。
pub const META_FILE: &str = "属性.toml";

/// 一份公文在工作区里的当前内容：提交的输入，也是"有没有改动"的比对依据。
///
/// 扫描时一次性算好正文、属性与每个资源的 BLAKE3 对象 ID，避免 `has_changes` / `commit`
/// 在比对与写对象时把大文件重复哈希。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Snapshot {
    /// `正文.md` 的原始字节。
    pub body: Vec<u8>,
    /// `正文.md` 的对象 ID。
    pub body_id: ObjectId,
    /// `属性.toml` 的原始字节。
    pub meta: Vec<u8>,
    /// `属性.toml` 的对象 ID。
    pub meta_id: ObjectId,
    /// `资源/` 下的全部普通文件，按路径的 UTF-8 字节序升序。
    pub assets: Vec<ScannedAsset>,
}

/// 快照里的一个资源文件。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ScannedAsset {
    /// 相对公文目录的路径，以 `资源/` 开头。
    pub path: String,
    /// 文件的原始字节。
    pub bytes: Vec<u8>,
    /// 文件的对象 ID。
    pub id: ObjectId,
}

impl Snapshot {
    /// 与一个提交逐项比对：正文、属性、资源清单（路径与内容哈希）全部相同即为"没有改动"。
    pub fn matches(&self, commit: &Commit) -> bool {
        self.body_id == commit.blob
            && self.meta_id == commit.meta
            && self.assets.len() == commit.assets.len()
            && self
                .assets
                .iter()
                .zip(&commit.assets)
                .all(|(scanned, entry)| scanned.path == entry.path && scanned.id == entry.blob)
    }

    /// 资源清单（路径与内容哈希），与提交对象里的写法一致。
    #[cfg(test)]
    pub fn asset_entries(&self) -> Vec<AssetEntry> {
        self.assets
            .iter()
            .map(|asset| AssetEntry {
                path: asset.path.clone(),
                blob: asset.id,
            })
            .collect()
    }
}

/// 扫描公文目录 `doc_dir`，确认它属于 `doc_id` 这份公文，返回当前内容的快照。
///
/// 纯读取：不写任何对象、不加锁。`正文.md` 或 `属性.toml` 缺失、属性不合法或 `doc-id`
/// 对不上、`资源/` 里有符号链接时返回错误。
pub(crate) fn scan_workspace(doc_id: &str, doc_dir: &Path) -> Result<Snapshot, VcsError> {
    validate_doc_id(doc_id)?;

    let meta_path = doc_dir.join(META_FILE);
    let meta = fs::read(&meta_path).map_err(|err| VcsError::io(&meta_path, "读取属性文件", err))?;
    check_attributes(doc_id, &meta_path, &meta)?;

    let body_path = doc_dir.join(BODY_FILE);
    let body = fs::read(&body_path).map_err(|err| VcsError::io(&body_path, "读取正文", err))?;

    let mut assets = Vec::new();
    if let Some(dir) = resource_dir(doc_dir)? {
        collect_assets(&dir, ASSET_DIR_PREFIX, &mut assets)?;
    }
    assets.sort_by(|a, b| a.path.as_bytes().cmp(b.path.as_bytes()));

    let body_id = ObjectId::hash(&body);
    let meta_id = ObjectId::hash(&meta);
    Ok(Snapshot {
        body,
        body_id,
        meta,
        meta_id,
        assets,
    })
}

/// `属性.toml` 必须是合法 TOML，且其中的 `doc-id` 就是 `doc_id`。
fn check_attributes(doc_id: &str, path: &Path, bytes: &[u8]) -> Result<(), VcsError> {
    let invalid = |reason: String| VcsError::InvalidAttributes {
        path: path.to_path_buf(),
        reason,
    };

    // 原样解析：`toml` 自己会跳过开头的 UTF-8 BOM，与 `dnx-doc` 读属性的行为一致。
    let text = std::str::from_utf8(bytes).map_err(|_| invalid("不是合法的 UTF-8".to_string()))?;
    let table: toml::Table = text
        .parse()
        .map_err(|err| invalid(format!("不是合法的 TOML（{err}）")))?;

    let Some(value) = table.get("doc-id") else {
        return Err(invalid("缺少 `doc-id`".to_string()));
    };
    let Some(found) = value.as_str() else {
        return Err(invalid("`doc-id` 不是字符串".to_string()));
    };
    if found.is_empty() {
        return Err(invalid("`doc-id` 是空串".to_string()));
    }
    validate_doc_id(found).map_err(|err| invalid(format!("`doc-id` 不合法（{err}）")))?;
    if found != doc_id {
        return Err(invalid(format!(
            "`doc-id` 是「{found}」，与被提交的公文「{doc_id}」不一致"
        )));
    }
    Ok(())
}

/// 公文目录下的 `资源/` 目录。它不存在时视为没有资源；存在但不是目录时报错。
fn resource_dir(doc_dir: &Path) -> Result<Option<PathBuf>, VcsError> {
    let asset_dir = doc_dir.join(ASSET_DIR_PREFIX.trim_end_matches('/'));
    match fs::symlink_metadata(&asset_dir) {
        // symlink_metadata：`资源` 本身是符号链接时同样拒绝，不去看它指向哪里。
        Ok(meta) if meta.is_dir() => Ok(Some(asset_dir)),
        Ok(_) => Err(VcsError::Io {
            path: asset_dir,
            action: "扫描资源目录",
            reason: format!("「{}」不是普通目录", ASSET_DIR_PREFIX.trim_end_matches('/')),
        }),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(VcsError::io(&asset_dir, "扫描资源目录", err)),
    }
}

/// `资源/` 下的全部普通文件：相对路径（以 `资源/` 开头）与实际路径，按相对路径的
/// UTF-8 字节序升序。遇到符号链接报错，不跟随。
pub(crate) fn list_asset_files(doc_dir: &Path) -> Result<Vec<(String, PathBuf)>, VcsError> {
    let mut files = Vec::new();
    if let Some(dir) = resource_dir(doc_dir)? {
        walk_assets(&dir, ASSET_DIR_PREFIX, &mut |path, relative| {
            files.push((relative, path.to_path_buf()));
            Ok(())
        })?;
    }
    files.sort_by(|a, b| a.0.as_bytes().cmp(b.0.as_bytes()));
    Ok(files)
}

/// 递归收集 `dir` 下的普通文件；`prefix` 是 `dir` 对应的相对路径（以 `/` 结尾）。
fn collect_assets(dir: &Path, prefix: &str, out: &mut Vec<ScannedAsset>) -> Result<(), VcsError> {
    walk_assets(dir, prefix, &mut |path, relative| {
        let bytes = fs::read(path).map_err(|err| VcsError::io(path, "读取资源文件", err))?;
        let id = ObjectId::hash(&bytes);
        out.push(ScannedAsset {
            path: relative,
            bytes,
            id,
        });
        Ok(())
    })
}

/// 遍历 `dir` 下的普通文件，对每个文件调用 `visit(实际路径, 相对路径)`。
///
/// 只走普通文件：符号链接报错、不跟随（以免越出公文目录或陷入循环）；原子写中断留下的
/// 临时文件不是作者放的文件，跳过。`资源/` 下的文件名必须是合法的相对路径。
fn walk_assets(
    dir: &Path,
    prefix: &str,
    visit: &mut impl FnMut(&Path, String) -> Result<(), VcsError>,
) -> Result<(), VcsError> {
    let entries = fs::read_dir(dir).map_err(|err| VcsError::io(dir, "扫描资源目录", err))?;
    for entry in entries {
        let entry = entry.map_err(|err| VcsError::io(dir, "扫描资源目录", err))?;
        let file_type = entry
            .file_type()
            .map_err(|err| VcsError::io(dir, "扫描资源目录", err))?;
        let path = entry.path();
        let file_name = entry.file_name();
        let Some(name) = file_name.to_str() else {
            return Err(VcsError::InvalidName {
                kind: "资源路径",
                value: prefix.to_string(),
                reason: "含不是合法 UTF-8 的文件名",
            });
        };

        // 原子写中断留下的临时文件不是作者放的文件，跳过。
        if is_atomic_temp_file(name) {
            continue;
        }

        let relative = format!("{prefix}{name}");
        let invalid = |reason: &'static str| VcsError::InvalidName {
            kind: "资源路径",
            value: relative.clone(),
            reason,
        };
        if file_type.is_symlink() {
            return Err(invalid(
                "是符号链接（不跟随符号链接，以免越出公文目录或陷入循环）",
            ));
        }
        if file_type.is_dir() {
            walk_assets(&path, &format!("{relative}/"), visit)?;
            continue;
        }
        if !file_type.is_file() {
            return Err(invalid("不是普通文件"));
        }
        validate_asset_rel_path(&relative)?;
        visit(&path, relative)?;
    }
    Ok(())
}

/// 是不是 [`crate::write_file_atomically`] 留下的临时文件 `.<文件名>.<pid>-<seq>.tmp`。
fn is_atomic_temp_file(name: &str) -> bool {
    let Some(stem) = name.strip_suffix(".tmp") else {
        return false;
    };
    if !name.starts_with('.') {
        return false;
    }
    let Some((_, suffix)) = stem.rsplit_once('.') else {
        return false;
    };
    match suffix.split_once('-') {
        Some((pid, sequence)) => {
            !pid.is_empty()
                && !sequence.is_empty()
                && pid.bytes().all(|b| b.is_ascii_digit())
                && sequence.bytes().all(|b| b.is_ascii_digit())
        }
        None => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::Project;

    #[test]
    fn scanning_reads_the_three_tracked_parts_in_a_stable_order() {
        let project = Project::new("scan-order");
        let dir = project.write_doc(
            "notice-001",
            "# 关于开展年度检查的通知\n\n各单位：\n",
            "signature = \"某单位\"\n",
        );
        project.write_asset(&dir, "图/乙.png", b"\x89PNG-1");
        project.write_asset(&dir, "图/甲.png", b"\x89PNG-2");
        project.write_asset(&dir, "附图 1=终稿.png", b"\x89PNG-3");
        // 空目录不进清单；未跟踪文件与原子写的临时文件也不进。
        fs::create_dir_all(dir.join("资源/空目录")).expect("应能建目录");
        fs::write(dir.join("草稿.tmp"), b"x").expect("应能写入");
        fs::write(dir.join("资源/.图 1.png.123-4.tmp"), b"half").expect("应能写入");
        fs::write(dir.join("资源/作者自己的.tmp"), b"kept").expect("应能写入");

        let snapshot = scan_workspace("notice-001", &dir).expect("应能扫描");

        let paths: Vec<&str> = snapshot.assets.iter().map(|a| a.path.as_str()).collect();
        assert_eq!(
            paths,
            [
                "资源/作者自己的.tmp",
                "资源/图/乙.png",
                "资源/图/甲.png",
                "资源/附图 1=终稿.png"
            ],
            "按路径的 UTF-8 字节序升序"
        );
        assert_eq!(snapshot.assets[0].bytes, b"kept");
        assert_eq!(
            snapshot.body,
            "# 关于开展年度检查的通知\n\n各单位：\n".as_bytes()
        );
        assert_eq!(
            snapshot.meta,
            "doc-id = \"notice-001\"\ntitle = \"标题\"\nsignature = \"某单位\"\n".as_bytes()
        );
    }

    #[test]
    fn a_missing_body_or_attributes_file_is_an_error() {
        let project = Project::new("scan-missing");
        let dir = project.write_doc("notice-001", "正文", "");

        fs::remove_file(dir.join(BODY_FILE)).expect("应能删除");
        let err = scan_workspace("notice-001", &dir).expect_err("缺正文应报错");
        assert!(
            matches!(
                &err,
                VcsError::Io {
                    action: "读取正文",
                    ..
                }
            ),
            "{err}"
        );
        assert!(err.to_string().contains(BODY_FILE), "{err}");

        project.write_doc("notice-001", "正文", "");
        fs::remove_file(dir.join(META_FILE)).expect("应能删除");
        let err = scan_workspace("notice-001", &dir).expect_err("缺属性应报错");
        assert!(
            matches!(
                &err,
                VcsError::Io {
                    action: "读取属性文件",
                    ..
                }
            ),
            "{err}"
        );
    }

    #[test]
    fn attributes_must_name_the_document_being_committed() {
        let project = Project::new("scan-attributes");
        let dir = project.write_doc("notice-001", "正文", "");

        // 属于另一份公文：拒绝。
        let err = scan_workspace("notice-002", &dir).expect_err("doc-id 对不上应报错");
        let VcsError::InvalidAttributes { path, reason } = &err else {
            panic!("应为 InvalidAttributes，实际是 {err:?}");
        };
        assert!(path.ends_with(META_FILE), "{}", path.display());
        assert!(reason.contains("不一致"), "{err}");

        for (content, expected) in [
            ("不是 toml =\n", "TOML"),
            ("title = \"标题\"\n", "缺少 `doc-id`"),
            ("doc-id = 1\ntitle = \"标题\"\n", "不是字符串"),
            ("doc-id = \"\"\ntitle = \"标题\"\n", "空串"),
            ("doc-id = \"bad/id\"\ntitle = \"标题\"\n", "不合法"),
        ] {
            fs::write(dir.join(META_FILE), content).expect("应能写入");
            let err =
                scan_workspace("notice-001", &dir).expect_err(&format!("{content:?} 应被拒绝"));
            let VcsError::InvalidAttributes { reason, .. } = &err else {
                panic!("应为 InvalidAttributes，实际是 {err:?}");
            };
            assert!(reason.contains(expected), "{content:?} → {err}");
        }
    }

    #[test]
    fn attributes_with_a_utf8_bom_are_accepted_and_kept_verbatim() {
        let project = Project::new("scan-bom");
        let dir = project.write_doc("notice-001", "正文", "");
        let with_bom = "\u{FEFF}doc-id = \"notice-001\"\ntitle = \"标题\"\n".to_string();
        fs::write(dir.join(META_FILE), with_bom.as_bytes()).expect("应能写入");

        let snapshot = scan_workspace("notice-001", &dir).expect("带 BOM 的属性应能解析");
        assert_eq!(
            snapshot.meta,
            with_bom.as_bytes(),
            "快照保留原始字节，不剥 BOM"
        );
    }

    #[test]
    fn an_invalid_doc_id_is_rejected_before_anything_is_read() {
        let project = Project::new("scan-bad-id");
        for doc_id in ["", "../x", "a/b"] {
            let err =
                scan_workspace(doc_id, project.scratch.path()).expect_err("非法 doc-id 应被拒绝");
            assert!(
                matches!(err, VcsError::InvalidName { kind: "doc-id", .. }),
                "{err}"
            );
        }
    }

    #[test]
    fn a_resource_entry_that_is_not_a_directory_is_rejected() {
        let project = Project::new("scan-asset-file");
        let dir = project.write_doc("notice-001", "正文", "");
        fs::write(dir.join("资源"), b"").expect("应能写入");

        let err = scan_workspace("notice-001", &dir).expect_err("`资源` 是文件应报错");
        assert!(
            matches!(
                err,
                VcsError::Io {
                    action: "扫描资源目录",
                    ..
                }
            ),
            "{err}"
        );
    }

    #[test]
    fn without_a_resource_directory_the_asset_list_is_empty() {
        let project = Project::new("scan-no-assets");
        let dir = project.write_doc("notice-001", "正文", "");
        let snapshot = scan_workspace("notice-001", &dir).expect("没有资源目录是正常的");
        assert!(snapshot.assets.is_empty());
    }

    /// 在 `资源/` 下造一个指向外部目录的链接。Windows 上用目录联接（junction）——
    /// 它不需要管理员权限或开发者模式，而对扫描代码来说和符号链接是同一种东西。
    /// 造不出来时返回 `false`。
    fn link_into_resources(target: &Path, link: &Path) -> bool {
        #[cfg(windows)]
        let created = {
            let output = std::process::Command::new("cmd")
                .args(["/c", "mklink", "/J"])
                .arg(link)
                .arg(target)
                .output();
            match output {
                Ok(output) if output.status.success() => true,
                Ok(output) => {
                    eprintln!(
                        "无法创建目录联接：{}",
                        String::from_utf8_lossy(&output.stderr).trim()
                    );
                    false
                }
                Err(err) => {
                    eprintln!("无法运行 cmd：{err}");
                    false
                }
            }
        };
        #[cfg(not(windows))]
        let created = std::os::unix::fs::symlink(target, link).is_ok();
        created
    }

    #[test]
    fn a_link_inside_resources_is_rejected_instead_of_followed() {
        let project = Project::new("scan-link");
        let dir = project.write_doc("notice-001", "正文", "");
        let assets = dir.join("资源");
        fs::create_dir_all(&assets).expect("应能建目录");
        let outside = project.scratch.path().join("公文目录之外");
        fs::create_dir_all(&outside).expect("应能建目录");
        fs::write(outside.join("不该被收进来的.txt"), "外部内容").expect("应能写入");
        let link = assets.join("链接目录");

        assert!(
            link_into_resources(&outside, &link),
            "测试环境里造不出链接，无法验证这条路径"
        );

        let err = scan_workspace("notice-001", &dir).expect_err("链接应被拒绝");
        assert!(
            matches!(
                &err,
                VcsError::InvalidName { kind: "资源路径", value, reason }
                    if value == "资源/链接目录" && reason.contains("符号链接")
            ),
            "{err}"
        );
    }

    #[test]
    fn a_snapshot_matches_only_an_identical_commit() {
        let project = Project::new("snapshot-match");
        let dir = project.write_doc("notice-001", "正文一", "");
        project.write_asset(&dir, "图.png", b"png");
        let snapshot = scan_workspace("notice-001", &dir).expect("应能扫描");
        let commit = Commit {
            version: 1,
            blob: ObjectId::hash("正文一".as_bytes()),
            meta: ObjectId::hash(&snapshot.meta),
            assets: snapshot.asset_entries(),
            parent: None,
            timestamp: 0,
            message: "说明与时间不参与比对".to_string(),
        };
        assert!(snapshot.matches(&commit));

        let mut other = commit.clone();
        other.blob = ObjectId::hash("正文二".as_bytes());
        assert!(!snapshot.matches(&other), "正文不同");
        other.blob = commit.blob;
        other.assets.clear();
        assert!(!snapshot.matches(&other), "资源清单不同");
        other.assets = commit.assets.clone();
        other.assets[0].blob = ObjectId::hash("另一张图".as_bytes());
        assert!(!snapshot.matches(&other), "资源内容不同");
    }

    #[test]
    fn temp_file_names_are_told_apart_from_the_authors_files() {
        // 真实生成的原子写临时文件名必须能被识别为临时文件，不会被当成作者的资源提交。
        let generated =
            crate::store::atomic_temp_path(Path::new("资源/图 1.png")).expect("应能生成临时路径");
        let generated_name = generated
            .file_name()
            .and_then(|name| name.to_str())
            .expect("临时文件名应为 UTF-8");
        assert!(
            generated_name.starts_with(".图 1.png."),
            "临时文件应以 `.` 开头：{generated_name}"
        );
        assert!(
            is_atomic_temp_file(generated_name),
            "write_file_atomically 生成的临时文件名必须被跳过：{generated_name}"
        );

        for name in [".正文.md.123-4.tmp", ".图 1.png.0-0.tmp"] {
            assert!(is_atomic_temp_file(name), "{name}");
        }
        for name in [
            "作者自己的.tmp",
            "图.png",
            ".隐藏文件",
            ".x.abc-1.tmp",
            ".x.123.tmp",
            ".x.123-.tmp",
        ] {
            assert!(!is_atomic_temp_file(name), "{name}");
        }
    }
}
