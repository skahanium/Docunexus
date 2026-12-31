//! 项目与公文编排（S4.2，不依赖 cpui）。
//!
//! 磁盘布局完全遵循《版本管理设计》§2.1（C-66）：`project.toml`、`docs/<doc-id>/正文.md`、
//! `docs/<doc-id>/属性.toml`、`docs/<doc-id>/资源/`、`.dnx/`。
//! 所有函数接受显式路径（`settings_path` 也由调用方给出），错误一律带路径与可读原因。

use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use dnx_core::Meta;
use dnx_doc::{
    DocError, DocMeta, ProjectMeta, load_doc_meta, load_meta, load_project_meta, new_doc_id,
    save_doc_meta, save_project_meta, write_atomically,
};
use dnx_vcs::{Repository, VcsError, validate_doc_id};

use crate::settings::{SettingsError, load_settings, save_settings};

/// 在 `parent` 下按名称 `name` 创建子目录作为新项目并打开（“先选父目录，再用对话框输入名称”流程）。
///
/// 名称必须是非空的单个目录名（不含路径分隔符、不是 `.` / `..`、无控制字符）；
/// 路径拼接只在这里做，界面层只传用户选的父目录与输入的原始名称。
pub fn create_project_named(
    parent: &Path,
    name: &str,
    settings_path: &Path,
) -> Result<Project, ProjectError> {
    let trimmed = name.trim();
    let invalid_reason = if trimmed.is_empty() {
        Some("名称不能为空或纯空白")
    } else if trimmed == "." || trimmed == ".." {
        Some("名称不能是 . 或 ..")
    } else if trimmed.contains('/') || trimmed.contains("\\") {
        Some("名称不能包含路径分隔符（如需切换位置请重新选择父目录）")
    } else if trimmed.contains(':') {
        Some("名称不能包含冒号")
    } else if trimmed.chars().any(char::is_control) {
        Some("名称不能包含控制字符")
    } else {
        None
    };
    if let Some(reason) = invalid_reason {
        return Err(ProjectError::InvalidProjectName {
            path: parent.to_path_buf(),
            reason: reason.to_string(),
        });
    }
    let target = parent.join(trimmed);
    create_project(&target, trimmed, settings_path)
}

/// 新建公文时撞名重试的最大次数（S4.0 第 3 项）。
const MAX_DOC_ID_ATTEMPTS: usize = 5;

/// 一个已打开的项目。
#[derive(Debug)]
pub struct Project {
    /// 项目根目录。
    pub root: PathBuf,
    /// 项目级属性（`project.toml`）。
    pub meta: ProjectMeta,
    /// 版本库句柄（打开时已 `Repository::init` 幂等初始化）。
    pub repo: Repository,
    /// `last_project` 写回失败时的提示（不阻断项目打开）。
    pub settings_warning: Option<String>,
}

impl Project {
    /// 显示用项目名：`name` 有非空白值则用 `name`，否则用目录名。
    pub fn display_name(&self) -> String {
        display_name_for(&self.root, &self.meta)
    }
}

/// 按项目级属性计算显示用项目名：`name` 有非空白值则用 `name`，否则用目录名。
pub fn display_name_for(root: &Path, meta: &ProjectMeta) -> String {
    if let Some(name) = &meta.name {
        if !name.trim().is_empty() {
            return name.clone();
        }
    }
    root.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| root.display().to_string())
}

/// 列表中的一条公文条目：正常或损坏都保留显示，不静默跳过。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DocumentEntry {
    /// 正常公文。
    Normal {
        /// 公文 `doc-id`（即目录名）。
        doc_id: String,
        /// 合并项目默认后的标题。
        title: String,
    },
    /// 损坏或不合规条目：照常显示目录名与原因，不可选中。
    Broken {
        /// `docs/` 下的条目名（普通文件则为其文件名）。
        dir_name: String,
        /// 为什么打不开。
        reason: String,
    },
}

impl DocumentEntry {
    /// 是否为损坏条目。
    pub fn is_broken(&self) -> bool {
        matches!(self, Self::Broken { .. })
    }

    /// 正常的 `doc_id`（损坏条目返回 `None`）。
    pub fn doc_id(&self) -> Option<&str> {
        match self {
            Self::Normal { doc_id, .. } => Some(doc_id.as_str()),
            Self::Broken { .. } => None,
        }
    }
}

/// 读一份公文的结果。
#[derive(Debug)]
pub struct LoadedDocument {
    /// 公文 `doc-id`。
    pub doc_id: String,
    /// 公文目录（`docs/<doc-id>/`）；后续保存正文与资源都经它定位，调用方不自己拼路径。
    pub doc_dir: PathBuf,
    /// 所属项目的 `project.toml` 路径（属性保存后重新合并生效属性用）。
    pub project_toml: PathBuf,
    /// `正文.md` 原始文本（严格 UTF-8）。
    pub body: String,
    /// 合并后的属性。
    pub meta: Meta,
    /// 文档级 `属性.toml` 的原始键（区分缺键与显式空串，属性抽屉草稿用）。
    pub doc_meta: DocMeta,
}

