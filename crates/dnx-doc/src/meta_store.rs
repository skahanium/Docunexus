//! 属性的安全保存、留底与备份恢复（C-15、C-65；[ADR-0003]）。
//!
//! 两件事：
//!
//! - **保存**：`project.toml` 与 `属性.toml` 写盘前，原文件若已存在，先把它的原始字节留底成
//!   同名 `.bak`，再原子替换。只有两种写入会留底：用户编辑后的保存、从备份恢复；历史版本
//!   回滚由 `dnx-vcs` 直接还原，不留底。
//! - **备份**：把项目属性与全部公文的属性导出成一份明文 TOML，需要时整体校验后恢复。
//!   只动属性文件，不碰 `正文.md`、`资源/` 与 `.dnx/`。
//!
//! 两处都保留"键缺失"与"显式空串"的区别（C-16）：`None` 不写这个键，`Some("")` 写出
//! `key = ""`。序列化一律走 `toml::Table`，不手拼文本。
//!
//! [ADR-0003]: ../../docs/长期/ADR/0003-属性存TOML而非数据库.md

use std::path::Path;
use std::time::UNIX_EPOCH;

use toml::{Table, Value};

use crate::atomic::write_atomically;
use crate::error::DocError;
use crate::meta::{DOC_KEYS, PROJECT_KEYS, check_keys, doc_id_problem, parse_table, required};

/// 备份文件格式版本。
pub const BACKUP_FORMAT_VERSION: i64 = 1;

/// 备份文件允许出现的顶层键。
const BACKUP_KEYS: &[&str] = &["format_version", "exported_at", "project", "docs"];

/// 项目级 `project.toml` 的内容。`None` 表示不写这个键，`Some("")` 表示显式写出空串。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ProjectMeta {
    /// 项目名（不进 `Meta`）。
    pub name: Option<String>,
    /// 默认标题。
    pub title: Option<String>,
    /// 默认署名。
    pub signature: Option<String>,
    /// 默认成文日期。
    pub date: Option<String>,
}

/// 文档级 `属性.toml` 的内容。`doc_id` 必填；其余字段 `None` 表示不写这个键（回落项目级），
/// `Some("")` 表示显式写出空串（不回落）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DocMeta {
    /// 公文的稳定 ID，也是公文目录名。
    pub doc_id: String,
    /// 标题。
    pub title: Option<String>,
    /// 署名。
    pub signature: Option<String>,
    /// 成文日期。
    pub date: Option<String>,
}

/// 一次导出的结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BackupSummary {
    /// 备份里包含的公文数。
    pub documents: usize,
}

/// 一次恢复的结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RestoreSummary {
    /// 恢复了属性的公文数。
    pub restored_documents: usize,
}

fn write_failed(path: &Path, err: std::io::Error) -> DocError {
    DocError::WriteFailed {
        path: path.to_path_buf(),
        reason: err.to_string(),
    }
}

/// 把一张表写成人能读的 TOML：固定键序，值一律是字符串。
fn render(table: &Table) -> String {
    toml::to_string_pretty(&Value::Table(table.clone())).expect("字符串值的表一定能序列化")
}

/// 先留底、后原子写。`path` 已存在时把它的原始字节写进同名 `.bak`。
fn save_with_backup(path: &Path, text: &str) -> Result<(), DocError> {
    if path.exists() {
        let old = std::fs::read(path).map_err(|err| DocError::Unreadable {
            path: path.to_path_buf(),
            reason: format!("保存前无法读出原文件用来留底（{err}）"),
        })?;
        let mut bak_name = path.file_name().unwrap_or_default().to_os_string();
        bak_name.push(".bak");
        let bak = path.with_file_name(bak_name);
        write_atomically(&bak, &old).map_err(|err| write_failed(&bak, err))?;
    }
    write_atomically(path, text.as_bytes()).map_err(|err| write_failed(path, err))
}

fn string_table(entries: &[(&str, &Option<String>)]) -> Table {
    let mut table = Table::new();
    for (key, value) in entries {
        if let Some(text) = value {
            table.insert(key.to_string(), Value::String(text.clone()));
        }
    }
    table
}

/// 保存项目级 `project.toml`。原文件已存在时先留底为 `project.toml.bak`。
pub fn save_project_meta(path: &Path, meta: &ProjectMeta) -> Result<(), DocError> {
    let table = string_table(&[
        ("name", &meta.name),
        ("title", &meta.title),
        ("signature", &meta.signature),
        ("date", &meta.date),
    ]);
    save_with_backup(path, &render(&table))
}

