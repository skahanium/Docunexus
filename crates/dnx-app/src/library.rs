//! 项目登记表 projects.toml 与项目库编排（S5.1、C-77；编排层，不依赖 cpui）。
//!
//! 项目文件夹由用户选择、可位于任意位置；应用只维护一份登记表（与 ui.toml 同目录，
//! 默认 %APPDATA%\Docunexus\projects.toml）。首页项目库从登记表读取；失效条目保留并可
//! 移除登记，**绝不删除项目文件**。last_project 只用于“上次打开”标记。

use std::collections::HashSet;
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use dnx_doc::{load_project_meta, write_atomically};
use toml::Table;

use crate::project::{self, DocumentEntry, Project, ProjectError};
use crate::settings::{SettingsError, load_settings, save_settings, toml_string_literal};

/// 与 ui.toml 同目录的登记表路径（settings_path.with_file_name("projects.toml")）。
pub fn registry_path(settings_path: &Path) -> PathBuf {
    settings_path.with_file_name("projects.toml")
}

/// 项目登记表：已登记的项目根目录（绝对路径，按首次登记顺序）。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ProjectRegistry {
    /// 已登记的项目根目录。
    pub paths: Vec<PathBuf>,
}

/// 读取登记表的结果（缺失与损坏分开，界面据此决定是否提示与是否迁移）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RegistryLoad {
    /// 读到了合法的登记表。
    Loaded(ProjectRegistry),
    /// 文件不存在：按空列表显示，满足条件时做一次 last_project 迁移。
    Missing,
    /// 解析失败、I/O 失败、未知键、projects 不是字符串数组或条目为空。
    Corrupt {
        /// 带路径的可读原因。
        reason: String,
    },
}

/// 登记表读写错误。
#[derive(Debug)]
pub enum RegistryError {
    /// 登记表读不出（权限、编码等）。
    Unreadable {
        /// 登记表路径。
        path: PathBuf,
        /// 原因。
        reason: String,
    },
    /// 登记表内容不合法（坏 TOML、未知键、类型错、空白条目）。
    Corrupt {
        /// 登记表路径。
        path: PathBuf,
        /// 原因。
        reason: String,
    },
    /// 写盘失败。
    WriteFailed {
        /// 目标路径。
        path: PathBuf,
        /// 原因。
        reason: String,
    },
}

impl fmt::Display for RegistryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unreadable { path, reason } => {
                write!(f, "登记表读不出（{}）：{reason}", path.display())
            }
            Self::Corrupt { path, reason } => {
                write!(f, "登记表损坏（{}）：{reason}", path.display())
            }
            Self::WriteFailed { path, reason } => {
                write!(f, "写不出登记表（{}）：{reason}", path.display())
            }
        }
    }
}

impl std::error::Error for RegistryError {}

/// 项目库操作错误：登记表错误与配置错误分开报告，消息原样带路径与原因。
#[derive(Debug)]
pub enum LibraryError {
    /// 登记表读写失败。
    Registry(RegistryError),
    /// ui.toml 读写失败。
    Settings(SettingsError),
}

impl fmt::Display for LibraryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Registry(err) => write!(f, "{err}"),
            Self::Settings(err) => write!(f, "{err}"),
        }
    }
}

impl std::error::Error for LibraryError {}

impl From<RegistryError> for LibraryError {
    fn from(err: RegistryError) -> Self {
        Self::Registry(err)
    }
}

impl From<SettingsError> for LibraryError {
    fn from(err: SettingsError) -> Self {
        Self::Settings(err)
    }
}

/// 剥掉 Windows 的 verbatim 前缀，避免把内部路径暴露给界面或写进登记表。
fn strip_verbatim(path: &Path) -> PathBuf {
    let text = path.to_string_lossy();
    if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
        PathBuf::from(format!(r"\\{rest}"))
    } else if let Some(rest) = text.strip_prefix(r"\\?\") {
        PathBuf::from(rest)
    } else {
        path.to_path_buf()
    }
}

/// 用户可读的绝对路径（相对路径按当前目录补全；不解析符号链接）。
fn absolute_clean(path: &Path) -> PathBuf {
    let absolute = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    strip_verbatim(&absolute)
}