/// 项目 / 公文操作错误（`Display` 一律包含相关文件或目录路径与原因）。
#[derive(Debug)]
pub enum ProjectError {
    /// 目录里没有 `project.toml`（不是项目目录）。
    NotAProject {
        /// 检查过的 `project.toml` 路径。
        path: PathBuf,
    },
    /// `project.toml` 内容不合法。
    ProjectMeta {
        /// 文件路径。
        path: PathBuf,
        /// 原因。
        reason: String,
    },
    /// 新建项目时目标路径已存在且非空（或是普通文件）。
    TargetNotEmpty {
        /// 目标路径。
        path: PathBuf,
        /// 原因。
        reason: String,
    },
    /// 新建项目的名称不是合法的单个目录名。
    InvalidProjectName {
        /// 父目录路径。
        path: PathBuf,
        /// 原因。
        reason: String,
    },
    /// 公文标题为空或纯空白。
    BlankTitle {
        /// 项目根路径（用于定位）。
        path: PathBuf,
    },
    /// 连续 5 次生成的 `doc-id` 目录都已存在。
    DocIdCollision {
        /// `docs/` 路径。
        path: PathBuf,
    },
    /// 非法 `doc-id` 参数（路径穿越防护，C-59）。
    InvalidDocId {
        /// 传入的值。
        doc_id: String,
        /// 原因。
        reason: String,
    },
    /// 公文 `属性.toml` 的 `doc-id` 与目录名不一致。
    DocIdMismatch {
        /// `属性.toml` 路径。
        path: PathBuf,
        /// 期望（目录名）与实际。
        expected: String,
        /// 文件里写的。
        found: String,
    },
    /// 属性读写失败。
    Doc {
        /// 出错文件路径。
        path: PathBuf,
        /// 底层 `DocError`。
        source: DocError,
    },
    /// `正文.md` 读取失败（缺失 / IO / 非 UTF-8）。
    Body {
        /// `正文.md` 路径。
        path: PathBuf,
        /// 原因。
        reason: String,
    },
    /// 版本库操作失败。
    Vcs {
        /// 相关路径。
        path: PathBuf,
        /// 底层 `VcsError`。
        source: VcsError,
    },
    /// 文件系统操作失败。
    Io {
        /// 路径。
        path: PathBuf,
        /// 正在做的动作。
        action: &'static str,
        /// 原因。
        reason: String,
    },
}

impl fmt::Display for ProjectError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotAProject { path } => write!(
                f,
                "目录不是 Docunexus 项目（没有 {}）；如需新建请使用“新建项目”",
                path.display()
            ),
            Self::ProjectMeta { path, reason } => {
                write!(f, "项目级属性 {} 不合法：{reason}", path.display())
            }
            Self::TargetNotEmpty { path, reason } => {
                write!(f, "新建项目目标 {} 不可用：{reason}", path.display())
            }
            Self::InvalidProjectName { path, reason } => write!(
                f,
                "项目名称不合法（父目录 {}）：{reason}",
                path.display()
            ),
            Self::BlankTitle { path } => write!(
                f,
                "公文标题不能为空或纯空白（项目 {}）",
                path.display()
            ),
            Self::DocIdCollision { path } => write!(
                f,
                "连续 {MAX_DOC_ID_ATTEMPTS} 次生成的 doc-id 目录都已存在（{}），请重试",
                path.display()
            ),
            Self::InvalidDocId { doc_id, reason } => {
                write!(f, "非法的 doc-id “{doc_id}”：{reason}")
            }
            Self::DocIdMismatch {
                path,
                expected,
                found,
            } => write!(
                f,
                "{} 中的 doc-id（{found}）与目录名（{expected}）不一致",
                path.display()
            ),
            Self::Doc { path, source } => {
                write!(f, "属性读取或保存失败（{}）：{source}", path.display())
            }
            Self::Body { path, reason } => {
                write!(f, "正文文件 {} 无法读取：{reason}", path.display())
            }
            Self::Vcs { path, source } => {
                write!(f, "版本库初始化失败（{}）：{source}", path.display())
            }
            Self::Io {
                path,
                action,
                reason,
            } => write!(f, "{action}失败（{}）：{reason}", path.display()),
        }
    }
}

impl std::error::Error for ProjectError {}

fn io_err(path: &Path, action: &'static str, err: std::io::Error) -> ProjectError {
    ProjectError::Io {
        path: path.to_path_buf(),
        action,
        reason: err.to_string(),
    }
}

fn doc_err(fallback_path: &Path, source: DocError) -> ProjectError {
    let path = match &source {
        DocError::Unreadable { path, .. }
        | DocError::Toml { path, .. }
        | DocError::Missing { path, .. }
        | DocError::Blank { path, .. }
        | DocError::WrongType { path, .. }
        | DocError::UnknownKey { path, .. }
        | DocError::DocIdInProject { path }
        | DocError::InvalidDocId { path, .. }
        | DocError::WriteFailed { path, .. }
        | DocError::Backup { path, .. } => path.clone(),
        // 正文语法 / 结构类错误（不属于属性文件）落到传入的文件兜底路径。
        _ => fallback_path.to_path_buf(),
    };
    ProjectError::Doc {
        path: if path.as_os_str().is_empty() {
            fallback_path.to_path_buf()
        } else {
            path
        },
        source,
    }
}