/// 只读项目级 `project.toml` 并解析成 [`ProjectMeta`]（`load_meta` 必须同时给两份文件，
/// 界面“打开项目 / 列举项目”只需要读项目级时使用）。
///
/// 规则与 `load_meta` 的项目级部分完全一致：文件读不出 / 不是合法 TOML / 值不是字符串 /
/// 白名单外的键都报错；`doc-id` 出现在项目级报 [`DocError::DocIdInProject`]。
/// **缺键为 `None`、显式空串保留为 `Some("")`**（与 [`save_project_meta`] 对应，不混同）。
pub fn load_project_meta(path: &Path) -> Result<ProjectMeta, DocError> {
    let text = std::fs::read_to_string(path).map_err(|err| DocError::Unreadable {
        path: path.to_path_buf(),
        reason: err.to_string(),
    })?;
    let table = parse_table(path, &text)?;
    if table.contains_key("doc-id") {
        return Err(DocError::DocIdInProject {
            path: path.to_path_buf(),
        });
    }
    check_keys(path, &table, PROJECT_KEYS)?;
    let get = |key: &str| {
        table
            .get(key)
            .and_then(Value::as_str)
            .map(str::to_string)
    };
    Ok(ProjectMeta {
        name: get("name"),
        title: get("title"),
        signature: get("signature"),
        date: get("date"),
    })
}

/// 只读文档级 `属性.toml` 并解析成 [`DocMeta`]（S4.5 §3.1，属性抽屉用）。
///
/// 规则与 `load_meta` 的文档级部分一致：文件读不出 / 不是合法 TOML / 值不是字符串 /
/// 白名单外的键 / `doc-id` 缺失、为空或不合法都报错。与 `load_meta` 的区别是**不做合并、
/// 也不要求 `title` 存在或非空**：界面要区分"键缺失"（`None`，回落项目级）与"显式空串"
/// （`Some("")`，不回落），而合并后的 `Meta` 无法反推两者；标题为空是作者编辑中的合法草稿，
/// 导出校验时才拒绝。
pub fn load_doc_meta(path: &Path) -> Result<DocMeta, DocError> {
    let text = std::fs::read_to_string(path).map_err(|err| DocError::Unreadable {
        path: path.to_path_buf(),
        reason: err.to_string(),
    })?;
    let table = parse_table(path, &text)?;
    check_keys(path, &table, DOC_KEYS)?;
    let doc_id = required(path, &table, "doc-id")?;
    if let Some(reason) = doc_id_problem(&doc_id) {
        return Err(DocError::InvalidDocId {
            path: path.to_path_buf(),
            doc_id,
            reason,
        });
    }
    let get = |key: &str| {
        table
            .get(key)
            .and_then(Value::as_str)
            .map(str::to_string)
    };
    Ok(DocMeta {
        doc_id,
        title: get("title"),
        signature: get("signature"),
        date: get("date"),
    })
}

/// 保存文档级 `属性.toml`。原文件已存在时先留底为 `属性.toml.bak`。
///
/// `doc_id` 为空或不能当目录名用时拒绝，既不写目标文件也不写 `.bak`。
pub fn save_doc_meta(path: &Path, meta: &DocMeta) -> Result<(), DocError> {
    if meta.doc_id.is_empty() {
        return Err(DocError::Missing {
            path: path.to_path_buf(),
            key: "doc-id".to_string(),
        });
    }
    if let Some(reason) = doc_id_problem(&meta.doc_id) {
        return Err(DocError::InvalidDocId {
            path: path.to_path_buf(),
            doc_id: meta.doc_id.clone(),
            reason,
        });
    }
    let table = string_table(&[
        ("doc-id", &Some(meta.doc_id.clone())),
        ("title", &meta.title),
        ("signature", &meta.signature),
        ("date", &meta.date),
    ]);
    save_with_backup(path, &render(&table))
}