/// 路径比较键：存在时优先 canonicalize，否则按绝对路径；统一分隔符并忽略大小写（Windows）。
fn comparison_key(path: &Path) -> String {
    let resolved = fs::canonicalize(path)
        .map(|p| strip_verbatim(&p))
        .unwrap_or_else(|_| absolute_clean(path));
    let text = resolved.to_string_lossy().replace('/', r"\");
    let trimmed = text.trim_end_matches('\\');
    let trimmed = if trimmed.is_empty() { text.as_str() } else { trimmed };
    trimmed.to_lowercase()
}

/// 读取登记表：缺失返回 Missing；任何解析/类型/条目问题返回 Corrupt（不抛错、不改文件）。
///
/// 只允许顶层键 projects，值为字符串数组；条目为空串/纯空白判损坏；projects = [] 合法。
/// 加载时按规范化路径去重并保留首次出现的顺序与写法。
pub fn load_registry(path: &Path) -> RegistryLoad {
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return RegistryLoad::Missing,
        Err(err) => {
            return RegistryLoad::Corrupt {
                reason: format!("登记表读不出（{}）：{err}", path.display()),
            };
        }
    };
    let table: Table = match text.parse() {
        Ok(table) => table,
        Err(err) => {
            return RegistryLoad::Corrupt {
                reason: format!("登记表 {} 不是合法的 TOML：{err}", path.display()),
            };
        }
    };
    for key in table.keys() {
        if key != "projects" {
            return RegistryLoad::Corrupt {
                reason: format!(
                    "登记表 {} 里有不认识的键 {key}（只允许 projects）",
                    path.display()
                ),
            };
        }
    }
    let Some(value) = table.get("projects") else {
        return RegistryLoad::Corrupt {
            reason: format!("登记表 {} 缺少 projects 键", path.display()),
        };
    };
    let Some(items) = value.as_array() else {
        return RegistryLoad::Corrupt {
            reason: format!("登记表 {} 的 projects 必须是字符串数组", path.display()),
        };
    };
    let mut registry = ProjectRegistry::default();
    for (index, item) in items.iter().enumerate() {
        let Some(entry) = item.as_str() else {
            return RegistryLoad::Corrupt {
                reason: format!(
                    "登记表 {} 的 projects 第 {} 项不是字符串",
                    path.display(),
                    index + 1
                ),
            };
        };
        if entry.trim().is_empty() {
            return RegistryLoad::Corrupt {
                reason: format!(
                    "登记表 {} 的 projects 第 {} 项为空",
                    path.display(),
                    index + 1
                ),
            };
        }
        register(&mut registry, Path::new(entry));
    }
    RegistryLoad::Loaded(registry)
}

/// 写登记表：父目录不存在时创建；原文件存在时先把原字节留成 projects.toml.bak（留底失败则不写），
/// 再原子写入。写盘前按规范化路径去重并保留首次出现的顺序；空登记表写出合法的 projects = []。
///
/// 损坏的旧文件不会在这里被静默丢弃：它会在写入前被保留为 .bak。
pub fn save_registry(path: &Path, registry: &ProjectRegistry) -> Result<(), RegistryError> {
    let mut entries: Vec<PathBuf> = Vec::new();
    let mut seen = HashSet::new();
    for entry in &registry.paths {
        if entry.as_os_str().is_empty() {
            continue;
        }
        let key = comparison_key(entry);
        if seen.insert(key) {
            entries.push(absolute_clean(entry));
        }
    }
    let mut text = String::new();
    if entries.is_empty() {
        text.push_str("projects = []\n");
    } else {
        text.push_str("projects = [\n");
        for entry in &entries {
            text.push_str("  ");
            text.push_str(&toml_string_literal(&entry.to_string_lossy()));
            text.push_str(",\n");
        }
        text.push_str("]\n");
    }

    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        fs::create_dir_all(parent).map_err(|err| RegistryError::WriteFailed {
            path: path.to_path_buf(),
            reason: format!("无法创建登记表目录：{err}"),
        })?;
    }
    if path.exists() {
        let old = fs::read(path).map_err(|err| RegistryError::Unreadable {
            path: path.to_path_buf(),
            reason: format!("保存前无法读出原登记表用来留底（{err}）"),
        })?;
        let mut bak_name = path.file_name().unwrap_or_default().to_os_string();
        bak_name.push(".bak");
        let bak = path.with_file_name(bak_name);
        write_atomically(&bak, &old).map_err(|err| RegistryError::WriteFailed {
            path: bak.clone(),
            reason: err.to_string(),
        })?;
    }
    write_atomically(path, text.as_bytes()).map_err(|err| RegistryError::WriteFailed {
        path: path.to_path_buf(),
        reason: err.to_string(),
    })
}

/// 登记一个项目路径：重复（规范化路径相同，含大小写不同）返回 false，否则追加并返回 true。
pub fn register(registry: &mut ProjectRegistry, path: &Path) -> bool {
    if path.as_os_str().is_empty() {
        return false;
    }
    let key = comparison_key(path);
    if registry.paths.iter().any(|existing| comparison_key(existing) == key) {
        return false;
    }
    registry.paths.push(absolute_clean(path));
    true
}

/// 从登记表移除一个项目路径（只改登记，不碰任何文件）；存在并移除返回 true。
pub fn unregister(registry: &mut ProjectRegistry, path: &Path) -> bool {
    let key = comparison_key(path);
    if let Some(index) = registry.paths.iter().position(|existing| comparison_key(existing) == key) {
        registry.paths.remove(index);
        true
    } else {
        false
    }
}

/// 比较两个路径是否指向同一位置（与登记表去重同一口径：存在时 canonicalize，否则绝对路径，
/// 统一分隔符并忽略大小写）。首页“上次打开”标记与“移除的是不是当前项目”都用这一份比较。
pub fn paths_match(a: &Path, b: &Path) -> bool {
    comparison_key(a) == comparison_key(b)
}