/// 打开一个已存在的项目目录：要求有合法的 `project.toml`；幂等 `Repository::init` 补齐
/// `.dnx/`；成功后更新 `settings_path` 里的 `last_project`。
pub fn open(root: &Path, settings_path: &Path) -> Result<Project, ProjectError> {
    let project_toml = root.join("project.toml");
    if !root.is_dir() || !project_toml.is_file() {
        return Err(ProjectError::NotAProject {
            path: project_toml,
        });
    }
    let meta = load_project_meta(&project_toml)
        .map_err(|e| ProjectError::ProjectMeta {
            path: project_toml.clone(),
            reason: e.to_string(),
        })?;
    let repo = Repository::init(root).map_err(|source| ProjectError::Vcs {
        path: root.to_path_buf(),
        source,
    })?;

    let last_project = root.to_string_lossy().into_owned();
    let (mut settings, loaded) = match load_settings(settings_path) {
        Ok(s) => (s, true),
        Err(SettingsError::NotFound { .. }) => {
            (crate::settings::AppSettings::default(), false)
        }
        // 配置损坏时项目仍要打开；重建默认配置并写回（顺带修好这个键）。
        Err(_) => (crate::settings::AppSettings::default(), false),
    };
    // `last_project` 未变化且配置原本就合法时不重复写盘（启动自动恢复时避免每开一次就重写 ui.toml）。
    let unchanged = loaded && settings.last_project.as_deref() == Some(last_project.as_str());
    settings.last_project = Some(last_project);
    let settings_warning = if unchanged {
        None
    } else {
        save_settings(settings_path, &settings)
            .err()
            .map(|e: SettingsError| e.to_string())
    };

    Ok(Project {
        root: root.to_path_buf(),
        meta,
        repo,
        settings_warning,
    })
}

/// 创建项目目录骨架（不碰 `ui.toml`）：
/// 目标目录不存在或为空目录 → 建 `docs/`、写只有 `name` 的 `project.toml`（`save_project_meta`）、
/// `Repository::init` 建 `.dnx/`。非空目录直接报错且不改动其内容。
pub fn create_project_dir(root: &Path, name: &str) -> Result<(), ProjectError> {
    if name.trim().is_empty() {
        return Err(ProjectError::InvalidProjectName {
            path: root.to_path_buf(),
            reason: "项目名称不能为空或纯空白".to_string(),
        });
    }

    match fs::metadata(root) {
        Ok(meta) => {
            if !meta.is_dir() {
                return Err(ProjectError::TargetNotEmpty {
                    path: root.to_path_buf(),
                    reason: "目标路径已存在且不是目录".to_string(),
                });
            }
            let mut entries = fs::read_dir(root)
                .map_err(|e| io_err(root, "读取目录", e))?;
            if entries.next().is_some() {
                return Err(ProjectError::TargetNotEmpty {
                    path: root.to_path_buf(),
                    reason: "目录非空（新建项目要求目标目录不存在或为空）".to_string(),
                });
            }
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            fs::create_dir_all(root).map_err(|e| io_err(root, "创建项目目录", e))?;
        }
        Err(err) => return Err(io_err(root, "检查目标路径", err)),
    }

    let docs_dir = root.join("docs");
    fs::create_dir_all(&docs_dir).map_err(|e| io_err(&docs_dir, "创建 docs 目录", e))?;

    let project_toml = root.join("project.toml");
    let meta = ProjectMeta {
        name: Some(name.trim().to_string()),
        title: None,
        signature: None,
        date: None,
        description: None,
        tags: Vec::new(),
    };
    save_project_meta(&project_toml, &meta).map_err(|e| doc_err(&project_toml, e))?;

    Repository::init(root).map_err(|source| ProjectError::Vcs {
        path: root.to_path_buf(),
        source,
    })?;
    Ok(())
}

/// 新建项目并打开它（同时更新 `last_project`）。
pub fn create_project(
    root: &Path,
    name: &str,
    settings_path: &Path,
) -> Result<Project, ProjectError> {
    create_project_dir(root, name)?;
    open(root, settings_path)
}