/// 把 `project_root` 下的项目属性与全部公文属性导出到 `backup_path`。
///
/// 任何一份属性不合法（键越界、类型不对、`doc-id` 与目录名不一致）都整份不导出。
/// `docs/` 不存在视为没有公文。`exported_at` 取当前 Unix 秒。
pub fn export_meta_backup(
    project_root: &Path,
    backup_path: &Path,
) -> Result<BackupSummary, DocError> {
    let project_path = project_root.join("project.toml");
    let project_text =
        std::fs::read_to_string(&project_path).map_err(|err| DocError::Unreadable {
            path: project_path.clone(),
            reason: err.to_string(),
        })?;
    let project = parse_table(&project_path, &project_text)?;
    check_keys(&project_path, &project, PROJECT_KEYS)?;

    let mut docs = Table::new();
    let docs_dir = project_root.join("docs");
    match std::fs::read_dir(&docs_dir) {
        Ok(entries) => {
            for entry in entries {
                let entry = entry.map_err(|err| DocError::Unreadable {
                    path: docs_dir.clone(),
                    reason: err.to_string(),
                })?;
                let doc_dir = entry.path();
                if !entry
                    .file_type()
                    .map_err(|err| DocError::Unreadable {
                        path: doc_dir.clone(),
                        reason: err.to_string(),
                    })?
                    .is_dir()
                {
                    return Err(DocError::Backup {
                        path: doc_dir.clone(),
                        reason: "`docs/` 下有不是目录的条目".to_string(),
                    });
                }
                let meta_path = doc_dir.join("属性.toml");
                let meta_text =
                    std::fs::read_to_string(&meta_path).map_err(|err| DocError::Unreadable {
                        path: meta_path.clone(),
                        reason: err.to_string(),
                    })?;
                let meta = parse_table(&meta_path, &meta_text)?;
                check_keys(&meta_path, &meta, DOC_KEYS)?;
                let dir_name = entry.file_name().to_string_lossy().into_owned();
                let doc_id = required(&meta_path, &meta, "doc-id")?;
                if let Some(reason) = doc_id_problem(&doc_id) {
                    return Err(DocError::InvalidDocId {
                        path: meta_path.clone(),
                        doc_id,
                        reason,
                    });
                }
                if doc_id != dir_name {
                    return Err(DocError::InvalidDocId {
                        path: meta_path.clone(),
                        doc_id,
                        reason: "与所在的目录名不一致",
                    });
                }
                docs.insert(doc_id, Value::Table(meta));
            }
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
        Err(err) => {
            return Err(DocError::Unreadable {
                path: docs_dir,
                reason: err.to_string(),
            });
        }
    }

    let mut backup = Table::new();
    backup.insert(
        "format_version".to_string(),
        Value::Integer(BACKUP_FORMAT_VERSION),
    );
    let exported_at = std::time::SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs() as i64)
        .unwrap_or(0);
    backup.insert("exported_at".to_string(), Value::Integer(exported_at));
    backup.insert("project".to_string(), Value::Table(project));
    backup.insert("docs".to_string(), Value::Table(docs));

    let summary = BackupSummary {
        documents: backup["docs"].as_table().map_or(0, Table::len),
    };
    write_atomically(backup_path, render(&backup).as_bytes())
        .map_err(|err| write_failed(backup_path, err))?;
    Ok(summary)
}