/// 项目摘要的可用状态。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProjectSummaryState {
    /// 项目可打开。
    Ok,
    /// 失效条目（文件夹缺失、不是项目或 project.toml 不合法）：保留显示原因，可移除登记。
    Broken {
        /// 不可打开的原因。
        reason: String,
    },
}

/// 首页项目库用的项目摘要（与历史无关，不读取版本库）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectSummary {
    /// 项目根目录。
    pub root: PathBuf,
    /// 显示用项目名（name 优先，否则文件夹名）。
    pub name: String,
    /// 项目说明（缺键为 None）。
    pub description: Option<String>,
    /// 项目标签。
    pub tags: Vec<String>,
    /// 正常公文数量（损坏公文不计入）。
    pub doc_count: usize,
    /// project.toml、正常公文 正文.md 与 属性.toml 的最大修改时间；都读不到为 None。
    pub last_modified: Option<SystemTime>,
    /// 条目状态。
    pub state: ProjectSummaryState,
}

fn folder_name(root: &Path) -> String {
    root.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .filter(|name| !name.trim().is_empty())
        .unwrap_or_else(|| root.display().to_string())
}

fn file_mtime(path: &Path) -> Option<SystemTime> {
    fs::metadata(path).ok()?.modified().ok()
}

fn summarize(root: &Path) -> ProjectSummary {
    let broken = |reason: String| ProjectSummary {
        root: root.to_path_buf(),
        name: folder_name(root),
        description: None,
        tags: Vec::new(),
        doc_count: 0,
        last_modified: None,
        state: ProjectSummaryState::Broken { reason },
    };
    if !root.is_dir() {
        return broken(format!("项目文件夹不存在：{}", root.display()));
    }
    let project_toml = root.join("project.toml");
    if !project_toml.is_file() {
        return broken(format!(
            "不是项目目录（缺少 {}）",
            project_toml.display()
        ));
    }
    let meta = match load_project_meta(&project_toml) {
        Ok(meta) => meta,
        Err(err) => return broken(format!("项目属性不合法：{err}")),
    };
    let mut doc_count = 0usize;
    let mut last_modified = file_mtime(&project_toml);
    for entry in project::list_documents(root) {
        if let DocumentEntry::Normal { doc_id, .. } = entry {
            doc_count += 1;
            let dir = root.join("docs").join(doc_id);
            for file in [dir.join("正文.md"), dir.join("属性.toml")] {
                if let Some(time) = file_mtime(&file) {
                    last_modified = Some(match last_modified {
                        Some(current) if current >= time => current,
                        _ => time,
                    });
                }
            }
        }
    }
    ProjectSummary {
        root: root.to_path_buf(),
        name: project::display_name_for(root, &meta),
        description: meta.description,
        tags: meta.tags,
        doc_count,
        last_modified,
        state: ProjectSummaryState::Ok,
    }
}

/// 列出登记表中每个项目的摘要（失效条目照常返回 Broken，不修复、不删除、不跳过）。
pub fn list_project_summaries(registry: &ProjectRegistry) -> Vec<ProjectSummary> {
    registry.paths.iter().map(|root| summarize(root)).collect()
}

/// 一次打开/创建的结果：项目本体 + 登记写盘失败时的提示（项目仍可用，不回滚）。
#[derive(Debug)]
pub struct OpenedProject {
    /// 已打开的项目。
    pub project: Project,
    /// 登记表写盘失败的原因；None 表示登记成功。
    pub registry_error: Option<RegistryError>,
}

fn register_and_save(root: &Path, registry_path: &Path) -> Option<RegistryError> {
    let mut registry = match load_registry(registry_path) {
        RegistryLoad::Loaded(registry) => registry,
        // 缺失或损坏都从空表开始：损坏的旧文件在保存前会留成 .bak，不会静默丢弃。
        RegistryLoad::Missing | RegistryLoad::Corrupt { .. } => ProjectRegistry::default(),
    };
    register(&mut registry, root);
    save_registry(registry_path, &registry).err()
}

/// 打开已存在的项目并登记到 projects.toml：先走 project::open（保留 last_project
/// 更新与 .dnx 幂等初始化），成功后再登记；项目成功但登记写盘失败时返回
/// registry_error 供界面提示，不回滚项目。
pub fn open_project(
    root: &Path,
    settings_path: &Path,
    registry_path: &Path,
) -> Result<OpenedProject, ProjectError> {
    let project = project::open(root, settings_path)?;
    let registry_error = register_and_save(&project.root, registry_path);
    Ok(OpenedProject {
        project,
        registry_error,
    })
}

/// 按父目录与名称新建项目并登记：先走 project::create_project_named，成功后再登记；
/// 失败语义与 open_project 相同。
pub fn create_project(
    parent: &Path,
    name: &str,
    settings_path: &Path,
    registry_path: &Path,
) -> Result<OpenedProject, ProjectError> {
    let project = project::create_project_named(parent, name, settings_path)?;
    let registry_error = register_and_save(&project.root, registry_path);
    Ok(OpenedProject {
        project,
        registry_error,
    })
}