/// 列举 `docs/` 下全部条目（含损坏条目，排最后）：
/// - 必须是目录；
/// - 目录名必须通过 `dnx_vcs::validate_doc_id`；
/// - 属性必须能通过 [`load_effective_meta`] 校验（有效标题为空不算损坏，见该函数说明）；
/// - `属性.toml` 里的 `doc-id` 必须与目录名一致。
///
/// 正常条目按标题排序，损坏条目排在正常条目之后（相互间按目录名排序）。
pub fn list_documents(root: &Path) -> Vec<DocumentEntry> {
    let docs_dir = root.join("docs");
    let entries = match fs::read_dir(&docs_dir) {
        Ok(entries) => entries,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Vec::new(),
        Err(err) => {
            return vec![DocumentEntry::Broken {
                dir_name: "docs".to_string(),
                reason: format!("读取 {} 失败：{err}", docs_dir.display()),
            }];
        }
    };

    let project_toml = root.join("project.toml");
    let mut normal: Vec<(String, String, DocumentEntry)> = Vec::new();
    let mut broken: Vec<(String, DocumentEntry)> = Vec::new();

    for entry in entries {
        let entry = match entry {
            Ok(e) => e,
            Err(err) => {
                broken.push((
                    String::new(),
                    DocumentEntry::Broken {
                        dir_name: "<未知条目>".to_string(),
                        reason: format!("读取目录项失败：{err}"),
                    },
                ));
                continue;
            }
        };
        let dir_name = entry.file_name().to_string_lossy().into_owned();
        let path = entry.path();

        let make_broken = |reason: String| DocumentEntry::Broken {
            dir_name: dir_name.clone(),
            reason,
        };

        let is_dir = entry.file_type().map(|t| t.is_dir()).unwrap_or(false);
        if !is_dir {
            broken.push((
                dir_name.clone(),
                make_broken(format!("不是目录（{}）", path.display())),
            ));
            continue;
        }

        if let Err(err) = validate_doc_id(&dir_name) {
            broken.push((
                dir_name.clone(),
                make_broken(format!("目录名不是合法 doc-id：{err}")),
            ));
            continue;
        }

        let attr_path = path.join("属性.toml");
        if !attr_path.is_file() {
            broken.push((
                dir_name.clone(),
                make_broken(format!("缺少 {}", attr_path.display())),
            ));
            continue;
        }

        match load_effective_meta(&project_toml, &attr_path) {
            Ok((meta, _)) => {
                if meta.doc_id != dir_name {
                    broken.push((
                        dir_name.clone(),
                        make_broken(
                            ProjectError::DocIdMismatch {
                                path: attr_path.clone(),
                                expected: dir_name.clone(),
                                found: meta.doc_id.clone(),
                            }
                            .to_string(),
                        ),
                    ));
                } else {
                    normal.push((
                        meta.title.clone(),
                        dir_name.clone(),
                        DocumentEntry::Normal {
                            doc_id: dir_name.clone(),
                            title: meta.title,
                        },
                    ));
                }
            }
            Err(err) => {
                let detail = doc_err(&attr_path, err).to_string();
                broken.push((dir_name.clone(), make_broken(detail)));
            }
        }
    }

    normal.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    broken.sort_by(|a, b| a.0.cmp(&b.0));

    normal
        .into_iter()
        .map(|(_, _, e)| e)
        .chain(broken.into_iter().map(|(_, e)| e))
        .collect()
}

/// 新建一份公文：生成 `doc-id`（撞名重试最多 5 次）→ 建目录与 `资源/` → 写空 `正文.md`
/// → `save_doc_meta` 只写 `doc-id` 与 `title`（署名与成文日期缺键，回落项目级默认，C-16）。
/// 成功返回新公文的 `doc-id`。
pub fn create_document(
    root: &Path,
    title: &str,
    now: SystemTime,
) -> Result<String, ProjectError> {
    create_document_with(root, title, || new_doc_id(now))
}

/// 把 id 生成器作为参数注入的内部实现：便于测试撞名重试与 5 次兜底分支，不依赖时钟或全局计数器。
fn create_document_with(
    root: &Path,
    title: &str,
    mut next_id: impl FnMut() -> String,
) -> Result<String, ProjectError> {
    let project_toml = root.join("project.toml");
    if !root.is_dir() || !project_toml.is_file() {
        return Err(ProjectError::NotAProject { path: project_toml });
    }
    let clean_title = title.trim();
    if clean_title.is_empty() {
        return Err(ProjectError::BlankTitle {
            path: root.to_path_buf(),
        });
    }

    let docs_dir = root.join("docs");
    fs::create_dir_all(&docs_dir).map_err(|e| io_err(&docs_dir, "创建 docs 目录", e))?;

    for _attempt in 1..=MAX_DOC_ID_ATTEMPTS {
        let doc_id = next_id();
        if let Err(err) = validate_doc_id(&doc_id) {
            return Err(ProjectError::InvalidDocId {
                doc_id,
                reason: err.to_string(),
            });
        }
        let doc_dir = docs_dir.join(&doc_id);
        // `create_dir` 原子判重：已存在则换下一个 id（撞名重试）。
        match fs::create_dir(&doc_dir) {
            Ok(()) => {}
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(err) => return Err(io_err(&doc_dir, "创建公文目录", err)),
        }

        let result = build_new_document_files(&doc_dir, &doc_id, clean_title);
        if let Err(e) = result {
            // 建了一半失败时清掉本次新建目录，不留破坏条目。
            let _ = fs::remove_dir_all(&doc_dir);
            return Err(e);
        }
        return Ok(doc_id);
    }

    Err(ProjectError::DocIdCollision { path: docs_dir })
}