/// 从 `backup_path` 恢复 `project_root` 下的项目属性与公文属性。
///
/// 先把备份文件整体解析并校验（版本号、键白名单、类型、`doc-id` 合法且与表名一致），
/// 任一处不合法就报错、一个字节都不写。校验通过后逐个文件按"留底 `.bak` + 原子替换"写回；
/// 备份里有而工作区还没有的公文会建出目录。只写属性文件，不碰 `正文.md`、`资源/` 与 `.dnx/`。
pub fn restore_meta_backup(
    project_root: &Path,
    backup_path: &Path,
) -> Result<RestoreSummary, DocError> {
    let text = std::fs::read_to_string(backup_path).map_err(|err| DocError::Unreadable {
        path: backup_path.to_path_buf(),
        reason: err.to_string(),
    })?;
    let backup = parse_table(backup_path, &text)?;
    let invalid = |reason: String| DocError::Backup {
        path: backup_path.to_path_buf(),
        reason,
    };
    for key in backup.keys() {
        if !BACKUP_KEYS.contains(&key.as_str()) {
            return Err(invalid(format!("不认识的顶层键 `{key}`")));
        }
    }
    match backup.get("format_version") {
        Some(Value::Integer(version)) if *version == BACKUP_FORMAT_VERSION => {}
        Some(Value::Integer(version)) => {
            return Err(invalid(format!(
                "格式版本是 {version}，只认 {BACKUP_FORMAT_VERSION}"
            )));
        }
        _ => return Err(invalid("缺少 `format_version` 或它不是整数".to_string())),
    }
    if let Some(value) = backup.get("exported_at") {
        if value.as_integer().is_none() {
            return Err(invalid("`exported_at` 不是整数".to_string()));
        }
    }
    let Some(project) = backup.get("project").and_then(Value::as_table) else {
        return Err(invalid("缺少 `[project]` 表".to_string()));
    };
    for key in project.keys() {
        if !PROJECT_KEYS.contains(&key.as_str()) || project[key].as_str().is_none() {
            return Err(invalid(format!(
                "`[project]` 里的 `{key}` 不在白名单内或不是字符串"
            )));
        }
    }
    let project_meta = ProjectMeta {
        name: project
            .get("name")
            .and_then(Value::as_str)
            .map(str::to_string),
        title: project
            .get("title")
            .and_then(Value::as_str)
            .map(str::to_string),
        signature: project
            .get("signature")
            .and_then(Value::as_str)
            .map(str::to_string),
        date: project
            .get("date")
            .and_then(Value::as_str)
            .map(str::to_string),
    };
    let Some(docs) = backup.get("docs").and_then(Value::as_table) else {
        return Err(invalid("缺少 `[docs]` 表".to_string()));
    };
    let mut documents = Vec::new();
    for (key, value) in docs {
        let Some(meta) = value.as_table() else {
            return Err(invalid(format!("`[docs.{key}]` 不是表")));
        };
        if let Some(reason) = doc_id_problem(key) {
            return Err(invalid(format!(
                "`[docs.{key}]` 的 doc-id 不合法：{reason}"
            )));
        }
        for name in meta.keys() {
            if !DOC_KEYS.contains(&name.as_str()) || meta[name].as_str().is_none() {
                return Err(invalid(format!(
                    "`[docs.{key}]` 里的 `{name}` 不在白名单内或不是字符串"
                )));
            }
        }
        let doc_id = match meta.get("doc-id").and_then(Value::as_str) {
            Some("") | None => {
                return Err(invalid(format!("`[docs.{key}]` 缺少 `doc-id` 或它是空串")));
            }
            Some(id) if id != key => {
                return Err(invalid(format!(
                    "`[docs.{key}]` 里的 `doc-id` 是「{id}」，与表名不一致"
                )));
            }
            Some(id) => id.to_string(),
        };
        documents.push(DocMeta {
            doc_id,
            title: meta
                .get("title")
                .and_then(Value::as_str)
                .map(str::to_string),
            signature: meta
                .get("signature")
                .and_then(Value::as_str)
                .map(str::to_string),
            date: meta.get("date").and_then(Value::as_str).map(str::to_string),
        });
    }

    // 校验全部通过，开始写盘。
    save_project_meta(&project_root.join("project.toml"), &project_meta)?;
    for meta in &documents {
        let dir = project_root.join("docs").join(&meta.doc_id);
        std::fs::create_dir_all(&dir).map_err(|err| write_failed(&dir, err))?;
        save_doc_meta(&dir.join("属性.toml"), meta)?;
    }
    Ok(RestoreSummary {
        restored_documents: documents.len(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::meta::load_meta;
    use dnx_core::Meta;
    use std::path::PathBuf;

    /// 只有 doc-id、其余字段都缺失的文档属性，供用例按需补字段。
    fn empty_doc() -> DocMeta {
        DocMeta {
            doc_id: String::new(),
            title: None,
            signature: None,
            date: None,
        }
    }

    /// 每个用例一个独立目录。
    fn scratch(tag: &str) -> PathBuf {
        static COUNTER: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let dir = std::env::temp_dir().join(format!(
            "dnx-meta-store-{}-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            tag
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("临时目录应能建");
        dir
    }

    fn read(path: &Path) -> String {
        std::fs::read_to_string(path).expect("应能读取")
    }

    fn write(path: &Path, text: &str) {
        std::fs::write(path, text).expect("应能写入");
    }

    fn no_tmp_files(dir: &Path) -> bool {
        std::fs::read_dir(dir)
            .map(|entries| {
                entries
                    .flatten()
                    .all(|entry| !entry.file_name().to_string_lossy().ends_with(".tmp"))
            })
            .unwrap_or(true)
    }

    #[test]
    fn first_save_creates_the_file_and_no_backup() {
        let dir = scratch("first");
        let project = dir.join("project.toml");
        let doc = dir.join("属性.toml");
        save_project_meta(
            &project,
            &ProjectMeta {
                name: Some("测试项目".to_string()),
                ..ProjectMeta::default()
            },
        )
        .expect("应能保存");
        save_doc_meta(
            &doc,
            &DocMeta {
                doc_id: "notice-001".to_string(),
                title: Some("通知".to_string()),
                ..empty_doc()
            },
        )
        .expect("应能保存");
        assert_eq!(read(&project), "name = \"测试项目\"\n");
        assert!(read(&doc).contains("doc-id = \"notice-001\"\n"));
        assert!(read(&doc).contains("title = \"通知\"\n"));
        assert!(!dir.join("project.toml.bak").exists());
        assert!(!dir.join("属性.toml.bak").exists());
        assert!(no_tmp_files(&dir));
    }

    #[test]
    fn second_save_keeps_the_previous_version_as_bak() {
        let dir = scratch("second");
        let path = dir.join("project.toml");
        save_project_meta(
            &path,
            &ProjectMeta {
                name: Some("旧名字".to_string()),
                title: Some("旧标题".to_string()),
                ..ProjectMeta::default()
            },
        )
        .expect("应能保存");
        save_project_meta(
            &path,
            &ProjectMeta {
                name: Some("新名字".to_string()),
                ..ProjectMeta::default()
            },
        )
        .expect("应能保存");
        let bak = dir.join("project.toml.bak");
        assert_eq!(
            read(&bak),
            "name = \"旧名字\"\ntitle = \"旧标题\"\n",
            "`.bak` 是上一次保存的完整内容"
        );
        assert_eq!(read(&path), "name = \"新名字\"\n", "新文件只有新内容");
        assert!(no_tmp_files(&dir));

        // 再保存一次：`.bak` 变成上一次的内容，不是最初的那份。
        save_project_meta(&path, &ProjectMeta::default()).expect("应能保存");
        assert_eq!(read(&bak), "name = \"新名字\"\n");
        assert_eq!(read(&path), "", "什么键都没有就是空文件");
    }

    #[test]
    fn blank_and_missing_keys_keep_their_meaning_through_load_meta() {
        let dir = scratch("c16");
        let project = dir.join("project.toml");
        let doc = dir.join("属性.toml");
        save_project_meta(
            &project,
            &ProjectMeta {
                title: Some("项目默认标题".to_string()),
                signature: Some("项目默认署名".to_string()),
                date: Some("2026-12-29".to_string()),
                ..ProjectMeta::default()
            },
        )
        .expect("应能保存");

        // 署名缺失：回落项目级。
        save_doc_meta(
            &doc,
            &DocMeta {
                doc_id: "notice-001".to_string(),
                title: Some("通知".to_string()),
                ..empty_doc()
            },
        )
        .expect("应能保存");
        let meta = load_meta(&project, &doc).expect("应能读回");
        assert_eq!(meta.signature.as_deref(), Some("项目默认署名"));
        assert_eq!(meta.date.as_deref(), Some("2026-12-29"));

        // 署名显式空串：不回落。
        save_doc_meta(
            &doc,
            &DocMeta {
                doc_id: "notice-001".to_string(),
                title: Some("通知".to_string()),
                signature: Some(String::new()),
                ..empty_doc()
            },
        )
        .expect("应能保存");
        assert!(read(&doc).contains("signature = \"\"\n"));
        let meta: Meta = load_meta(&project, &doc).expect("应能读回");
        assert_eq!(meta.signature, None, "显式空串读回是未填，不回落项目级");
        assert_eq!(meta.date.as_deref(), Some("2026-12-29"), "没写的键照常回落");
    }

    #[test]
    fn an_invalid_doc_id_is_refused_before_touching_any_file() {
        let dir = scratch("bad-id");
        let path = dir.join("属性.toml");
        write(&path, "doc-id = \"notice-001\"\ntitle = \"通知\"\n");
        let bak = dir.join("属性.toml.bak");
        write(&bak, "原来的留底");

        for doc_id in ["", "a/b", "..", "a:b", "trailing."] {
            let err = save_doc_meta(
                &path,
                &DocMeta {
                    doc_id: doc_id.to_string(),
                    title: Some("新标题".to_string()),
                    ..empty_doc()
                },
            )
            .expect_err("非法 doc-id 应被拒绝");
            assert!(
                matches!(
                    err,
                    DocError::Missing { .. } | DocError::InvalidDocId { .. }
                ),
                "{doc_id:?}: {err}"
            );
        }
        assert_eq!(read(&path), "doc-id = \"notice-001\"\ntitle = \"通知\"\n");
        assert_eq!(read(&bak), "原来的留底");
        assert!(no_tmp_files(&dir));
    }

    #[test]
    fn special_characters_are_escaped_not_concatenated() {
        let dir = scratch("escape");
        let path = dir.join("project.toml");
        let title = "带 \"引号\"、反斜杠 \\ 和换行\n的标题";
        save_project_meta(
            &path,
            &ProjectMeta {
                title: Some(title.to_string()),
                ..ProjectMeta::default()
            },
        )
        .expect("应能保存");
        let table: Table = read(&path).parse().expect("写出的应是合法 TOML");
        assert_eq!(table["title"].as_str(), Some(title));
    }

    /// 一个带两份公文的项目：`doc-a.1` 署名显式空串，`通知-乙` 省略署名。
    fn project(root: &Path) {
        std::fs::create_dir_all(root).expect("应能建目录");
        write(
            &root.join("project.toml"),
            "name = \"项目\"\ntitle = \"默认标题\"\nsignature = \"默认署名\"\n",
        );
        for (id, meta) in [
            (
                "doc-a.1",
                "doc-id = \"doc-a.1\"\ntitle = \"甲\"\nsignature = \"\"\ndate = \"2026-12-29\"\n",
            ),
            ("通知-乙", "doc-id = \"通知-乙\"\ntitle = \"乙\"\n"),
        ] {
            let dir = root.join("docs").join(id);
            std::fs::create_dir_all(&dir).expect("应能建目录");
            write(&dir.join("属性.toml"), meta);
            write(&dir.join("正文.md"), "正文不应被改动\n");
            std::fs::create_dir_all(dir.join("资源")).expect("应能建目录");
            write(&dir.join("资源/图.png"), "png");
        }
    }

    #[test]
    fn backup_export_and_restore_round_trip() {
        let root = scratch("backup");
        project(&root);
        let backup = root.join("备份.toml");
        let summary = export_meta_backup(&root, &backup).expect("应能导出");
        assert_eq!(summary, BackupSummary { documents: 2 });
        let text = read(&backup);
        assert!(text.contains("format_version = 1"), "{text}");
        assert!(
            text.contains("[docs.\"doc-a.1\"]"),
            "含点的 doc-id 被引号包住：{text}"
        );
        assert!(text.contains("[docs.\"通知-乙\"]"), "{text}");
        assert!(
            text.contains("signature = \"\""),
            "显式空串原样导出：{text}"
        );
        assert_eq!(
            text.matches("signature").count(),
            2,
            "项目级一份、甲一份；乙没有这个键：{text}"
        );

        // 弄坏工作区，再恢复。
        write(&root.join("project.toml"), "name = \"被改坏\"\n");
        write(
            &root.join("docs/doc-a.1/属性.toml"),
            "doc-id = \"doc-a.1\"\ntitle = \"被改坏\"\n",
        );
        std::fs::remove_file(root.join("docs/通知-乙/属性.toml")).expect("应能删除");
        let summary = restore_meta_backup(&root, &backup).expect("应能恢复");
        assert_eq!(
            summary,
            RestoreSummary {
                restored_documents: 2
            }
        );
        assert_eq!(
            read(&root.join("project.toml")),
            // 键按字母序写出。
            "name = \"项目\"\nsignature = \"默认署名\"\ntitle = \"默认标题\"\n"
        );
        assert_eq!(
            read(&root.join("docs/doc-a.1/属性.toml")),
            "date = \"2026-12-29\"\ndoc-id = \"doc-a.1\"\nsignature = \"\"\ntitle = \"甲\"\n"
        );
        assert_eq!(
            read(&root.join("docs/通知-乙/属性.toml")),
            "doc-id = \"通知-乙\"\ntitle = \"乙\"\n"
        );
        // 被覆盖前的旧版留在各自的 .bak 里。
        assert_eq!(read(&root.join("project.toml.bak")), "name = \"被改坏\"\n");
        assert_eq!(
            read(&root.join("docs/doc-a.1/属性.toml.bak")),
            "doc-id = \"doc-a.1\"\ntitle = \"被改坏\"\n"
        );
        assert!(
            !root.join("docs/通知-乙/属性.toml.bak").exists(),
            "原本没有的文件不留空 .bak"
        );
        // 正文与资源完好无损。
        for id in ["doc-a.1", "通知-乙"] {
            assert_eq!(
                read(&root.join("docs").join(id).join("正文.md")),
                "正文不应被改动\n"
            );
            assert_eq!(read(&root.join("docs").join(id).join("资源/图.png")), "png");
        }
        // 空串与缺键的语义经 load_meta 读回仍然成立。
        let meta = load_meta(
            &root.join("project.toml"),
            &root.join("docs/doc-a.1/属性.toml"),
        )
        .expect("应能读回");
        assert_eq!(meta.signature, None, "显式空串不回落");
        let meta = load_meta(
            &root.join("project.toml"),
            &root.join("docs/通知-乙/属性.toml"),
        )
        .expect("应能读回");
        assert_eq!(
            meta.signature.as_deref(),
            Some("默认署名"),
            "缺键回落项目级"
        );

        // 再导出一次，与第一次的内容除时间戳外一致。
        let again = root.join("备份2.toml");
        export_meta_backup(&root, &again).expect("应能导出");
        let strip = |text: &str| {
            text.lines()
                .filter(|line| !line.starts_with("exported_at"))
                .collect::<Vec<_>>()
                .join("\n")
        };
        assert_eq!(strip(&read(&again)), strip(&text));
    }

    #[test]
    fn export_refuses_a_damaged_workspace_and_restore_refuses_a_damaged_backup() {
        let root = scratch("backup-bad");
        project(&root);
        let backup = root.join("备份.toml");
        let good = export_meta_backup(&root, &backup).expect("应能导出");
        assert!(!backup.join("x").exists());
        let _ = good;

        // 导出：某份公文的 doc-id 与目录名不一致，整份不导出。
        let bad = root.join("坏项目");
        std::fs::create_dir_all(bad.join("docs/x")).expect("应能建目录");
        write(&bad.join("project.toml"), "name = \"x\"\n");
        write(
            &bad.join("docs/x/属性.toml"),
            "doc-id = \"y\"\ntitle = \"t\"\n",
        );
        let err = export_meta_backup(&bad, &bad.join("out.toml")).expect_err("应拒绝导出");
        assert!(matches!(err, DocError::InvalidDocId { .. }), "{err}");
        assert!(!bad.join("out.toml").exists());

        // 没有 docs/ 目录：视为零份公文。
        let bare = root.join("没有公文");
        std::fs::create_dir_all(&bare).expect("应能建目录");
        write(&bare.join("project.toml"), "name = \"x\"\n");
        assert_eq!(
            export_meta_backup(&bare, &bare.join("out.toml")).expect("应能导出"),
            BackupSummary { documents: 0 }
        );

        // 恢复：各种坏备份都拒绝，且工作区零改动。
        let before = read(&root.join("project.toml"));
        for (name, text) in [
            (
                "版本",
                "format_version = 2\n\n[project]\nname = \"x\"\n\n[docs]\n",
            ),
            ("非法 TOML", "format_version = \n"),
            (
                "越界 doc-id",
                "format_version = 1\n\n[project]\nname = \"x\"\n\n[docs.\"a/b\"]\ndoc-id = \"a/b\"\n",
            ),
            (
                "doc-id 对不上",
                "format_version = 1\n\n[project]\nname = \"x\"\n\n[docs.\"doc-a.1\"]\ndoc-id = \"doc-a.2\"\n",
            ),
            (
                "未知顶层键",
                "format_version = 1\nextra = 1\n\n[project]\nname = \"x\"\n\n[docs]\n",
            ),
            (
                "类型错",
                "format_version = 1\n\n[project]\nname = 1\n\n[docs]\n",
            ),
            (
                "缺 docs 表",
                "format_version = 1\n\n[project]\nname = \"x\"\n",
            ),
        ] {
            let path = root.join(format!("坏备份-{name}.toml"));
            write(&path, text);
            let err = restore_meta_backup(&root, &path).expect_err("应拒绝恢复");
            assert!(
                matches!(err, DocError::Toml { .. } | DocError::Backup { .. }),
                "{name}: {err}"
            );
        }
        assert_eq!(read(&root.join("project.toml")), before, "工作区零改动");
        assert!(!root.join("docs/a").exists());
        assert!(!root.join("docs").join("a/b").exists());
    }

    #[test]
    fn restore_creates_a_missing_document_directory() {
        let root = scratch("restore-new");
        project(&root);
        let backup = root.join("备份.toml");
        export_meta_backup(&root, &backup).expect("应能导出");
        std::fs::remove_dir_all(root.join("docs/通知-乙")).expect("应能删除");
        restore_meta_backup(&root, &backup).expect("应能恢复");
        assert!(root.join("docs/通知-乙/属性.toml").is_file());
        assert!(
            !root.join("docs/通知-乙/正文.md").exists(),
            "只建属性，不造正文"
        );
        assert!(!root.join("docs/通知-乙/资源").exists());
    }

    #[test]
    fn load_project_meta_round_trips_saved_meta_and_leaves_no_bak_on_read() {
        let root = scratch("load-proj-roundtrip");
        std::fs::create_dir_all(&root).unwrap();
        let path = root.join("project.toml");
        let meta = ProjectMeta {
            name: Some("年度发文".to_string()),
            title: Some("默认标题".to_string()),
            signature: Some("某某办公室".to_string()),
            date: Some("2026年12月30日".to_string()),
        };
        save_project_meta(&path, &meta).unwrap();
        assert_eq!(load_project_meta(&path).unwrap(), meta);
        assert!(!path.with_extension("toml.bak").exists(), "只读不应产生 .bak");
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn load_project_meta_distinguishes_missing_from_blank() {
        let root = scratch("load-proj-blank");
        std::fs::create_dir_all(&root).unwrap();
        let path = root.join("project.toml");
        std::fs::write(&path, "name = \"\"
").unwrap();
        let meta = load_project_meta(&path).unwrap();
        assert_eq!(meta.name, Some(String::new()), "显式空串保留为 Some(\"\")");
        assert_eq!(meta.title, None, "缺键保留为 None");
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn load_project_meta_rejects_unknown_key() {
        let root = scratch("load-proj-unknown");
        std::fs::create_dir_all(&root).unwrap();
        let path = root.join("project.toml");
        std::fs::write(&path, "author = \"张三\"
").unwrap();
        assert!(matches!(
            load_project_meta(&path),
            Err(DocError::UnknownKey { key, .. }) if key == "author"
        ));
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn load_project_meta_rejects_wrong_type() {
        let root = scratch("load-proj-type");
        std::fs::create_dir_all(&root).unwrap();
        let path = root.join("project.toml");
        std::fs::write(&path, "name = 123
").unwrap();
        assert!(matches!(
            load_project_meta(&path),
            Err(DocError::WrongType { key, .. }) if key == "name"
        ));
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn load_project_meta_rejects_doc_id_in_project() {
        let root = scratch("load-proj-docid");
        std::fs::create_dir_all(&root).unwrap();
        let path = root.join("project.toml");
        std::fs::write(&path, "doc-id = \"abc\"
").unwrap();
        assert!(matches!(
            load_project_meta(&path),
            Err(DocError::DocIdInProject { .. })
        ));
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn load_project_meta_missing_file_is_unreadable_error() {
        let root = scratch("load-proj-missing");
        let path = root.join("不存在").join("project.toml");
        assert!(matches!(
            load_project_meta(&path),
            Err(DocError::Unreadable { .. })
        ));
    }

    #[test]
    fn load_doc_meta_round_trips_and_distinguishes_missing_from_blank() {
        let root = scratch("load-doc-roundtrip");
        let path = root.join("属性.toml");
        let meta = DocMeta {
            doc_id: "notice-001".to_string(),
            title: Some("通知标题".to_string()),
            signature: None,
            date: Some(String::new()),
        };
        save_doc_meta(&path, &meta).unwrap();
        assert_eq!(load_doc_meta(&path).unwrap(), meta);
        assert!(!root.join("属性.toml.bak").exists(), "只读不应产生 .bak");

        // 缺键全部读回 None。
        let missing = root.join("缺键属性.toml");
        write(&missing, "doc-id = \"notice-002\"\n");
        let loaded = load_doc_meta(&missing).unwrap();
        assert_eq!(loaded.doc_id, "notice-002");
        assert_eq!(loaded.title, None);
        assert_eq!(loaded.signature, None);
        assert_eq!(loaded.date, None);

        // 显式空串全部读回 Some("")，不能被当成缺键。
        let blank = root.join("空串属性.toml");
        write(
            &blank,
            "doc-id = \"notice-003\"\ntitle = \"\"\nsignature = \"\"\ndate = \"\"\n",
        );
        let loaded = load_doc_meta(&blank).unwrap();
        assert_eq!(loaded.title, Some(String::new()));
        assert_eq!(loaded.signature, Some(String::new()));
        assert_eq!(loaded.date, Some(String::new()));
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn load_doc_meta_rejects_unknown_key_wrong_type_and_bad_doc_id() {
        let root = scratch("load-doc-bad");
        std::fs::create_dir_all(&root).unwrap();
        let cases = [
            (
                "白名单外键",
                "doc-id = \"notice-001\"\nauthor = \"张三\"\n",
                "unknown:author",
            ),
            (
                "值类型错",
                "doc-id = \"notice-001\"\ndate = 2026\n",
                "type:date",
            ),
            ("缺少 doc-id", "title = \"标题\"\n", "missing:doc-id"),
            ("doc-id 为空", "doc-id = \"\"\ntitle = \"标题\"\n", "blank:doc-id"),
            ("doc-id 不合法", "doc-id = \"a/b\"\ntitle = \"标题\"\n", "invalid"),
            ("非法 TOML", "doc-id = \n", "toml"),
        ];
        for (name, text, expected) in cases {
            let path = root.join(format!("{name}.toml"));
            write(&path, text);
            let err = load_doc_meta(&path).expect_err("应拒绝");
            let matched = match expected {
                "unknown:author" => matches!(&err, DocError::UnknownKey { key, .. } if key == "author"),
                "type:date" => {
                    matches!(&err, DocError::WrongType { key, found, .. } if key == "date" && *found == "整数")
                }
                "missing:doc-id" => {
                    matches!(&err, DocError::Missing { key, .. } if key == "doc-id")
                }
                "blank:doc-id" => matches!(&err, DocError::Blank { key, .. } if key == "doc-id"),
                "invalid" => matches!(&err, DocError::InvalidDocId { .. }),
                "toml" => matches!(&err, DocError::Toml { .. }),
                other => panic!("未知期望 {other}"),
            };
            assert!(matched, "{name}: {err}");
        }
        let missing = root.join("不存在").join("属性.toml");
        assert!(matches!(
            load_doc_meta(&missing),
            Err(DocError::Unreadable { .. })
        ));
        std::fs::remove_dir_all(&root).ok();
    }
}