/// 从项目库移除一个项目（只移登记，绝不删除项目文件夹、公文或历史）。
///
/// 写入顺序（S5.1）：先按规范化路径比较，若 ui.toml 的 last_project 指向该项目则清除并保存
/// ui.toml（保留其他设置键）；成功后再移除登记并写 projects.toml。任一步失败都返回明确
/// 错误；登记表写失败时登记条目仍在（可重试），不会出现“界面报移除失败但登记已被删”的
/// 半完成状态；先清掉的 last_project 只影响“上次打开”标记，重试时幂等。
pub fn remove_project(
    root: &Path,
    settings_path: &Path,
    registry_path: &Path,
) -> Result<(), LibraryError> {
    match load_settings(settings_path) {
        Ok(mut settings) => {
            let matches = settings
                .last_project
                .as_deref()
                .map(|last| comparison_key(Path::new(last)) == comparison_key(root))
                .unwrap_or(false);
            if matches {
                settings.last_project = None;
                save_settings(settings_path, &settings)?;
            }
        }
        Err(SettingsError::NotFound { .. }) => {}
        Err(err) => return Err(LibraryError::Settings(err)),
    }
    let mut registry = match load_registry(registry_path) {
        RegistryLoad::Missing => return Ok(()),
        RegistryLoad::Loaded(registry) => registry,
        RegistryLoad::Corrupt { reason } => {
            return Err(LibraryError::Registry(RegistryError::Corrupt {
                path: registry_path.to_path_buf(),
                reason,
            }));
        }
    };
    if unregister(&mut registry, root) {
        save_registry(registry_path, &registry)?;
    }
    Ok(())
}