fn build_new_document_files(
    doc_dir: &Path,
    doc_id: &str,
    title: &str,
) -> Result<(), ProjectError> {
    let res_dir = doc_dir.join("资源");
    fs::create_dir_all(&res_dir).map_err(|e| io_err(&res_dir, "创建资源目录", e))?;

    let body_path = doc_dir.join("正文.md");
    write_atomically(&body_path, b"")
        .map_err(|e| io_err(&body_path, "写正文.md", e))?;

    let attr_path = doc_dir.join("属性.toml");
    let meta = DocMeta {
        doc_id: doc_id.to_string(),
        title: Some(title.to_string()),
        signature: None,
        date: None,
    };
    save_doc_meta(&attr_path, &meta).map_err(|e| doc_err(&attr_path, e))?;
    Ok(())
}

/// 按 `load_meta` 的逐字段合并规则，从项目级默认与文档级草稿算出当前生效属性。
///
/// 与 `dnx_doc::load_meta` 的唯一差别是有效标题缺失或为空串时不报错而得到空串：
/// 属性抽屉允许作者把标题留空继续编辑（界面规范 §6.1「字段不完整不阻止保存」），
/// 应用层需要能打开这样的公文才能让作者把标题补回来；导出仍走管线层的 `load_meta`，
/// 空标题在那里被拒绝。
pub fn effective_meta(project: &ProjectMeta, doc: &DocMeta) -> Meta {
    let pick = |doc_value: &Option<String>, project_value: &Option<String>| match doc_value {
        Some(value) => Some(value.clone()),
        None => project_value.clone(),
    };
    let optional = |value: Option<String>| value.filter(|text| !text.is_empty());
    Meta {
        doc_id: doc.doc_id.clone(),
        title: pick(&doc.title, &project.title).unwrap_or_default(),
        signature: optional(pick(&doc.signature, &project.signature)),
        date: optional(pick(&doc.date, &project.date)),
    }
}

/// 读一份公文的生效属性与文档级原始键（`属性.toml` 的键，区分缺键与显式空串）。
///
/// 正常路径走 `dnx_doc::load_meta`（与 CLI、导出同一口径）。**只有有效标题缺失或为空串时**
/// 回落成 [`effective_meta`] 构造的生效属性：属性抽屉允许把标题留空并照常写盘，若应用层
/// 因此打不开这份公文，作者就没有界面入口把标题补回来。其他错误（读不出、非法 TOML、
/// 白名单外键、类型错、`doc-id` 不合法）一律原样返回。
pub fn load_effective_meta(
    project_toml: &Path,
    attr_path: &Path,
) -> Result<(Meta, DocMeta), DocError> {
    let doc = load_doc_meta(attr_path)?;
    let meta = match load_meta(project_toml, attr_path) {
        Ok(meta) => meta,
        Err(err) => match &err {
            DocError::Missing { key, .. } | DocError::Blank { key, .. } if key == "title" => {
                let project = load_project_meta(project_toml)?;
                effective_meta(&project, &doc)
            }
            _ => return Err(err),
        },
    };
    Ok((meta, doc))
}