/// 启动/首次进入项目库时调用一次：
///
/// - last_project 无效（路径不存在、不是目录或 load_project_meta 不能读取）时清除该键并保存
///   ui.toml（不报阻断错误）；
/// - 仅当登记表为 Missing 且 last_project 指向合法项目时登记一次并保存登记表；不初始化
///   .dnx、不打开项目；
/// - 登记表已存在（Loaded）时不自动补登；Corrupt 时不迁移、不覆盖损坏文件；
/// - 不改动 last_project 以外的设置键。
pub fn migrate_last_project(
    settings_path: &Path,
    registry_path: &Path,
) -> Result<(), LibraryError> {
    let mut settings = match load_settings(settings_path) {
        Ok(settings) => settings,
        Err(SettingsError::NotFound { .. }) => return Ok(()),
        Err(err) => return Err(LibraryError::Settings(err)),
    };
    let Some(last) = settings.last_project.clone() else {
        return Ok(());
    };
    let path = Path::new(&last);
    let valid = !last.trim().is_empty()
        && path.is_dir()
        && {
            let project_toml = path.join("project.toml");
            project_toml.is_file() && load_project_meta(&project_toml).is_ok()
        };
    if !valid {
        settings.last_project = None;
        save_settings(settings_path, &settings)?;
        return Ok(());
    }
    match load_registry(registry_path) {
        RegistryLoad::Loaded(_) | RegistryLoad::Corrupt { .. } => {}
        RegistryLoad::Missing => {
            let mut registry = ProjectRegistry::default();
            register(&mut registry, path);
            save_registry(registry_path, &registry)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::{AppSettings, ThemePreference};
    use dnx_doc::{ProjectMeta, save_project_meta};
    use std::sync::atomic::{AtomicU64, Ordering};

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(tag: &str) -> Self {
            static SEQ: AtomicU64 = AtomicU64::new(0);
            let seq = SEQ.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!(
                "dnx-library-test-{}-{seq}-{tag}",
                std::process::id()
            ));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }

        fn join(&self, name: &str) -> PathBuf {
            self.0.join(name)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn read(path: &Path) -> String {
        fs::read_to_string(path).expect("应能读取")
    }

    fn init_project(dir: &Path, name: &str, settings: &Path) -> PathBuf {
        let root = dir.join(name);
        project::create_project(&root, name, settings).unwrap();
        root
    }

    #[test]
    fn load_registry_handles_missing_loaded_empty_and_corrupt() {
        let dir = TempDir::new("load");
        let path = dir.join("projects.toml");
        assert_eq!(load_registry(&path), RegistryLoad::Missing);

        fs::write(&path, "projects = ['D:\\\\公文\\\\甲', 'D:\\\\公文\\\\乙']\n").unwrap();
        let loaded = load_registry(&path);
        let RegistryLoad::Loaded(registry) = loaded else {
            panic!("应读到合法登记表: {loaded:?}");
        };
        assert_eq!(
            registry.paths,
            vec![PathBuf::from(r"D:\公文\甲"), PathBuf::from(r"D:\公文\乙")]
        );

        // projects = [] 是合法的空登记表。
        fs::write(&path, "projects = []\n").unwrap();
        assert_eq!(
            load_registry(&path),
            RegistryLoad::Loaded(ProjectRegistry::default())
        );

        // 重复路径按规范化比较去重，保留首次写法。
        fs::write(&path, "projects = ['D:\\\\A', 'd:\\\\a', 'D:\\\\B']\n").unwrap();
        let RegistryLoad::Loaded(registry) = load_registry(&path) else {
            panic!("去重后仍应是合法登记表");
        };
        assert_eq!(
            registry.paths,
            vec![PathBuf::from(r"D:\A"), PathBuf::from(r"D:\B")]
        );

        for (name, text) in [
            ("坏 TOML", "projects = [\n"),
            ("未知键", "projects = []\nextra = 1\n"),
            ("缺少 projects", "other = []\n"),
            ("不是数组", "projects = 'D:\\\\A'\n"),
            ("条目不是字符串", "projects = ['D:\\\\A', 1]\n"),
            ("空条目", "projects = ['D:\\\\A', '']\n"),
            ("空白条目", "projects = ['   ']\n"),
        ] {
            fs::write(&path, text).unwrap();
            match load_registry(&path) {
                RegistryLoad::Corrupt { reason } => {
                    assert!(reason.contains("projects.toml") || reason.contains("登记表"), "{name}: {reason}");
                }
                other => panic!("{name} 应判损坏: {other:?}"),
            }
        }
    }

    #[test]
    fn load_registry_treats_unreadable_directory_as_corrupt() {
        let dir = TempDir::new("load-dir");
        let path = dir.join("projects.toml");
        fs::create_dir_all(&path).unwrap();
        assert!(matches!(load_registry(&path), RegistryLoad::Corrupt { .. }));
    }

    #[test]
    fn save_registry_creates_parent_backs_up_previous_and_writes_valid_toml() {
        let dir = TempDir::new("save");
        let path = dir.join("nested/deeper/projects.toml");
        save_registry(&path, &ProjectRegistry::default()).unwrap();
        assert_eq!(read(&path), "projects = []\n");
        assert!(!dir.join("nested/deeper/projects.toml.bak").exists());

        let first = ProjectRegistry {
            paths: vec![PathBuf::from(r"D:\公文\甲"), PathBuf::from(r"D:\公文\乙")],
        };
        save_registry(&path, &first).unwrap();
        let text = read(&path);
        assert_eq!(
            text,
            "projects = [\n  'D:\\公文\\甲',\n  'D:\\公文\\乙',\n]\n"
        );
        assert_eq!(read(&dir.join("nested/deeper/projects.toml.bak")), "projects = []\n");

        let second = ProjectRegistry {
            paths: vec![PathBuf::from(r"D:\丙")],
        };
        save_registry(&path, &second).unwrap();
        assert_eq!(
            read(&dir.join("nested/deeper/projects.toml.bak")),
            "projects = [\n  'D:\\公文\\甲',\n  'D:\\公文\\乙',\n]\n",
            ".bak 是上一版完整内容"
        );
        assert_eq!(load_registry(&path), RegistryLoad::Loaded(second));

        // 含单引号的路径退回双引号并转义，仍能原样读回。
        let quoted = ProjectRegistry {
            paths: vec![PathBuf::from(r"D:\O'Brien\项目")],
        };
        save_registry(&path, &quoted).unwrap();
        assert!(read(&path).contains(r#""D:\\O'Brien\\项目""#), "{}", read(&path));
        match load_registry(&path) {
            RegistryLoad::Loaded(loaded) => assert_eq!(loaded.paths, quoted.paths),
            other => panic!("应能读回含单引号的路径: {other:?}"),
        }

        // 损坏文件在下一次保存时被留成 .bak，而不是静默丢弃。
        fs::write(&path, "projects = [坏掉了\n").unwrap();
        save_registry(&path, &ProjectRegistry::default()).unwrap();
        assert_eq!(
            read(&dir.join("nested/deeper/projects.toml.bak")),
            "projects = [坏掉了\n"
        );
    }

    #[test]
    fn save_registry_dedups_case_insensitively_and_keeps_first_order() {
        let dir = TempDir::new("dedup");
        let path = dir.join("projects.toml");
        let registry = ProjectRegistry {
            paths: vec![
                PathBuf::from(r"D:\A"),
                PathBuf::from(r"d:\a"),
                PathBuf::from(r"D:\B"),
                PathBuf::from(""),
            ],
        };
        save_registry(&path, &registry).unwrap();
        let RegistryLoad::Loaded(loaded) = load_registry(&path) else {
            panic!("写出的应是合法登记表");
        };
        assert_eq!(
            loaded.paths,
            vec![PathBuf::from(r"D:\A"), PathBuf::from(r"D:\B")]
        );
    }

    #[test]
    fn register_and_unregister_dedupe_keep_order_and_never_touch_files() {
        let dir = TempDir::new("register");
        let settings = dir.join("ui.toml");
        let root = init_project(&dir.0, "甲项目", &settings);
        fs::write(root.join("docs/keep.txt"), "保留").unwrap();

        let mut registry = ProjectRegistry::default();
        assert!(register(&mut registry, &root));
        assert!(!register(&mut registry, &root), "重复登记返回 false");
        // 大小写不同的同一路径也去重。
        let upper = PathBuf::from(root.to_string_lossy().to_uppercase());
        assert!(!register(&mut registry, &upper), "大小写不同按同一路径");
        let other = PathBuf::from(r"D:\不存在的乙");
        assert!(register(&mut registry, &other));
        assert_eq!(registry.paths, vec![root.clone(), other.clone()], "顺序保留");

        assert!(unregister(&mut registry, &upper), "大小写不同也能移除");
        assert_eq!(registry.paths, vec![other.clone()]);
        assert!(!unregister(&mut registry, &root), "不存在返回 false");
        assert!(root.join("docs/keep.txt").is_file(), "移除登记不删除文件");
        assert!(root.join("project.toml").is_file());
    }

    #[test]
    fn list_summaries_reports_fields_doc_count_and_broken_entries() {
        let dir = TempDir::new("summaries");
        let settings = dir.join("ui.toml");
        let root = dir.join("年度项目");
        project::create_project(&root, "年度项目", &settings).unwrap();
        save_project_meta(
            &root.join("project.toml"),
            &ProjectMeta {
                name: Some("年度项目名".to_owned()),
                description: Some("项目说明".to_owned()),
                tags: vec!["工作".to_owned(), "年度".to_owned()],
                ..ProjectMeta::default()
            },
        )
        .unwrap();
        let id_a = project::create_document(&root, "公文甲", SystemTime::now()).unwrap();
        let id_b = project::create_document(&root, "公文乙", SystemTime::now()).unwrap();
        // 一份损坏公文：不计入数量，但项目仍正常。
        fs::create_dir_all(root.join("docs/broken-doc")).unwrap();
        fs::write(root.join("docs/broken-doc/属性.toml"), "doc-id = 'x'\n").unwrap();

        let missing = dir.join("不存在项目");
        let not_project = dir.join("普通目录");
        fs::create_dir_all(&not_project).unwrap();
        let bad_meta = dir.join("坏属性项目");
        fs::create_dir_all(&bad_meta).unwrap();
        fs::write(bad_meta.join("project.toml"), "tags = '不是数组'\n").unwrap();

        let registry = ProjectRegistry {
            paths: vec![root.clone(), missing.clone(), not_project.clone(), bad_meta.clone()],
        };
        let summaries = list_project_summaries(&registry);
        assert_eq!(summaries.len(), 4);

        let ok = &summaries[0];
        assert_eq!(ok.root, root);
        assert_eq!(ok.name, "年度项目名");
        assert_eq!(ok.description.as_deref(), Some("项目说明"));
        assert_eq!(ok.tags, vec!["工作", "年度"]);
        assert_eq!(ok.doc_count, 2, "两份正常公文；损坏的不计：{}", id_a);
        assert_ne!(id_a, id_b);
        assert!(ok.last_modified.is_some(), "至少 project.toml 有修改时间");
        assert_eq!(ok.state, ProjectSummaryState::Ok);

        match &summaries[1].state {
            ProjectSummaryState::Broken { reason } => assert!(reason.contains("不存在"), "{reason}"),
            other => panic!("缺失文件夹应 Broken: {other:?}"),
        }
        assert_eq!(summaries[1].name, "不存在项目");
        assert_eq!(summaries[1].doc_count, 0);
        assert!(summaries[1].last_modified.is_none());

        match &summaries[2].state {
            ProjectSummaryState::Broken { reason } => assert!(reason.contains("不是项目目录"), "{reason}"),
            other => panic!("非项目目录应 Broken: {other:?}"),
        }
        match &summaries[3].state {
            ProjectSummaryState::Broken { reason } => assert!(reason.contains("项目属性不合法"), "{reason}"),
            other => panic!("坏 project.toml 应 Broken: {other:?}"),
        }
    }

    #[test]
    fn open_and_create_register_once_and_report_registry_write_failure() {
        let dir = TempDir::new("open-create");
        let settings = dir.join("ui.toml");
        let registry_path = dir.join("projects.toml");

        let created = create_project(&dir.0, "新项目", &settings, &registry_path).expect("应能新建");
        assert!(created.registry_error.is_none());
        let root = created.project.root.clone();
        let RegistryLoad::Loaded(registry) = load_registry(&registry_path) else {
            panic!("新建后应有合法登记表");
        };
        assert_eq!(registry.paths, vec![root.clone()]);

        // 打开已登记项目不产生重复条目。
        let opened = open_project(&root, &settings, &registry_path).expect("应能打开");
        assert!(opened.registry_error.is_none());
        let RegistryLoad::Loaded(registry) = load_registry(&registry_path) else {
            panic!("登记表仍应合法");
        };
        assert_eq!(registry.paths, vec![root.clone()], "重复打开不产生重复条目");

        // 打开非项目目录：返回 ProjectError，登记表不变。
        let plain = dir.join("普通目录");
        fs::create_dir_all(&plain).unwrap();
        assert!(open_project(&plain, &settings, &registry_path).is_err());
        let RegistryLoad::Loaded(registry) = load_registry(&registry_path) else {
            panic!("登记表仍应合法");
        };
        assert_eq!(registry.paths, vec![root.clone()]);

        // 登记写盘失败：项目仍可用，返回 registry_error，不回滚项目。
        let blocker = dir.join("被文件占住");
        fs::write(&blocker, "x").unwrap();
        let failing_registry = blocker.join("projects.toml");
        let opened = open_project(&root, &settings, &failing_registry).expect("项目本身应打开成功");
        assert!(
            matches!(opened.registry_error, Some(RegistryError::WriteFailed { .. })),
            "{:?}",
            opened.registry_error
        );
        assert!(opened.project.root.join("project.toml").is_file());
        assert!(!blocker.is_dir(), "写失败不改变占位文件");
    }

    #[test]
    fn migrate_last_project_only_registers_once_and_never_creates_dnx() {
        let dir = TempDir::new("migrate");
        let settings_path = dir.join("ui.toml");
        let registry_path = dir.join("projects.toml");

        // 手工准备一个没有 .dnx 的合法项目。
        let root = dir.join("老项目");
        fs::create_dir_all(&root).unwrap();
        save_project_meta(
            &root.join("project.toml"),
            &ProjectMeta {
                name: Some("老项目".to_owned()),
                ..ProjectMeta::default()
            },
        )
        .unwrap();
        save_settings(
            &settings_path,
            &AppSettings {
                theme: ThemePreference::Dark,
                font_guide_dismissed: false,
                default_template: Some("内部稿".to_owned()),
                last_project: Some(root.to_string_lossy().into_owned()),
            },
        )
        .unwrap();

        migrate_last_project(&settings_path, &registry_path).unwrap();
        let RegistryLoad::Loaded(registry) = load_registry(&registry_path) else {
            panic!("应迁移出登记表");
        };
        assert_eq!(registry.paths, vec![root.clone()]);
        assert!(!root.join(".dnx").exists(), "迁移不创建 .dnx");
        let settings = load_settings(&settings_path).unwrap();
        assert_eq!(settings.theme, ThemePreference::Dark);
        assert_eq!(settings.default_template.as_deref(), Some("内部稿"));
        assert!(settings.last_project.is_some(), "有效迁移不改 last_project");

        // 再次调用（登记表已存在）不重复、不改变。
        migrate_last_project(&settings_path, &registry_path).unwrap();
        let RegistryLoad::Loaded(registry) = load_registry(&registry_path) else {
            panic!("登记表仍合法");
        };
        assert_eq!(registry.paths, vec![root.clone()]);
    }

    #[test]
    fn migrate_last_project_clears_invalid_last_project_without_blocking() {
        let dir = TempDir::new("migrate-invalid");
        let settings_path = dir.join("ui.toml");
        let registry_path = dir.join("projects.toml");

        for invalid in [r"D:\不存在的项目目录".to_owned(), dir.join("不是项目").to_string_lossy().into_owned()] {
            if invalid.starts_with(&dir.0.to_string_lossy().to_string()) {
                fs::create_dir_all(Path::new(&invalid)).unwrap();
            }
            save_settings(
                &settings_path,
                &AppSettings {
                    theme: ThemePreference::Dark,
                    font_guide_dismissed: false,
                    default_template: Some("内部稿".to_owned()),
                    last_project: Some(invalid),
                },
            )
            .unwrap();
            migrate_last_project(&settings_path, &registry_path).expect("无效路径不应报阻断错误");
            let settings = load_settings(&settings_path).unwrap();
            assert_eq!(settings.last_project, None, "无效 last_project 被清除");
            assert_eq!(settings.theme, ThemePreference::Dark, "其他设置键保留");
            assert_eq!(settings.default_template.as_deref(), Some("内部稿"));
            assert!(matches!(load_registry(&registry_path), RegistryLoad::Missing), "不登记不创建登记表");
        }

        // ui.toml 不存在：静默返回。
        let fresh = dir.join("fresh-ui.toml");
        migrate_last_project(&fresh, &dir.join("fresh-projects.toml")).unwrap();
        assert!(!fresh.exists());
        assert!(!dir.join("fresh-projects.toml").exists());
    }

    #[test]
    fn migrate_last_project_leaves_existing_or_corrupt_registry_alone() {
        let dir = TempDir::new("migrate-existing");
        let settings_path = dir.join("ui.toml");
        let registry_path = dir.join("projects.toml");
        let root = dir.join("合法项目");
        fs::create_dir_all(&root).unwrap();
        save_project_meta(&root.join("project.toml"), &ProjectMeta::default()).unwrap();
        save_settings(
            &settings_path,
            &AppSettings {
                last_project: Some(root.to_string_lossy().into_owned()),
                ..AppSettings::default()
            },
        )
        .unwrap();

        // 已存在（即使为空的）合法登记表：不自动补登。
        save_registry(&registry_path, &ProjectRegistry::default()).unwrap();
        migrate_last_project(&settings_path, &registry_path).unwrap();
        assert_eq!(
            load_registry(&registry_path),
            RegistryLoad::Loaded(ProjectRegistry::default())
        );

        // 登记表损坏：不迁移、不覆盖，last_project 也不动。
        fs::write(&registry_path, "projects = [坏\n").unwrap();
        migrate_last_project(&settings_path, &registry_path).unwrap();
        assert_eq!(read(&registry_path), "projects = [坏\n");
        assert!(load_settings(&settings_path).unwrap().last_project.is_some());
    }

    #[test]
    fn remove_project_clears_registry_and_matching_last_project_only() {
        let dir = TempDir::new("remove");
        let settings_path = dir.join("ui.toml");
        let registry_path = dir.join("projects.toml");
        let p1 = init_project(&dir.0, "项目甲", &settings_path);
        let p2 = init_project(&dir.0, "项目乙", &settings_path);
        fs::write(p1.join("docs/保留.txt"), "保留").unwrap();
        let mut registry = ProjectRegistry::default();
        register(&mut registry, &p1);
        register(&mut registry, &p2);
        save_registry(&registry_path, &registry).unwrap();
        save_settings(
            &settings_path,
            &AppSettings {
                theme: ThemePreference::Dark,
                font_guide_dismissed: false,
                default_template: Some("内部稿".to_owned()),
                last_project: Some(p1.to_string_lossy().into_owned()),
            },
        )
        .unwrap();

        remove_project(&p1, &settings_path, &registry_path).expect("应能移除登记");
        let RegistryLoad::Loaded(registry) = load_registry(&registry_path) else {
            panic!("登记表仍应合法");
        };
        assert_eq!(registry.paths, vec![p2.clone()], "其他条目与顺序保留");
        let settings = load_settings(&settings_path).unwrap();
        assert_eq!(settings.last_project, None, "匹配的 last_project 被清空");
        assert_eq!(settings.theme, ThemePreference::Dark, "其他设置键保留");
        assert_eq!(settings.default_template.as_deref(), Some("内部稿"));
        assert!(p1.join("project.toml").is_file(), "不删除项目文件");
        assert!(p1.join("docs/保留.txt").is_file());
        assert!(p2.join("project.toml").is_file());

        // 可再次通过“打开已有项目”登记回来。
        let reopened = open_project(&p1, &settings_path, &registry_path).unwrap();
        assert!(reopened.registry_error.is_none());
        let RegistryLoad::Loaded(registry) = load_registry(&registry_path) else {
            panic!("登记表仍应合法");
        };
        assert_eq!(registry.paths, vec![p2.clone(), p1.clone()]);

        // 移除不匹配 last_project 的项目：last_project 保持。
        save_settings(
            &settings_path,
            &AppSettings {
                theme: ThemePreference::Dark,
                font_guide_dismissed: false,
                default_template: Some("内部稿".to_owned()),
                last_project: Some(p1.to_string_lossy().into_owned()),
            },
        )
        .unwrap();
        remove_project(&p2, &settings_path, &registry_path).unwrap();
        assert_eq!(
            load_settings(&settings_path).unwrap().last_project.as_deref(),
            Some(p1.to_string_lossy().as_ref())
        );
    }

    #[test]
    fn remove_project_keeps_entry_when_registry_write_fails_and_retry_is_idempotent() {
        let dir = TempDir::new("remove-fail");
        let settings_path = dir.join("ui.toml");
        let registry_path = dir.join("projects.toml");
        let p1 = init_project(&dir.0, "项目甲", &settings_path);
        let mut registry = ProjectRegistry::default();
        register(&mut registry, &p1);
        save_registry(&registry_path, &registry).unwrap();
        save_settings(
            &settings_path,
            &AppSettings {
                last_project: Some(p1.to_string_lossy().into_owned()),
                ..AppSettings::default()
            },
        )
        .unwrap();

        // 把登记表文件设为只读，令原子替换失败。
        let original = fs::metadata(&registry_path).unwrap().permissions();
        let mut readonly = original.clone();
        readonly.set_readonly(true);
        fs::set_permissions(&registry_path, readonly).unwrap();

        let err = remove_project(&p1, &settings_path, &registry_path);
        assert!(matches!(err, Err(LibraryError::Registry(RegistryError::WriteFailed { .. }))), "{err:?}");
        assert_eq!(
            load_settings(&settings_path).unwrap().last_project,
            None,
            "先清掉的 last_project 生效（只影响上次打开标记）"
        );
        let RegistryLoad::Loaded(still) = load_registry(&registry_path) else {
            panic!("登记表内容应保持原样可读");
        };
        assert_eq!(still.paths, vec![p1.clone()], "登记条目仍在，可重试");
        assert!(p1.join("project.toml").is_file());

        // 解除只读后重试：幂等成功。
        fs::set_permissions(&registry_path, original).unwrap();
        remove_project(&p1, &settings_path, &registry_path).expect("重试应成功");
        assert_eq!(
            load_registry(&registry_path),
            RegistryLoad::Loaded(ProjectRegistry::default())
        );
        assert_eq!(load_settings(&settings_path).unwrap().last_project, None);
    }
}