/// 读取一份公文：校验 `doc_id` 安全、`正文.md` 存在且为合法 UTF-8（不用替换字符硬读）、
/// 属性经 [`load_effective_meta`] 合并，并确认属性里的 `doc-id` 与目录名一致。
pub fn load(root: &Path, doc_id: &str) -> Result<LoadedDocument, ProjectError> {
    if let Err(err) = validate_doc_id(doc_id) {
        return Err(ProjectError::InvalidDocId {
            doc_id: doc_id.to_string(),
            reason: err.to_string(),
        });
    }

    let doc_dir = root.join("docs").join(doc_id);
    let body_path = doc_dir.join("正文.md");
    let attr_path = doc_dir.join("属性.toml");
    let project_toml = root.join("project.toml");

    let bytes = fs::read(&body_path).map_err(|e| ProjectError::Body {
        path: body_path.clone(),
        reason: e.to_string(),
    })?;
    let body = String::from_utf8(bytes).map_err(|e| ProjectError::Body {
        path: body_path.clone(),
        reason: format!("不是合法的 UTF-8（{}）", e.utf8_error()),
    })?;

    let (meta, doc_meta) = load_effective_meta(&project_toml, &attr_path)
        .map_err(|e| doc_err(&attr_path, e))?;
    if meta.doc_id != doc_id {
        return Err(ProjectError::DocIdMismatch {
            path: attr_path,
            expected: doc_id.to_string(),
            found: meta.doc_id,
        });
    }

    Ok(LoadedDocument {
        doc_id: doc_id.to_string(),
        doc_dir,
        project_toml,
        body,
        meta,
        doc_meta,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(tag: &str) -> Self {
            static SEQ: AtomicU64 = AtomicU64::new(0);
            let seq = SEQ.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir()
                .join(format!("dnx-project-test-{}-{seq}-{tag}", std::process::id()));
            fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }

        fn join(&self, rel: &str) -> PathBuf {
            self.0.join(rel)
        }

        /// 取带 `\\?\` 前缀的扩展路径（Windows 上允许建以 `.` 结尾的目录名，用于测试非法 doc-id）。
        fn verbatim(&self, rel: &str) -> PathBuf {
            let p = self.0.canonicalize().unwrap().join(rel);
            if p.to_string_lossy().starts_with(r"\\?\") {
                p
            } else {
                PathBuf::from(format!(r"\\?\{}", p.display()))
            }
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.0).ok();
        }
    }

    #[test]
    fn create_project_builds_structure_and_rejects_non_empty_dir_untouched() {
        let outer = TempDir::new("create-project");
        let proj_root = outer.join("新项目");
        let settings = outer.join("ui.toml");

        let p = create_project(&proj_root, "年度总结项目", &settings).expect("应能新建并打开");
        assert_eq!(p.display_name(), "年度总结项目");
        assert!(proj_root.join("project.toml").is_file());
        assert!(proj_root.join("docs").is_dir());
        assert!(proj_root.join(".dnx/objects/blob").is_dir());
        assert!(proj_root.join(".dnx/refs/docs").is_dir());

        let loaded_meta = load_project_meta(&proj_root.join("project.toml")).unwrap();
        assert_eq!(loaded_meta.name.as_deref(), Some("年度总结项目"));
        assert_eq!(loaded_meta.title, None);

        let non_empty = outer.join("已有内容");
        fs::create_dir_all(&non_empty).unwrap();
        fs::write(non_empty.join("keep.txt"), b"hello").unwrap();
        let err = create_project(&non_empty, "另一个", &settings).expect_err("非空目录应拒绝");
        assert!(err.to_string().contains(&non_empty.to_string_lossy().to_string()));
        assert_eq!(fs::read(non_empty.join("keep.txt")).unwrap(), b"hello");
        assert!(!non_empty.join("project.toml").exists(), "非空目录不得写入任何内容");
    }

    #[test]
    fn create_project_named_joins_parent_and_rejects_separators() {
        let outer = TempDir::new("create-named");
        let parent = outer.join("父目录");
        fs::create_dir_all(&parent).unwrap();
        let settings = outer.join("ui.toml");
        let p = create_project_named(&parent, " 我的项目 ", &settings).expect("合法名称应创建成功");
        assert_eq!(p.root, parent.join("我的项目"));
        assert!(parent.join("我的项目/docs").is_dir());
        assert!(load_settings(&settings).unwrap().last_project.is_some());

        for bad in ["", "  ", "a/b", "a\\b", "..", "."] {
            assert!(
                create_project_named(&parent, bad, &settings).is_err(),
                "应拒绝 {bad:?}"
            );
        }
    }

    #[test]
    fn create_document_layout_doc_id_and_meta_fields() {
        let outer = TempDir::new("create-doc");
        let root = outer.join("proj");
        let settings = outer.join("ui.toml");
        create_project(&root, "测试项目", &settings).unwrap();

        let now = SystemTime::now();
        let id1 = create_document(&root, "关于开展检查的通知", now).expect("新建第一份");
        let id2 = create_document(&root, "第二份公文", now).expect("新建第二份");
        assert_ne!(id1, id2, "同刻连续两份也应得到不同 doc-id");
        assert!(validate_doc_id(&id1).is_ok());
        assert!(id1.starts_with("doc-"));

        let doc_dir = root.join("docs").join(&id1);
        assert!(doc_dir.join("资源").is_dir());
        assert_eq!(fs::read(doc_dir.join("正文.md")).unwrap(), b"");

        let attr_text = fs::read_to_string(doc_dir.join("属性.toml")).unwrap();
        assert!(attr_text.contains("doc-id"), "{attr_text}");
        assert!(attr_text.contains("title"), "{attr_text}");
        assert!(!attr_text.contains("signature"), "署名不应写出: {attr_text}");
        assert!(!attr_text.contains("date"), "成文日期不应写出: {attr_text}");

        let meta = load_meta(&root.join("project.toml"), &doc_dir.join("属性.toml")).unwrap();
        assert_eq!(meta.doc_id, id1);
        assert_eq!(meta.title, "关于开展检查的通知");
        assert_eq!(meta.signature, None);

        for bad in ["", "   \t\n "] {
            assert!(matches!(
                create_document(&root, bad, now),
                Err(ProjectError::BlankTitle { .. })
            ));
        }

        // 注意 id2 未被使用断言的边界检查；保留 id2 在 docs 中
        assert!(root.join("docs").join(&id2).is_dir());
        // 撞名重试与 5 次耗尽兜底
        let collision_root = root.clone();
        let first_id = id1.clone();
        let tries = std::cell::RefCell::new(0);
        let got = create_document_with(&collision_root, "撞名测试", || {
            *tries.borrow_mut() += 1;
            let n = *tries.borrow();
            if n == 1 {
                first_id.clone()
            } else {
                format!("doc-fresh{n:012}")
            }
        });
        assert!(got.is_ok());
        assert_eq!(*tries.borrow(), 2, "第一次撞名后应重试第二次");

        let exhausted = create_document_with(&root, "总撞名", || id1.clone());
        assert!(matches!(exhausted, Err(ProjectError::DocIdCollision { .. })));
    }

    #[test]
    fn documents_without_own_title_inherit_project_default() {
        let outer = TempDir::new("inherit-title");
        let root = outer.join("proj");
        let settings = outer.join("ui.toml");
        create_project(&root, "继承项目", &settings).unwrap();
        // 项目级写默认标题与默认署名
        save_project_meta(
            &root.join("project.toml"),
            &ProjectMeta {
                name: Some("继承项目".into()),
                title: Some("项目默认标题".into()),
                signature: Some("某某办公室".into()),
                date: None,
                description: None,
                tags: Vec::new(),
            },
        )
        .unwrap();
        // 文档级属性只写 doc-id（缺 title 与 signature）
        let id = "doc-inherit";
        let doc_dir = root.join("docs").join(id);
        fs::create_dir_all(doc_dir.join("资源")).unwrap();
        fs::write(doc_dir.join("正文.md"), "正文").unwrap();
        fs::write(
            doc_dir.join("属性.toml"),
            format!("doc-id = '{id}'
"),
        )
        .unwrap();

        let entries = list_documents(&root);
        match entries.as_slice() {
            [DocumentEntry::Normal { doc_id, title }] => {
                assert_eq!(doc_id, id);
                assert_eq!(title, "项目默认标题");
            }
            other => panic!("应有一条正常公文: {other:?}"),
        }
        let doc = load(&root, id).expect("应能读取");
        assert_eq!(doc.meta.title, "项目默认标题");
        assert_eq!(doc.meta.signature.as_deref(), Some("某某办公室"));
    }

    #[test]
    fn list_documents_reports_normal_sorted_and_all_broken_kinds() {
        let outer = TempDir::new("list-docs");
        let root = outer.join("proj");
        let settings = outer.join("ui.toml");
        create_project(&root, "测试项目", &settings).unwrap();

        let a = create_document(&root, "乙标题", SystemTime::now()).unwrap();
        let b = create_document(&root, "甲标题", SystemTime::now()).unwrap();
        assert_ne!(a, b);

        // 1. docs/ 下的普通文件
        fs::write(root.join("docs/readme.txt"), b"not a doc").unwrap();
        // 2. 目录名不是合法 doc-id（用 \\?\ 路径建以 `.` 结尾的目录）
        fs::create_dir_all(outer.verbatim("proj/docs/非法目录.")).unwrap();
        // 3. 属性.toml 缺失
        fs::create_dir_all(root.join("docs/no-meta")).unwrap();
        // 4. 属性.toml 不是合法 TOML
        fs::create_dir_all(root.join("docs/bad-toml")).unwrap();
        fs::write(root.join("docs/bad-toml/属性.toml"), b"doc-id = \n").unwrap();
        // 5. doc-id 与目录名不一致
        fs::create_dir_all(root.join("docs/id-mismatch")).unwrap();
        fs::write(
            root.join("docs/id-mismatch/属性.toml"),
            "doc-id = 'other-id'\ntitle = '不一致的标题'\n",
        )
        .unwrap();

        let entries = list_documents(&root);
        let normal_titles: Vec<&str> = entries
            .iter()
            .filter_map(|e| match e {
                DocumentEntry::Normal { title, .. } => Some(title.as_str()),
                _ => None,
            })
            .collect();
        let mut expected = vec!["乙标题", "甲标题"];
        expected.sort();
        assert_eq!(normal_titles, expected, "正常条目按标题字典序排序");

        let broken: Vec<(&str, &str)> = entries
            .iter()
            .filter_map(|e| match e {
                DocumentEntry::Broken { dir_name, reason } => Some((dir_name.as_str(), reason.as_str())),
                _ => None,
            })
            .collect();
        assert_eq!(broken.len(), 5, "五种破坏情形都应列出: {broken:?}");

        // 破坏条目全部排在正常条目之后
        let first_broken_idx = entries.iter().position(|e| e.is_broken()).unwrap();
        assert!(entries[first_broken_idx..].iter().all(|e| e.is_broken()));

        assert!(broken.iter().any(|(d, r)| *d == "readme.txt" && r.contains("不是目录")));
        assert!(broken.iter().any(|(d, r)| *d == "非法目录." && r.contains("不是合法 doc-id")));
        assert!(broken.iter().any(|(d, r)| *d == "no-meta" && r.contains("属性.toml")));
        assert!(broken.iter().any(|(d, r)| *d == "bad-toml" && r.contains("属性.toml")));
        assert!(broken.iter().any(|(d, r)| *d == "id-mismatch" && r.contains("不一致")));

        // docs/ 不存在时视为没有公文
        assert!(list_documents(&outer.join("不存在项目")).is_empty());
    }

    #[test]
    fn open_requires_project_toml_inits_dnx_and_updates_last_project() {
        let outer = TempDir::new("open-proj");
        let plain = outer.join("plain-dir");
        fs::create_dir_all(&plain).unwrap();
        let settings = outer.join("ui.toml");

        let err = match open(&plain, &settings) {
            Ok(_) => panic!("没有 project.toml 的目录打开应报错"),
            Err(e) => e,
        };
        assert!(matches!(err, ProjectError::NotAProject { .. }));
        assert!(err.to_string().contains("新建项目"), "{err}");
        assert!(!plain.join(".dnx").exists(), "打开非项目目录不得初始化 .dnx");

        // 手工建一个只有 project.toml 和 docs 的目录（没有 .dnx）
        let proj = outer.join("legacy-proj");
        fs::create_dir_all(&proj).unwrap();
        save_project_meta(
            &proj.join("project.toml"),
            &ProjectMeta { name: Some("老项目".into()), ..ProjectMeta::default() },
        )
        .unwrap();

        let p = open(&proj, &settings).expect("应能打开老项目并补建 .dnx");
        assert!(p.repo.project_root().exists());
        assert!(proj.join(".dnx").is_dir(), "打开时应补建 .dnx");
        for sub in [
            ".dnx/objects/blob",
            ".dnx/objects/commit",
            ".dnx/refs/docs",
            ".dnx/tags/docs",
            ".dnx/tmp",
        ] {
            assert!(proj.join(sub).is_dir(), "打开应补齐 .dnx 子目录 {sub}");
        }
        assert!(
            list_documents(&proj).is_empty(),
            "老项目没有 docs/ 目录时应视为没有公文"
        );
        assert_eq!(
            load_settings(&settings).unwrap().last_project.as_deref(),
            Some(proj.to_string_lossy().as_ref())
        );
    }

    #[test]
    fn load_reports_missing_or_non_utf8_body_with_path_and_reads_good_body() {
        let outer = TempDir::new("load-doc");
        let root = outer.join("proj");
        let settings = outer.join("ui.toml");
        create_project(&root, "项目", &settings).unwrap();
        let id = create_document(&root, "标题", SystemTime::now()).unwrap();

        let missing_body = root.join("docs").join(&id).join("正文.md");
        fs::remove_file(&missing_body).unwrap();
        let err = load(&root, &id).expect_err("正文被删后应报错");
        assert!(err.to_string().contains(&missing_body.to_string_lossy().to_string()), "{err}");

        let body_path = root.join("docs").join(&id).join("正文.md");
        fs::write(&body_path, [0xff, 0xfe, b'a']).unwrap();
        let err = load(&root, &id).expect_err("非 UTF-8 正文应报错");
        assert!(matches!(err, ProjectError::Body { .. }), "{err:?}");
        assert!(err.to_string().contains(&body_path.to_string_lossy().to_string()), "{err}");
        assert!(err.to_string().contains("UTF-8"), "{err}");

        fs::write(&body_path, "一、总体要求\n正文段落。").unwrap();
        let doc = load(&root, &id).expect("合法正文应读回");
        assert_eq!(doc.body, "一、总体要求\n正文段落。");
        assert_eq!(doc.meta.title, "标题");
        assert_eq!(doc.doc_dir, root.join("docs").join(&id));
    }

    #[test]
    fn blank_or_missing_effective_title_still_opens_and_lists_while_load_meta_still_rejects() {
        let outer = TempDir::new("blank-title");
        let root = outer.join("proj");
        let settings = outer.join("ui.toml");
        create_project(&root, "项目", &settings).unwrap();
        let id = create_document(&root, "初始标题", SystemTime::now()).unwrap();
        let attr = root.join("docs").join(&id).join("属性.toml");
        let project_toml = root.join("project.toml");

        // 文档级显式空串标题：管线层仍然拒绝（导出时会被拒绝）。
        fs::write(&attr, format!("doc-id = '{id}'\ntitle = ''\n")).unwrap();
        assert!(
            matches!(load_meta(&project_toml, &attr), Err(DocError::Blank { key, .. }) if key == "title"),
            "管线层仍应拒绝空标题"
        );
        // 应用层必须仍能打开与列出这份公文，否则作者无法在界面上把标题补回来。
        let doc = load(&root, &id).expect("空标题公文应仍能在应用里打开以便修正");
        assert_eq!(doc.meta.title, "");
        assert_eq!(doc.doc_meta.title, Some(String::new()));
        match list_documents(&root).as_slice() {
            [DocumentEntry::Normal { doc_id, title }] => {
                assert_eq!(doc_id, &id);
                assert_eq!(title, "");
            }
            other => panic!("应仍是一条正常公文: {other:?}"),
        }

        // 文档级与项目级都没有标题：同样可打开，标题为空串。
        fs::write(&attr, format!("doc-id = '{id}'\n")).unwrap();
        let doc = load(&root, &id).expect("缺标题公文应仍能打开");
        assert_eq!(doc.meta.title, "");
        assert_eq!(doc.doc_meta.title, None);
    }
}
