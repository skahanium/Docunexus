//! 界面层：唯一允许导入 cpui 的模块树（C-56）。

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Instant, SystemTime};

use cpui::{App, FileDialog, Options, Ui, Waker, Window};
use dnx_core::{Spec, Template};
use dnx_doc::{
    load_project_meta, load_template, template_path, to_spec, validate_template,
};
use dnx_font::{DetectionReport, FontSet};
use dnx_vcs::{ObjectId, Repository};

use crate::attrs::{self, FlushOutcome, ProjectAttrs};
use crate::autosave::SaveError;
use crate::draft::EditorSession;
use crate::fonts::{FontDetectionState, FontState};
use crate::export::{ExportError, ExportInputs, ExportOutcome, TemplateChoice, VersionExportInputs, TemplateForm};
use crate::history::{self, HistoryError, HistoryRequest, HistorySnapshot, PendingOp};
use crate::library::{self, ProjectSummary, RegistryLoad};
use crate::project;
use crate::settings::{AppSettings, SettingsError, ThemePreference, load_settings, save_settings};

pub mod editor;
pub mod editor_screen;
// 界面层的导出对话框（`export`）与编排层的导出（`crate::export`）同名不同层：
// 本模块里的 `export::` 指界面层，编排层一律写全路径 `crate::export::`。
pub mod export;
pub mod font_form;
pub mod font_guide;
pub mod history_panel;
pub mod home;
pub mod inspector;
pub mod project_page;
pub mod settings_panel;
pub mod shell;
pub mod sidebar;
pub mod theme;

use export::{ExportRequest, ExportUi, TemplateOption};
use font_form::FontSetupForm;
pub use settings_panel::{SettingsOverlay, SettingsSection};
use shell::ShellState;
use sidebar::{ProjectWorkspace, SidebarState};
use theme::{
    UiFonts, appearance_for, app_font_set, cpui_theme, WINDOW_HEIGHT, WINDOW_MIN_HEIGHT,
    WINDOW_MIN_WIDTH, WINDOW_WIDTH,
};

/// 顶层屏幕（S5.3 §3.1）：首页项目库、项目页、写作页（过渡期由旧外壳承载）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Screen {
    /// 首页项目库。
    Home,
    /// 项目页骨架（S5.3 只做入口）。
    Project,
    /// 写作页（旧外壳过渡实现）。
    Writing,
}

/// 首页的两个视图。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum HomeView {
    /// 项目视图。
    #[default]
    Projects,
    /// 标签视图。
    Tags,
}

/// 项目列表排序方式（只作用于本次会话）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ProjectSort {
    /// 最近修改倒序（默认）。
    #[default]
    Recent,
    /// 按项目名升序。
    Name,
}

/// 待确认“从项目库移除”的项目。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingRemove {
    /// 项目根目录。
    pub root: PathBuf,
    /// 显示用项目名。
    pub name: String,
}

/// 首页项目库的会话状态（不写入 `ui.toml`；摘要只在进入/返回/登记/移除后刷新，不每帧扫盘）。
#[derive(Debug, Default)]
pub struct LibraryUi {
    /// 当前首页视图（项目 / 标签）。
    pub view: HomeView,
    /// 搜索词（匹配项目名、说明、项目标签；不搜正文）。
    pub search: String,
    /// 当前标签筛选（项目标签首次写法；`None` 为全部）。
    pub tag_filter: Option<String>,
    /// 项目列表排序方式。
    pub sort: ProjectSort,
    /// 缓存的登记表项目摘要。
    pub summaries: Vec<ProjectSummary>,
    /// 登记表损坏原因（明显但不阻断；原文件保留、列表按空处理）。
    pub registry_corrupt: Option<String>,
    /// `ui.toml` 的 `last_project`（只用于首页“上次打开”标记，不自动打开）。
    pub last_project: Option<String>,
    /// 最近一次操作失败的原因（带路径 / 名称，面向作者）。
    pub error: Option<String>,
    /// 最近一次操作的成功提示。
    pub message: Option<String>,
    /// 等待确认“从项目库移除”的项目。
    pub pending_remove: Option<PendingRemove>,
    /// 新建项目：已选好的父目录（`Some` 时显示名称对话框）。
    pub pending_new_project_parent: Option<PathBuf>,
    /// 新建项目对话框里的名称输入。
    pub new_project_name: String,
    /// 新建项目对话框里的内联错误。
    pub new_project_error: Option<String>,
}

/// 应用顶层 `App` 状态。
pub struct DnxApp {
    settings_path: PathBuf,
    fonts_toml_path: PathBuf,
    /// 模板库目录（`%APPDATA%\Docunexus\templates`）。
    template_dir: PathBuf,
    settings: AppSettings,
    /// 当前选中的模板（切换模板或设为默认后更新；导出对话框与历史版本另存都用它）。
    pub current_template: TemplateChoice,
    /// 实时校验用的 `Spec`（当前选中模板转换；不合法时回落内置默认模板）。
    pub editor_spec: Spec,
    /// 实时校验用的有效字体集（当前选中模板的 family 覆盖到全局字体集上）。
    pub editor_fonts: Option<FontSet>,
    /// 设置悬浮面板“模板库”子页的界面状态（S4.8 §3.3 §3.4；S5.7 迁入悬浮面板）。
    pub templates_ui: inspector::TemplatesUi,
    /// 当前顶层屏幕（S5.8 起启动固定从首页开始，不受字体配置影响；`last_project` 不自动打开项目）。
    pub screen: Screen,
    /// 首页项目库的会话状态与摘要缓存。
    pub library: LibraryUi,
    /// 项目页骨架的公文列表缓存。
    pub project_page: project_page::ProjectPageState,
    /// 写作页界面状态（S5.5：左侧滑出面板、文档属性悬浮面板；S5.6：右侧历史栏与历史悬浮面板）。
    pub writing_ui: editor_screen::WritingUi,
    /// 设置悬浮面板状态（S5.7：是否打开、当前子页、打开前所在屏幕）。
    pub settings_overlay: settings_panel::SettingsOverlay,
    /// 可复用字体配置表单。
    pub font_form: FontSetupForm,
    /// 应用外壳状态。
    pub shell: ShellState,
    /// 左导航状态（当前选中公文与状态栏）。
    pub sidebar_state: SidebarState,
    /// 当前打开的项目工作区（`None` 表示空态）。
    pub workspace: Option<ProjectWorkspace>,
    /// 当前公文字体状态（S5.8 §3.1：统一取代旧的 `fonts` / 字体验证状态 / 布尔值三处状态；
    /// 只用于界面提示与编辑器校验参数，导出是否放行仍以每次读盘为准）。
    pub font_state: FontState,
    /// 本机字体探测会话状态（S5.9 §3.2：启动为 `Idle`，不持久化、不启动扫描）。
    pub font_detection: FontDetectionState,
    /// 字体探测入口（默认调用 `dnx_font::detect_fonts`；测试可注入确定性结果）。
    font_detector: Arc<dyn Fn() -> Result<DetectionReport, String> + Send + Sync>,
    /// 当前帧的 cpui 唤醒器（`shell::show_screen` 每帧刷新；后台字体探测结束时用它请求重绘，
    /// 否则空闲时结果已就绪但界面停在“正在检测本机字体…”）。
    frame_waker: Option<Waker>,
    /// 引导关闭标记写 `ui.toml` 失败时的非阻断提示（S5.9 §3.4）。
    pub font_guide_warning: Option<String>,
    /// cpui 窗口渲染字体种类（界面 / 展示 / 编辑区；与 `run()` 的 `Options::fonts` 同源）。
    ui_fonts: UiFonts,
    /// 当前公文的编辑会话（`None` 表示未选中或打开失败）。
    pub editor: Option<EditorSession>,
    /// 当前项目的项目级属性草稿与自动保存（S4.5；`None` 表示未打开项目）。
    pub project_attrs: Option<ProjectAttrs>,
    /// 主题切换写 `ui.toml` 失败时显示的提示（“主题选择未能保存…”）。
    pub theme_save_warning: Option<String>,
    /// 最近一次属性备份导出 / 恢复成功的提示。
    pub backup_message: Option<String>,
    /// 最近一次属性备份导出 / 恢复失败的原因（原样显示库层 `DocError`）。
    pub backup_error: Option<String>,
    /// 待确认恢复的备份文件路径（已选好文件，等待确认对话框）。
    pub pending_restore_backup: Option<PathBuf>,
    /// 下一帧弹出“从备份恢复”确认对话框。
    pending_backup_restore_confirm: bool,
    /// 编辑器界面侧状态（查找条、到点唤醒排程；用到 cpui `Waker`，故在 UI 层）。
    pub editor_ui: editor::EditorUi,
    /// 当前项目的版本库句柄（S4.6；`None` 表示未打开项目或版本库读不出）。
    pub repo: Option<Repository>,
    /// 版本库读不出的原因（提交按钮不可用，状态栏显示）。
    pub repo_error: Option<String>,
    /// 历史列表快照（打开项目 / 切换公文 / 历史操作之后刷新，不每帧读盘）。
    pub history_snapshot: HistorySnapshot,
    /// 缓存的“工作区与最新提交是否不同”（每次落盘 / 历史操作之后重算，不每帧扫盘）。
    pub workspace_changes: Option<bool>,
    /// `has_changes` 读不出的原因（版本库损坏 / 读不出时提交按钮不可用）。
    pub workspace_changes_error: Option<String>,
    /// 历史抽屉界面状态（列表选中、diff、对话框与待执行请求）。
    pub history_ui: inspector::HistoryUi,
    /// 导出对话框界面状态（模板下拉、校验结果、待补要素清单）。
    pub export_ui: ExportUi,
    /// 本帧要弹“导出”保存路径对话框（当前公文）。
    pending_export_save: bool,
    /// 本帧要弹“历史版本另存”保存路径对话框（等作者选路径的那个提交）。
    pending_version_save: Option<ObjectId>,
    /// 已弹保存路径对话框、等待结果的历史版本。
    awaiting_version_export: Option<ObjectId>,
    /// 历史列表与提交可用态需要刷新（进入外壳时读一次盘）。
    history_dirty: bool,
    /// 需要弹对话框告知作者的配置损坏原因（`ui.toml` 读不出等）。
    pub config_notice: Option<String>,
    config_notice_dialog_opened: bool,
}

impl DnxApp {
    /// 用显式路径构造应用状态（`main.rs` 与离屏测试共用同一条路径）。
    ///
    /// S5.8：不再有字体启动门禁；字体配置缺失/异常只记入 [`FontState`]，始终进入首页。
    pub fn new(settings_path: PathBuf, fonts_toml_path: PathBuf, template_dir: PathBuf) -> Self {
        let (settings, config_notice) = match load_settings(&settings_path) {
            Ok(s) => (s, None),
            Err(SettingsError::NotFound { .. }) => (AppSettings::default(), None),
            Err(err) => (AppSettings::default(), Some(err.to_string())),
        };

        // 字体状态只记录、不阻断（S5.8 §3.1）：读取失败写入 `font_state`，启动屏幕不受影响。
        let font_state = FontState::load(&fonts_toml_path);
        let font_form = FontSetupForm::from_config_file(&fonts_toml_path);
        let current_template = crate::export::resolve_template(
            settings.default_template.as_deref(),
            &template_dir,
        );
        let mut app = Self {
            settings_path,
            fonts_toml_path,
            template_dir,
            current_template,
            editor_spec: Spec::standard(),
            editor_fonts: None,
            templates_ui: inspector::TemplatesUi::default(),
            settings,
            screen: Screen::Home,
            library: LibraryUi::default(),
            project_page: project_page::ProjectPageState::default(),
            writing_ui: editor_screen::WritingUi::default(),
            settings_overlay: settings_panel::SettingsOverlay::default(),
            font_form,
            shell: ShellState::default(),
            sidebar_state: SidebarState::default(),
            workspace: None,
            font_state,
            font_detection: FontDetectionState::Idle,
            font_detector: Arc::new(|| dnx_font::detect_fonts().map_err(|err| err.to_string())),
            frame_waker: None,
            font_guide_warning: None,
            ui_fonts: UiFonts::default(),
            editor: None,
            project_attrs: None,
            theme_save_warning: None,
            backup_message: None,
            backup_error: None,
            pending_restore_backup: None,
            pending_backup_restore_confirm: false,
            editor_ui: editor::EditorUi::default(),
            repo: None,
            repo_error: None,
            history_snapshot: HistorySnapshot::default(),
            workspace_changes: None,
            workspace_changes_error: None,
            history_ui: inspector::HistoryUi::default(),
            export_ui: ExportUi::default(),
            pending_export_save: false,
            pending_version_save: None,
            awaiting_version_export: None,
            history_dirty: false,
            config_notice,
            config_notice_dialog_opened: false,
        };

        // 固定进入首页项目库：按 S5.1 规则做一次 last_project 迁移并读取摘要，
        // 不再自动打开上次项目或写作页（S5.3 §3.1、§3.4）。
        app.apply_template_selection();
        app.enter_home_after_startup();
        app
    }

    /// 启动收尾：固定进入首页项目库；迁移 `last_project`（仅登记表缺失时）
    /// 并读取首页摘要。`last_project` 只保留作“上次打开”标记。
    fn enter_home_after_startup(&mut self) {
        self.screen = Screen::Home;
        self.clear_open_project_view();
        self.project_page.rows.clear();
        let registry_path = library::registry_path(&self.settings_path);
        if let Err(err) = library::migrate_last_project(&self.settings_path, &registry_path) {
            self.library.error = Some(format!("启动时整理项目库失败：{err}"));
        }
        self.refresh_library_summaries();
    }

    /// 重新读取登记表与首页摘要（只在进入首页、从项目页/写作页返回、登记或移除项目后调用，
    /// 不每帧扫盘）。登记表损坏时记下原因并按空列表处理；`last_project` 只用于“上次打开”标记。
    pub fn refresh_library_summaries(&mut self) {
        let registry_path = library::registry_path(&self.settings_path);
        match library::load_registry(&registry_path) {
            RegistryLoad::Loaded(registry) => {
                self.library.registry_corrupt = None;
                self.library.summaries = library::list_project_summaries(&registry);
            }
            RegistryLoad::Missing => {
                self.library.registry_corrupt = None;
                self.library.summaries.clear();
            }
            RegistryLoad::Corrupt { reason } => {
                self.library.registry_corrupt = Some(reason);
                self.library.summaries.clear();
            }
        }
        self.library.last_project = load_settings(&self.settings_path)
            .ok()
            .and_then(|settings| settings.last_project);
        if let Some(filter) = self.library.tag_filter.clone() {
            let exists = self.library.summaries.iter().any(|summary| {
                matches!(summary.state, library::ProjectSummaryState::Ok)
                    && summary
                        .tags
                        .iter()
                        .any(|tag| tag.to_lowercase() == filter.to_lowercase())
            });
            if !exists {
                self.library.tag_filter = None;
            }
        }
    }

    /// 关闭当前项目视图（丢弃编辑会话与属性草稿引用、清掉版本库句柄与抽屉状态）。
    ///
    /// 调用前必须已经按现有规则 `flush()` 成功（或本来就没有打开项目）；不清除 `LibraryUi`
    /// 的提示与错误。
    fn clear_open_project_view(&mut self) {
        if let Some(session) = self.editor.as_mut() {
            session.cancel_pending_saves();
        }
        self.editor = None;
        self.editor_ui.find.close();
        self.sidebar_state.selected_doc = None;
        self.workspace = None;
        self.project_attrs = None;
        self.project_page.reset();
        self.writing_ui.reset();
        self.repo = None;
        self.repo_error = None;
        self.settings_overlay.close();
        self.history_ui.selected = None;
        self.history_ui.diff = None;
        self.history_ui.diff_error = None;
        self.sync_shell_project_name();
        self.history_dirty = true;
    }

    /// 从首页项目库打开一个项目：先 `flush()`，再经 `library::open_project` 校验并登记，
    /// 成功后进入项目页骨架（不自动打开公文，不进入写作页）。
    ///
    /// 失败时停留在当前屏幕并在 [`LibraryUi::error`] 显示带路径 / 原因的错误，不登记无效路径。
    /// 项目打开成功但登记表写入失败时项目仍打开并进入项目页，同时提示
    /// “项目已打开，但未能登记到项目库”。
    pub fn open_project_from_library(&mut self, root: &Path) -> Result<(), String> {
        self.library.error = None;
        if let Err(err) = self.flush() {
            let message = format!("保存失败，未打开项目：{err}");
            self.library.error = Some(message.clone());
            self.sidebar_state.status_bar = message.clone();
            return Err(message);
        }
        let registry_path = library::registry_path(&self.settings_path);
        match library::open_project(root, &self.settings_path, &registry_path) {
            Ok(opened) => {
                self.clear_open_project_view();
                self.workspace = Some(ProjectWorkspace::from_project(&opened.project));
                self.refresh_project_page_data();
                self.sync_project_attrs();
                self.sync_repo();
                self.sync_shell_project_name();
                self.sync_editor_with_selection();
                let mut warning: Option<String> = None;
                if let Some(err) = opened.registry_error {
                    warning = Some(format!("项目已打开，但未能登记到项目库：{err}"));
                }
                if let Some(settings_warning) = opened.project.settings_warning.as_deref() {
                    let text = format!("项目已打开，但未能保存“上次打开”标记：{settings_warning}");
                    warning = Some(match warning {
                        Some(existing) => format!("{existing}；{text}"),
                        None => text,
                    });
                }
                if let Some(message) = &warning {
                    self.library.error = Some(message.clone());
                    self.sidebar_state.status_bar = message.clone();
                }
                self.library.message = None;
                self.library.pending_remove = None;
                self.history_dirty = true;
                self.refresh_library_summaries();
                self.screen = Screen::Project;
                Ok(())
            }
            Err(err) => {
                let message = err.to_string();
                self.library.error = Some(message.clone());
                self.sidebar_state.status_bar = message.clone();
                Err(message)
            }
        }
    }

    /// 从项目页打开当前项目里的一份可读公文（进入现有写作页）。
    ///
    /// 切换前遵守现有 `flush()`：保存失败不切换；公文不在当前项目或载入失败时留在项目页并
    /// 在 [`LibraryUi::error`] 显示带路径 / 原因的错误。
    pub fn open_document_in_current_project(&mut self, doc_id: &str) -> Result<(), String> {
        self.library.error = None;
        let Some(workspace) = self.workspace.as_ref() else {
            let message = "尚未打开项目，无法打开公文".to_owned();
            self.library.error = Some(message.clone());
            return Err(message);
        };
        let root = workspace.root.clone();
        let exists = workspace.documents.iter().any(|entry| {
            matches!(
                entry,
                project::DocumentEntry::Normal { doc_id: id, .. } if id == doc_id
            )
        });
        if !exists {
            let message = format!(
                "无法打开公文：项目 {} 中没有名为 {doc_id} 的可读公文",
                root.display()
            );
            self.library.error = Some(message.clone());
            self.sidebar_state.status_bar = message.clone();
            return Err(message);
        }
        if self.editor.is_some() {
            if let Err(err) = self.flush() {
                let message = format!("保存失败，未切换公文：{err}");
                self.library.error = Some(message.clone());
                self.sidebar_state.status_bar = message.clone();
                return Err(message);
            }
        }
        let previous = self.sidebar_state.selected_doc.clone();
        self.sidebar_state.selected_doc = Some(doc_id.to_owned());
        self.sync_editor_with_selection();
        if self
            .editor
            .as_ref()
            .is_some_and(|session| session.doc_id == doc_id)
        {
            self.writing_ui.reset();
            self.clear_history_selection();
            self.settings_overlay.close();
            self.screen = Screen::Writing;
            self.history_dirty = true;
            Ok(())
        } else if self.editor.is_some() {
            // 原有 `flush()` 失败：`sync_editor_with_selection` 已恢复原选中公文并提示。
            self.sidebar_state.selected_doc = previous;
            let message = if self.sidebar_state.status_bar.is_empty() {
                format!("保存失败，未切换公文：{doc_id}")
            } else {
                self.sidebar_state.status_bar.clone()
            };
            self.library.error = Some(message.clone());
            Err(message)
        } else {
            let message = if self.sidebar_state.status_bar.starts_with("打开公文失败") {
                self.sidebar_state.status_bar.clone()
            } else {
                format!("打开公文失败：{doc_id}")
            };
            self.sidebar_state.selected_doc = None;
            self.library.error = Some(message.clone());
            Err(message)
        }
    }

    /// 首页新建项目对话框确认（父目录已选、名称来自 [`LibraryUi::new_project_name`]）：
    /// 经 `library::create_project` 创建并登记，成功后进入项目页骨架。
    ///
    /// 名称不合法 / 目标目录已存在且非空 / 创建失败时把原因留在对话框内联错误里，不覆盖文件；
    /// 目录已创建但登记表写入失败时项目仍按创建结果打开，并提示
    /// “项目已创建，但未能登记到项目库”。
    fn create_project_from_home(&mut self) -> Result<(), String> {
        let Some(parent) = self.library.pending_new_project_parent.clone() else {
            let message = "请先选择父目录".to_owned();
            self.library.new_project_error = Some(message.clone());
            return Err(message);
        };
        if let Err(err) = self.flush() {
            let message = format!("保存失败，未新建项目：{err}");
            self.library.new_project_error = Some(message.clone());
            return Err(message);
        }
        let name = self.library.new_project_name.clone();
        let registry_path = library::registry_path(&self.settings_path);
        match library::create_project(&parent, &name, &self.settings_path, &registry_path) {
            Ok(opened) => {
                self.clear_open_project_view();
                self.workspace = Some(ProjectWorkspace::from_project(&opened.project));
                self.refresh_project_page_data();
                self.sync_project_attrs();
                self.sync_repo();
                self.sync_shell_project_name();
                self.sync_editor_with_selection();
                self.library.pending_new_project_parent = None;
                self.library.new_project_name.clear();
                self.library.new_project_error = None;
                self.library.pending_remove = None;
                self.library.error = opened
                    .registry_error
                    .map(|err| format!("项目已创建，但未能登记到项目库：{err}"));
                self.library.message = None;
                self.history_dirty = true;
                self.refresh_library_summaries();
                self.screen = Screen::Project;
                Ok(())
            }
            Err(err) => {
                let message = err.to_string();
                self.library.new_project_error = Some(message.clone());
                Err(message)
            }
        }
    }

    /// 从磁盘刷新项目页缓存（公文行、说明、标签）；不重置打开中的对话框。
    fn refresh_project_page_data(&mut self) {
        match self.workspace.as_ref().map(|workspace| workspace.root.clone()) {
            Some(root) => self.project_page.refresh_from_disk(&root),
            None => self.project_page.reset(),
        }
    }

    /// 在项目页“新建公文”对话框确认：校验标题非空，经 `project::create_document` 创建
    /// （`doc-id`、空 `正文.md`、`属性.toml` 只写 `doc-id` 与标题），成功后刷新列表并进入
    /// 现有写作页；失败时不产生半份公文，错误留在对话框内联提示。
    pub fn create_document_in_current_project(&mut self) -> Result<String, String> {
        let Some(root) = self.workspace.as_ref().map(|workspace| workspace.root.clone())
        else {
            let message = "尚未打开项目，无法新建公文".to_owned();
            self.project_page.new_doc_error = Some(message.clone());
            return Err(message);
        };
        let title = self.project_page.new_doc_title.clone();
        if let Err(err) = self.flush() {
            let message = format!("保存失败，未新建公文：{err}");
            self.project_page.new_doc_error = Some(message.clone());
            self.sidebar_state.status_bar = message.clone();
            return Err(message);
        }
        match project::create_document(&root, &title, SystemTime::now()) {
            Ok(doc_id) => {
                self.project_page.new_doc_open = false;
                self.project_page.new_doc_title.clear();
                self.project_page.new_doc_error = None;
                // 成功后清除可能残留的旧失败提示（例如上一次空白标题被拒）。
                self.sidebar_state.status_bar.clear();
                if let Some(workspace) = self.workspace.as_mut() {
                    workspace.refresh();
                }
                self.refresh_project_page_data();
                self.sync_repo();
                self.sync_shell_project_name();
                self.history_dirty = true;
                self.library.error = None;
                match self.open_document_in_current_project(&doc_id) {
                    Ok(()) => Ok(doc_id),
                    Err(err) => {
                        self.project_page.new_doc_error = Some(err.clone());
                        Err(err)
                    }
                }
            }
            Err(err) => {
                let message = err.to_string();
                self.project_page.new_doc_error = Some(message.clone());
                self.sidebar_state.status_bar = message.clone();
                Err(message)
            }
        }
    }

    /// 从项目库移除一个项目的登记（绝不删除项目文件夹与文件）。
    ///
    /// 与首页行尾移除共用同一编排（S5.4 §3.3.4）：若移除的是当前打开的项目，先 `flush()`
    /// 并尝试移除登记，成功后再关闭当前项目视图回首页；任一写盘失败都保留项目页与登记条目
    /// 并显示带路径 / 原因的错误。
    pub fn remove_project_from_library(&mut self, root: &Path) -> Result<(), String> {
        self.library.error = None;
        let is_current = self
            .workspace
            .as_ref()
            .is_some_and(|workspace| library::paths_match(&workspace.root, root));
        if is_current
            && let Err(err) = self.flush()
        {
            let message = format!("保存失败，未从项目库移除：{err}");
            self.library.error = Some(message.clone());
            self.sidebar_state.status_bar = message.clone();
            return Err(message);
        }
        let summary = self
            .library
            .summaries
            .iter()
            .find(|summary| library::paths_match(&summary.root, root));
        let name = summary
            .map(|summary| summary.name.clone())
            .unwrap_or_else(|| {
                root.file_name()
                    .map(|value| value.to_string_lossy().into_owned())
                    .unwrap_or_else(|| root.display().to_string())
            });
        let broken = summary.is_some_and(|summary| {
            matches!(summary.state, library::ProjectSummaryState::Broken { .. })
        });
        let registry_path = library::registry_path(&self.settings_path);
        match library::remove_project(root, &self.settings_path, &registry_path) {
            Ok(()) => {
                if is_current {
                    let _ = self.back_to_home();
                }
                self.library.error = None;
                self.library.message = Some(if broken {
                    format!(
                        "已从项目库移除「{name}」。只移除了登记，未删除任何项目文件夹和文件；登记路径：{}",
                        root.display()
                    )
                } else {
                    format!(
                        "已从项目库移除「{name}」。只移除了登记，项目文件夹和其中的文件仍保留在原位置：{}",
                        root.display()
                    )
                });
                self.refresh_library_summaries();
                Ok(())
            }
            Err(err) => {
                let message = err.to_string();
                self.library.error = Some(message.clone());
                self.refresh_library_summaries();
                Err(message)
            }
        }
    }

    /// 返回首页项目库：先按现有规则 `flush()`（失败则停留并提示），成功后关闭当前项目视图、
    /// 刷新首页摘要。`last_project` 只影响“上次打开”标记。
    pub fn back_to_home(&mut self) -> Result<(), String> {
        if let Err(err) = self.flush() {
            let message = format!("保存失败，未返回项目库：{err}");
            self.library.error = Some(message.clone());
            self.sidebar_state.status_bar = message.clone();
            return Err(message);
        }
        self.clear_open_project_view();
        self.project_page.rows.clear();
        self.library.error = None;
        self.screen = Screen::Home;
        self.refresh_library_summaries();
        Ok(())
    }

    /// 从写作页返回项目页：先 `flush()`（失败则停留并提示），成功后关闭编辑会话、刷新公文列表
    /// 与生效成文日期缓存。
    pub fn back_to_project(&mut self) -> Result<(), String> {
        if let Err(err) = self.flush() {
            let message = format!("保存失败，未返回项目页：{err}");
            self.library.error = Some(message.clone());
            self.sidebar_state.status_bar = message.clone();
            return Err(message);
        }
        if self.workspace.is_none() {
            self.screen = Screen::Home;
            self.project_page.reset();
            self.refresh_library_summaries();
            let message = "尚未打开项目，已返回项目库".to_owned();
            self.library.error = Some(message.clone());
            return Err(message);
        }
        if let Some(session) = self.editor.as_mut() {
            session.cancel_pending_saves();
        }
        self.editor = None;
        self.editor_ui.find.close();
        self.sidebar_state.selected_doc = None;
        if let Some(workspace) = self.workspace.as_mut() {
            workspace.refresh();
            if let Some(attrs) = self.project_attrs.as_ref() {
                workspace.name = attrs.display_name();
            }
        }
        self.refresh_project_page_data();
        self.history_dirty = true;
        self.settings_overlay.close();
        self.writing_ui.reset();
        self.clear_history_selection();
        self.library.error = None;
        self.screen = Screen::Project;
        Ok(())
    }

    /// 让版本库句柄跟随当前工作区：工作区为空时清空；项目换了才重新打开（`Repository::open`
    /// 只读、不写盘）。读不出时记下原因：提交按钮不可用，状态栏显示。
    fn sync_repo(&mut self) {
        let root = self.workspace.as_ref().map(|ws| ws.root.clone());
        match root {
            None => {
                self.repo = None;
                self.repo_error = None;
            }
            Some(root) => {
                let same = self
                    .repo
                    .as_ref()
                    .is_some_and(|repo| repo.project_root() == root);
                if !same {
                    match Repository::open(&root) {
                        Ok(repo) => {
                            self.repo = Some(repo);
                            self.repo_error = None;
                        }
                        Err(err) => {
                            self.repo = None;
                            self.repo_error = Some(err.to_string());
                        }
                    }
                    self.history_dirty = true;
                }
            }
        }
    }

    /// 让项目级属性草稿跟随当前工作区：工作区为空时清空；打开 / 新建 / 切换项目时从
    /// `project.toml` 读入四个字段（`load_project_meta`）。同一项目不重建，保留正在编辑的
    /// 草稿与防抖计时。
    ///
    /// `project.toml` 读不出时不静默用默认值顶替（否则下一次保存会把默认值写进原文件）：
    /// 草稿标记为不可写（[`ProjectAttrs::unreadable`]），并在状态栏说明原因。
    fn sync_project_attrs(&mut self) {
        let root = self.workspace.as_ref().map(|ws| ws.root.clone());
        match root {
            None => self.project_attrs = None,
            Some(root) => {
                let same = self
                    .project_attrs
                    .as_ref()
                    .is_some_and(|attrs| attrs.root == root);
                if !same {
                    let project_toml = root.join("project.toml");
                    self.project_attrs = Some(match load_project_meta(&project_toml) {
                        Ok(meta) => ProjectAttrs::new(&root, meta),
                        Err(err) => {
                            self.sidebar_state.status_bar = format!(
                                "项目级属性读取失败（{}）：{err}",
                                project_toml.display()
                            );
                            ProjectAttrs::unreadable(&root, err.to_string())
                        }
                    });
                }
            }
        }
    }

    /// 统一落盘正文、文档级属性与项目级属性（S4.5 §3.4），并同步保存后需要刷新的界面状态。
    ///
    /// 落盘成功后取消仍在睡的到点唤醒线程（S4.4 §3.2：排程标记在 `flush()` 时清除）。
    pub fn flush(&mut self) -> Result<FlushOutcome, SaveError> {
        let outcome = attrs::flush_all(&mut self.editor, &mut self.project_attrs)?;
        self.editor_ui.cancel_wake();
        self.apply_flush_outcome(outcome);
        self.history_dirty = true;
        Ok(outcome)
    }

    /// 属性保存成功后刷新界面：项目名称变化刷新左导航顶部项目名；项目级默认 / 文档级标题
    /// 变化刷新公文列表（空标题公文按 [`crate::project::load_effective_meta`] 仍列为正常条目）；
    /// 生效属性与校验重算已由会话的 reload 完成。
    fn apply_flush_outcome(&mut self, outcome: FlushOutcome) {
        if outcome.project_meta_saved {
            let name = self.project_attrs.as_ref().map(ProjectAttrs::display_name);
            if let Some(name) = name {
                if let Some(workspace) = self.workspace.as_mut() {
                    workspace.name = name;
                    workspace.refresh();
                }
            }
            // 保存成功后重新读取项目页头部 / 公文列表（默认成文日期可能改变生效日期），
            // 并刷新首页摘要与标签筛选（S5.4 §3.3.3）。保存失败时不会走到这里。
            self.refresh_project_page_data();
            self.refresh_library_summaries();
        } else if outcome.doc_meta_saved {
            if let Some(workspace) = self.workspace.as_mut() {
                workspace.refresh();
            }
            self.refresh_project_page_data();
        }
        self.sync_shell_project_name();
    }

    /// 让编辑会话跟随当前选中的公文：选中变化时先统一 `flush()` 正文与两类属性
    /// （S4.4 §3.6、S4.5 §3.4：失败则不切换并显示原因），成功后再从磁盘 `project::load`
    /// 整体载入新公文（S4.3 §3.2）；未选中时先落盘再关闭会话。
    pub fn sync_editor_with_selection(&mut self) {
        let Some(workspace) = self.workspace.as_ref() else {
            self.editor = None;
            self.editor_ui.find.close();
            return;
        };
        let root = workspace.root.clone();
        let project_toml = root.join("project.toml");
        let Some(doc_id) = self.sidebar_state.selected_doc.clone() else {
            if self.editor.is_some() {
                if let Err(err) = self.flush() {
                    self.sidebar_state.status_bar = format!("保存失败，未关闭公文：{err}");
                    return;
                }
            }
            self.editor = None;
            self.editor_ui.find.close();
            return;
        };
        if let Some(session) = self.editor.as_ref() {
            if session.project_toml == project_toml && session.doc_id == doc_id {
                return;
            }
        }
        if self.editor.is_some() {
            let same_project = self
                .editor
                .as_ref()
                .is_some_and(|session| session.project_toml == project_toml);
            if let Err(err) = self.flush() {
                if same_project {
                    let old_id = self.editor.as_ref().map(|session| session.doc_id.clone());
                    self.sidebar_state.selected_doc = old_id;
                }
                self.sidebar_state.status_bar = format!("保存失败，未切换公文：{err}");
                return;
            }
        }
        match project::load(&root, &doc_id) {
            Ok(document) => {
                let mut session = EditorSession::new(document);
                session.draft.set_spec(self.editor_spec.clone());
                self.editor = Some(session);
                self.editor_ui.find.close();
                self.clear_history_selection();
                self.history_dirty = true;
            }
            Err(err) => {
                self.editor = None;
                self.clear_history_selection();
                self.sidebar_state.status_bar = format!("打开公文失败：{err}");
                self.history_dirty = true;
            }
        }
    }

    /// 每帧渲染前处理三类保存目标的到点自动保存与排程标记过期（S4.4 §3.2、S4.5 §3.2 §3.3）。
    ///
    /// 放在 `show_shell` 之前：这样到点落盘后同一帧的顶栏就能显示“已保存”/“保存失败”，
    /// 属性落盘后的生效属性与校验也在同一帧刷新。
    fn tick_autosave(&mut self) {
        let now = Instant::now();
        if let Some(due) = self.editor_ui.wake_due
            && now >= due
        {
            self.editor_ui.wake_due = None;
        }
        let mut outcome = FlushOutcome::default();
        let mut saved = false;
        if let Some(session) = self.editor.as_mut() {
            if matches!(session.save_if_due(now), Some(Ok(()))) {
                saved = true;
            }
            if matches!(session.save_meta_if_due(now), Some(Ok(()))) {
                outcome.doc_meta_saved = true;
            }
        }
        if let Some(attrs) = self.project_attrs.as_mut() {
            if matches!(attrs.save_if_due(now), Some(Ok(()))) {
                outcome.project_meta_saved = true;
            }
        }
        if outcome.doc_meta_saved || outcome.project_meta_saved {
            if outcome.project_meta_saved {
                if let Some(session) = self.editor.as_mut() {
                    session.reload_effective_meta();
                }
            }
            self.apply_flush_outcome(outcome);
        }
        if saved || outcome.doc_meta_saved || outcome.project_meta_saved {
            // 落盘之后工作区与最新提交的关系可能变了：重算一次并缓存（S4.6 §3.2）。
            self.history_dirty = true;
        }
    }

    /// 重新读取历史列表与“工作区与最新提交是否不同”（S4.6 §3.1 的刷新时机）。
    ///
    /// 只在打开项目、切换公文、落盘、提交 / 标签 / 回滚 / 清除历史之后调用，不每帧读盘。
    /// 版本库句柄每次都重新 `Repository::open`（只读、一次元数据检查）：`.dnx/` 被删或损坏时
    /// 立刻变成“读不出”，提交按钮随之不可用，而不是把“没有提交”误判成“有改动可提交”。
    pub fn refresh_history(&mut self) {
        self.history_dirty = false;
        self.history_snapshot = HistorySnapshot::default();
        self.workspace_changes = None;
        self.workspace_changes_error = None;
        let Some(session) = self.editor.as_ref() else {
            self.clear_history_selection();
            return;
        };
        if let Some(root) = self.workspace.as_ref().map(|ws| ws.root.clone()) {
            match Repository::open(&root) {
                Ok(repo) => {
                    self.repo = Some(repo);
                    self.repo_error = None;
                }
                Err(err) => {
                    self.repo = None;
                    self.repo_error = Some(err.to_string());
                }
            }
        }
        let Some(repo) = self.repo.as_ref() else {
            let reason = self
                .repo_error
                .clone()
                .unwrap_or_else(|| "版本库不可用".to_owned());
            self.history_snapshot.error = Some(reason.clone());
            self.workspace_changes_error = Some(reason);
            return;
        };
        self.history_snapshot = history::snapshot(repo, &session.doc_id);
        match history::has_changes(repo, &session.doc_id, &session.doc_dir) {
            Ok(changed) => self.workspace_changes = Some(changed),
            Err(err) => self.workspace_changes_error = Some(err.to_string()),
        }
        // 历史读不出或选中的提交已不在历史里（清除历史之后）：清掉选中、diff 与全文缓存，
        // 历史面板不可打开（S5.6 §3.5）。
        if self.history_snapshot.error.is_some()
            || self.history_ui.selected.is_some_and(|selected| {
                !self
                    .history_snapshot
                    .commits
                    .iter()
                    .any(|record| record.id == selected)
            })
        {
            self.clear_history_selection();
        }
    }

    /// 顶栏“提交”按钮是否可用与不可用原因。
    ///
    /// 每帧只读缓存与防抖状态，不扫盘：有未落盘的改动时视为可用（提交时会先 `flush()`）；
    /// 否则看缓存的 `has_changes`；版本库读不出 / 损坏时不可用并给出原因。
    pub fn commit_button_state(&self) -> (bool, Option<String>) {
        let Some(session) = self.editor.as_ref() else {
            return (false, None);
        };
        if session.save_state().is_dirty() || session.meta_save_state().is_dirty() {
            return (true, None);
        }
        if let Some(changed) = self.workspace_changes {
            return (changed, None);
        }
        let reason = self
            .workspace_changes_error
            .clone()
            .or_else(|| self.repo_error.clone())
            .unwrap_or_else(|| "版本库不可用".to_owned());
        (false, Some(reason))
    }

    /// 工作区与最新提交是否不同（回滚前是否需要确认）。
    pub fn workspace_dirty(&self) -> bool {
        let Some(session) = self.editor.as_ref() else {
            return false;
        };
        session.save_state().is_dirty()
            || session.meta_save_state().is_dirty()
            || self.workspace_changes.unwrap_or(false)
    }

    /// 清空当前选中提交、diff 与历史全文缓存并关闭历史面板（切换公文 / 清除历史 /
    /// 历史读不出时调用）；不改变历史栏展开状态。
    fn clear_history_selection(&mut self) {
        self.history_ui.selected = None;
        self.history_ui.diff = None;
        self.history_ui.diff_error = None;
        self.history_ui.export_font_block = None;
        self.writing_ui.clear_history_cache();
    }

    /// 执行历史栏 / 历史面板一帧收集到的操作请求。
    fn handle_history_request(&mut self, request: HistoryRequest) {
        match request {
            HistoryRequest::Select(commit) => self.select_commit(commit),
            HistoryRequest::Commit { message } => self.do_commit(message),
            HistoryRequest::CreateTag { name } => {
                if let Some(commit) = self.history_ui.selected {
                    self.do_create_tag(name, commit);
                }
            }
            HistoryRequest::DeleteTag { name } => self.do_delete_tag(name),
            HistoryRequest::Rollback { commit, force } => self.do_rollback(commit, force),
            HistoryRequest::Purge { delete_workspace } => self.do_purge(delete_workspace),
            HistoryRequest::ExportVersion { commit } => self.begin_version_export(commit),
            HistoryRequest::OpenFontSettings => {
                // 历史面板“去配置字体”：关闭历史面板，由顶层打开设置 → 字体（S5.8 §3.4）。
                self.writing_ui.close_history_panel();
                self.history_ui.export_font_block = None;
                self.open_settings_at(SettingsSection::Fonts);
            }
            HistoryRequest::LoadFullText => self.load_full_text(),
            HistoryRequest::RemoveLockAndRetry => self.do_remove_lock_and_retry(),
            HistoryRequest::Refresh => self.history_dirty = true,
        }
    }

    /// 历史版本另存的预检与启动（S5.8 §3.4）：在设置 `pending_version_save`（弹保存路径
    /// 对话框）**之前**读盘检查字体配置；阻塞时把原因写进历史面板消息并提供“去配置字体”，
    /// 不弹保存框、不检出历史版本。
    fn begin_version_export(&mut self, commit: ObjectId) {
        if let Some(reason) = crate::export::font_block_reason(&self.fonts_toml_path) {
            self.history_ui.message = Some(reason.clone());
            self.history_ui.export_font_block = Some(reason);
            return;
        }
        self.history_ui.export_font_block = None;
        self.pending_version_save = Some(commit);
    }

    /// 选中一条提交：加载/刷新 diff、重置全文缓存并打开历史悬浮面板（只读，不加锁）。
    /// 若当前详情页停在“全文”，按需读取该提交的历史正文（S5.6 §3.1 §3.3）。
    fn select_commit(&mut self, commit: ObjectId) {
        self.history_ui.selected = Some(commit);
        self.history_ui.diff = None;
        self.history_ui.diff_error = None;
        self.writing_ui.full_text = None;
        self.writing_ui.full_text_error = None;
        self.writing_ui.history_panel_open = true;
        let Some(repo) = self.repo.as_ref() else {
            return;
        };
        match history::diff_commit(repo, commit) {
            Ok(diff) => self.history_ui.diff = Some(diff),
            Err(err) => self.history_ui.diff_error = Some(err.to_string()),
        }
        if self.writing_ui.history_panel_tab == history_panel::HistoryPanelTab::Full {
            self.load_full_text();
        }
    }

    /// 按需只读读取当前选中提交的历史正文全文，按选中提交缓存（S5.6 §3.1 §3.3）：
    /// 已成功或已失败都直接复用缓存，不每帧读对象库；结果不修改编辑缓冲区。
    fn load_full_text(&mut self) {
        if self.writing_ui.full_text.is_some() || self.writing_ui.full_text_error.is_some() {
            return;
        }
        let Some(selected) = self.history_ui.selected else {
            return;
        };
        let Some(repo) = self.repo.clone() else {
            let reason = self
                .repo_error
                .clone()
                .unwrap_or_else(|| "版本库不可用".to_owned());
            self.writing_ui.full_text_error = Some(reason);
            return;
        };
        match history::commit_body(&repo, selected) {
            Ok(text) => self.writing_ui.full_text = Some(text),
            Err(err) => self.writing_ui.full_text_error = Some(err.to_string()),
        }
    }

    /// 写操作失败时的统一处理：写锁被占用则弹锁提示（记下待重做的操作），否则原样显示原因。
    fn report_history_error(&mut self, op: PendingOp, err: &HistoryError) {
        if let Some(info) = err.locked() {
            self.history_ui.lock = Some(inspector::LockPrompt {
                pid: info.pid,
                timestamp: info.timestamp,
                retry: op,
            });
        } else {
            self.history_ui.message = Some(err.to_string());
        }
        self.history_dirty = true;
    }

    fn current_doc(&self) -> Option<(Repository, String, std::path::PathBuf)> {
        let repo = self.repo.clone()?;
        let session = self.editor.as_ref()?;
        Some((repo, session.doc_id.clone(), session.doc_dir.clone()))
    }

    /// 提交当前公文：先统一 `flush()`（失败不提交），再提交（S4.6 §3.2）。
    fn do_commit(&mut self, message: String) {
        let op = PendingOp::Commit {
            message: message.clone(),
        };
        let Some((repo, doc_id, doc_dir)) = self.current_doc() else {
            return;
        };
        let result = {
            let mut flush = || self.flush().map(|_| ());
            history::commit(&mut flush, &repo, &doc_id, &doc_dir, &message)
        };
        match result {
            Ok(record) => {
                self.history_ui.commit_message.clear();
                self.history_ui.commit_error = None;
                self.history_ui.commit_close = true;
                self.history_ui.message = Some(format!(
                    "已提交 {}（资源 {} 个）",
                    &record.id.to_hex()[..8],
                    record.commit.assets.len()
                ));
                self.history_dirty = true;
            }
            Err(err) if err.is_nothing_to_commit() => {
                self.history_ui.commit_error = Some("没有需要提交的改动".to_owned());
                self.history_ui.commit_reopen = true;
                self.history_dirty = true;
            }
            Err(err) => {
                if let Some(info) = err.locked() {
                    self.history_ui.lock = Some(inspector::LockPrompt {
                        pid: info.pid,
                        timestamp: info.timestamp,
                        retry: op,
                    });
                } else {
                    self.history_ui.commit_error = Some(err.to_string());
                    self.history_ui.commit_reopen = true;
                }
                self.history_dirty = true;
            }
        }
    }

    /// 给某个提交打标签（标签只属于这份公文；库层的拒绝原因原样显示）。
    fn do_create_tag(&mut self, name: String, commit: ObjectId) {
        let op = PendingOp::CreateTag {
            name: name.clone(),
            commit,
        };
        let Some((repo, doc_id, _)) = self.current_doc() else {
            return;
        };
        match history::create_tag(&repo, &doc_id, &name, commit) {
            Ok(()) => {
                self.history_ui.tag_input.clear();
                self.history_ui.message = Some(format!(
                    "已创建标签 {name} → {}",
                    &commit.to_hex()[..8]
                ));
                self.history_dirty = true;
            }
            Err(err) => self.report_history_error(op, &HistoryError::Vcs(err)),
        }
    }

    /// 删除标签（已确认）。
    fn do_delete_tag(&mut self, name: String) {
        let op = PendingOp::DeleteTag { name: name.clone() };
        let Some((repo, doc_id, _)) = self.current_doc() else {
            return;
        };
        match history::delete_tag(&repo, &doc_id, &name) {
            Ok(()) => {
                self.history_ui.message = Some(format!("已删除标签 {name}"));
                self.history_dirty = true;
            }
            Err(err) => self.report_history_error(op, &HistoryError::Vcs(err)),
        }
    }

    /// 回滚到某个提交：先 `flush()`（失败不回滚），回滚成功后按磁盘重载会话（S4.6 §3.3）。
    fn do_rollback(&mut self, commit: ObjectId, force: bool) {
        let op = PendingOp::Rollback { commit, force };
        let Some((repo, doc_id, doc_dir)) = self.current_doc() else {
            return;
        };
        let result = {
            let mut flush = || self.flush().map(|_| ());
            history::checkout(&mut flush, &repo, &doc_id, &doc_dir, commit, force)
        };
        match result {
            Ok(report) => {
                // 取消旧会话上所有未到期的防抖，再按磁盘重载：迟到的保存不会把回滚前的
                // 缓冲区或属性草稿写回去。
                if let Some(session) = self.editor.as_mut() {
                    session.cancel_pending_saves();
                }
                let root = self.workspace.as_ref().map(|ws| ws.root.clone());
                match root
                    .as_deref()
                    .map(|root| history::reload_session(root, &doc_id))
                {
                    Some(Ok(session)) => {
                        self.editor = Some(session);
                        self.editor_ui.find.close();
                    }
                    Some(Err(err)) => {
                        self.editor = None;
                        self.sidebar_state.status_bar = format!("回滚后重新载入公文失败：{err}");
                    }
                    None => self.editor = None,
                }
                if let Some(workspace) = self.workspace.as_mut() {
                    workspace.refresh();
                }
                self.history_ui.message = Some(format!(
                    "已回滚到 {}（写回资源 {} 个，删除多余资源 {} 个）",
                    &commit.to_hex()[..8],
                    report.written_assets,
                    report.removed_assets
                ));
                // 回滚成功：关闭历史悬浮面板、保留历史栏并刷新其列表（S5.6 §3.3）。
                self.writing_ui.close_history_panel();
                self.history_dirty = true;
            }
            Err(err) => self.report_history_error(op, &err),
        }
    }

    /// 彻底清除历史（两次确认都通过后才执行）。
    fn do_purge(&mut self, delete_workspace: bool) {
        let op = PendingOp::Purge { delete_workspace };
        let Some((repo, doc_id, _)) = self.current_doc() else {
            return;
        };
        match history::purge(&repo, &doc_id, delete_workspace) {
            Ok(report) => {
                let mut message = format!(
                    "已清除历史：ref {}，标签 {} 个；清理提交 {} 个、对象 {} 个，释放 {} 字节；工作区公文目录：{}",
                    if report.removed_ref {
                        "已删除"
                    } else {
                        "原本就没有"
                    },
                    report.removed_tags,
                    report.gc.removed_commits,
                    report.gc.removed_blobs,
                    report.gc.freed_bytes,
                    if report.deleted_workspace {
                        "已删除"
                    } else {
                        "未删除"
                    },
                );
                if report.retained_shared_blobs.is_empty() {
                    message.push_str("；没有因为别的公文还在用而保留的对象");
                } else {
                    message.push_str(&format!(
                        "；以下 {} 个对象因为别的公文还在用而保留：",
                        report.retained_shared_blobs.len()
                    ));
                    for id in &report.retained_shared_blobs {
                        message.push_str(&format!("\n  {id}"));
                    }
                }
                self.history_ui.message = Some(message);
                self.clear_history_selection();
                if delete_workspace {
                    // 回到“没有打开公文”：丢弃会话，未到期的防抖随之作废。
                    if let Some(session) = self.editor.as_mut() {
                        session.cancel_pending_saves();
                    }
                    self.editor = None;
                    self.sidebar_state.selected_doc = None;
                    self.editor_ui.find.close();
                }
                if let Some(workspace) = self.workspace.as_mut() {
                    workspace.refresh();
                }
                self.history_dirty = true;
                if delete_workspace {
                    // 勾选删除工作区：直接回到项目页并刷新公文列表（S5.6 §3.3）。
                    let _ = self.back_to_project();
                    self.refresh_history();
                }
            }
            Err(err) => self.report_history_error(op, &HistoryError::Vcs(err)),
        }
    }

    /// 移除遗留的锁并重做刚才被锁打断的操作（用户已二次确认，S4.6 §3.5）。
    fn do_remove_lock_and_retry(&mut self) {
        let Some(prompt) = self.history_ui.lock.clone() else {
            return;
        };
        let Some(repo) = self.repo.clone() else {
            return;
        };
        match history::force_remove_lock(&repo) {
            Ok(_) => {
                self.history_ui.lock = None;
                match prompt.retry {
                    PendingOp::Commit { message } => self.do_commit(message),
                    PendingOp::CreateTag { name, commit } => self.do_create_tag(name, commit),
                    PendingOp::DeleteTag { name } => self.do_delete_tag(name),
                    PendingOp::Rollback { commit, force } => self.do_rollback(commit, force),
                    PendingOp::Purge { delete_workspace } => self.do_purge(delete_workspace),
                }
            }
            Err(err) => {
                self.history_ui.message = Some(err.to_string());
            }
        }
    }

    // -----------------------------------------------------------------------
    // 导出（S4.7）
    // -----------------------------------------------------------------------

    /// 当前生效的公文标题（文档级优先，否则项目级默认）。
    fn effective_title(&self) -> String {
        let project_meta = self
            .project_attrs
            .as_ref()
            .map(|attrs| attrs.meta.clone())
            .unwrap_or_default();
        self.editor
            .as_ref()
            .map(|session| inspector::effective_title(&session.doc_meta, &project_meta))
            .unwrap_or_default()
    }

    /// 当前公文导出的输入（全部来自磁盘；没有选中公文时为 `None`）。
    fn export_inputs(&self) -> Option<ExportInputs> {
        let session = self.editor.as_ref()?;
        Some(ExportInputs {
            body: crate::autosave::body_path(&session.doc_dir),
            doc_meta: crate::autosave::doc_meta_path(&session.doc_dir),
            project_toml: session.project_toml.clone(),
            fonts_toml: self.fonts_toml_path.clone(),
            doc_dir: session.doc_dir.clone(),
            template: self.export_ui.selected.clone(),
            template_dir: self.template_dir.clone(),
        })
    }

    /// 把 `current_template` 应用到编辑器实时校验（`Spec` + 覆盖后的 `FontSet`）：
    /// 模板不合法时回落内置默认模板；模板切换强制下一次重算（《界面与交互规范》§3）。
    pub fn apply_template_selection(&mut self) {
        let Some(base_fonts) = self.font_state.fonts() else {
            // 无可用字体：实时校验用内置标准参数、不引入替代字体集；仍要让切换模板与
            // 属性保存后的失效路径生效（S5.8 §3.2），编辑器按当前缓冲区重算非字体校验。
            self.editor_spec = Spec::standard();
            self.editor_fonts = None;
            if let Some(session) = self.editor.as_mut() {
                session.draft.set_spec(Spec::standard());
                session.draft.invalidate();
            }
            return;
        };
        let template: Template = match &self.current_template {
            TemplateChoice::Builtin => Template::default(),
            TemplateChoice::Named(name) => {
                let loaded = template_path(&self.template_dir, name)
                    .map_err(|_| ())
                    .and_then(|path| load_template(&path).map_err(|_| ()));
                match loaded {
                    Ok(t) if validate_template(&t).is_empty() => t,
                    _ => Template::default(),
                }
            }
        };
        let (spec, families) = to_spec(&template, base_fonts);
        let effective_fonts = base_fonts.with_family_overrides(&families).ok();
        self.editor_spec = spec.clone();
        self.editor_fonts = effective_fonts;
        if let Some(session) = self.editor.as_mut() {
            session.draft.set_spec(spec);
            session.draft.invalidate();
        }
    }

    /// 重新读取设置悬浮面板模板库子页的列表（打开子页与每次写盘 / 重命名 / 删除后调用，不缓存）。
    pub fn refresh_templates_library(&mut self) {
        self.templates_ui.items = crate::export::template_library_list(&self.template_dir);
        self.templates_ui.default_template = self.settings.default_template.clone();
        self.templates_ui.refreshed_once = true;
    }

    /// 执行设置悬浮面板模板库子页收集到的请求。
    fn handle_template_request(&mut self, request: inspector::TemplateRequest) {
        use inspector::TemplateRequest as R;
        match request {
            R::OpenSubpage => self.refresh_templates_library(),
            R::BeginNew => {
                self.templates_ui.open_name_dialog(
                    inspector::NameDialogMode::New,
                    String::new(),
                );
            }
            R::BeginSaveAs => {
                if self.templates_ui.form.is_some() {
                    self.templates_ui.open_name_dialog(
                        inspector::NameDialogMode::SaveAs,
                        String::new(),
                    );
                } else {
                    self.templates_ui.message = Some("请先点“编辑”或“新建”打开一个模板表单，再另存为。".to_owned());
                }
            }
            R::BeginRename { name } => {
                self.templates_ui.open_name_dialog(
                    inspector::NameDialogMode::Rename { old_name: name.clone() },
                    name,
                );
            }
            R::SubmitNameDialog => self.submit_template_name_dialog(),
            R::BeginDelete { name } => {
                self.templates_ui.delete_target = Some(name);
                self.templates_ui.open_delete_dialog = true;
            }
            R::ConfirmDelete { name } => {
                self.templates_ui.delete_target = None;
                match crate::export::delete_template(&self.template_dir, &self.settings_path, &name) {
                    Ok(default_template) => {
                        self.on_default_template_written(default_template);
                        self.templates_ui.errors.clear();
                        self.templates_ui.message = Some(format!("已删除模板「{name}」。"));
                        if self.templates_ui.form_target.as_deref() == Some(name.as_str()) {
                            self.templates_ui.close_form();
                        }
                        self.refresh_templates_library();
                    }
                    Err(err) => {
                        self.templates_ui.message = Some(err.to_string());
                    }
                }
            }
            R::SetDefault { choice } => {
                match crate::export::set_default_template(
                    &self.template_dir,
                    &self.settings_path,
                    &choice,
                ) {
                    Ok(default_template) => {
                        self.on_default_template_written(default_template);
                        self.templates_ui.message =
                            Some(format!("已把导出默认模板设为「{}」。", choice.label()));
                        self.templates_ui.errors.clear();
                        self.refresh_templates_library();
                    }
                    Err(err) => {
                        self.templates_ui.message = Some(err.to_string());
                    }
                }
            }
            R::EditItem { name } => {
                let found = self
                    .templates_ui
                    .items
                    .iter()
                    .find(|item| item.name == name)
                    .cloned();
                if let Some(item) = found {
                    let target_path = crate::export::template_path_checked(&self.template_dir, &name);
                    self.templates_ui.start_edit_item(&item, target_path);
                }
            }
            R::SaveForm => self.save_current_template_form(),
        }
    }

    fn submit_template_name_dialog(&mut self) {
        let Some(dialog) = self.templates_ui.name_dialog.as_ref() else {
            return;
        };
        let mode = dialog.mode.clone();
        let name = dialog.name.trim().to_owned();
        match &mode {
            inspector::NameDialogMode::New => {
                match crate::export::prepare_new_template(&self.template_dir, &name) {
                    Ok(mut form) => {
                        form.target_name = Some(name.clone());
                        form.is_new = true;
                        self.templates_ui.close_name_dialog();
                        self.templates_ui.errors.clear();
                        self.templates_ui.message = None;
                        self.templates_ui.form_message = Some(
                            "新模板尚未写盘：修改字段后点“保存”才会创建文件。".to_owned(),
                        );
                        self.templates_ui.form_target = Some(name);
                        self.templates_ui.form_target_path = None;
                        self.templates_ui.form = Some(form);
                    }
                    Err(err) => self.templates_ui.set_name_dialog_error(err.to_string()),
                }
            }
            inspector::NameDialogMode::SaveAs => {
                let Some(form) = self.templates_ui.form.clone() else {
                    self.templates_ui.set_name_dialog_error("当前没有可另存的表单。".to_owned());
                    return;
                };
                match crate::export::save_as_template(&self.template_dir, &name, &form) {
                    Ok(_) => {
                        self.templates_ui.close_name_dialog();
                        self.templates_ui.errors.clear();
                        self.templates_ui.message = Some(format!("已另存为模板「{name}」。"));
                        self.refresh_templates_library();
                        self.refresh_export_templates_options_only();
                        if let Some(item) = self
                            .templates_ui
                            .items
                            .iter()
                            .find(|i| i.name == name)
                            .cloned()
                        {
                            let target_path =
                                crate::export::template_path_checked(&self.template_dir, &name);
                            self.templates_ui.start_edit_item(&item, target_path);
                            self.templates_ui.message = Some(format!("已另存为模板「{name}」。"));
                        }
                    }
                    Err(err) => self.templates_ui.set_name_dialog_error(err.to_string()),
                }
            }
            inspector::NameDialogMode::Rename { old_name } => {
                match crate::export::rename_template(
                    &self.template_dir,
                    &self.settings_path,
                    old_name,
                    &name,
                ) {
                    Ok(outcome) => {
                        self.templates_ui.close_name_dialog();
                        self.templates_ui.errors.clear();
                        let was_current = self.templates_ui.form_target.as_deref() == Some(old_name.as_str());
                        let was_active = self.current_template == TemplateChoice::Named(old_name.clone());
                        if was_current {
                            self.templates_ui.form_target = Some(outcome.new_name.clone());
                            self.templates_ui.form_target_path =
                                crate::export::template_path_checked(&self.template_dir, &outcome.new_name);
                        }
                        self.settings.default_template = outcome.default_template;
                        self.templates_ui.default_template = self.settings.default_template.clone();
                        if was_active {
                            self.current_template = TemplateChoice::Named(outcome.new_name.clone());
                            self.apply_template_selection();
                        }
                        self.refresh_export_templates_options_only();
                        self.refresh_templates_library();
                        self.templates_ui.message =
                            Some(format!("已把「{old_name}」重命名为「{name}」。"));
                    }
                    Err(err) => self.templates_ui.set_name_dialog_error(err.to_string()),
                }
            }
        }
    }

    fn save_current_template_form(&mut self) {
        let Some(form) = self.templates_ui.form.as_ref() else {
            return;
        };
        let name = self
            .templates_ui
            .form_target
            .clone()
            .unwrap_or_else(|| form.target_name.clone().unwrap_or_default());
        let name = name.trim().to_owned();
        let result = if form.is_new {
            crate::export::create_template(&self.template_dir, &name, form)
        } else {
            match &self.templates_ui.form_target_path {
                Some(path) => crate::export::save_existing_template(path, form),
                None => crate::export::create_template(&self.template_dir, &name, form),
            }
        };
        match result {
            Ok(template) => {
                self.templates_ui.errors.clear();
                self.templates_ui.form_message = None;
                self.templates_ui.message = Some(format!("模板「{name}」已保存。"));
                let mut fresh = TemplateForm::from_template(&template);
                fresh.target_name = Some(name.clone());
                let target_path = crate::export::template_path_checked(&self.template_dir, &name);
                fresh.target_path = target_path.clone();
                fresh.is_new = false;
                self.templates_ui.form = Some(fresh);
                self.templates_ui.form_target = Some(name.clone());
                self.templates_ui.form_target_path = target_path;
                self.refresh_templates_library();
                self.refresh_export_templates_options_only();
                if self.current_template == TemplateChoice::Named(name) {
                    self.apply_template_selection();
                }
            }
            Err(err) => {
                self.templates_ui.errors = vec![err.to_string()];
                if let crate::export::TemplateOpError::Validation(list) = &err {
                    self.templates_ui.errors = list.iter().map(ToString::to_string).collect();
                }
                self.templates_ui.form_message = None;
            }
        }
    }

    fn on_default_template_written(&mut self, default_template: Option<String>) {
        self.settings.default_template = default_template;
        self.templates_ui.default_template = self.settings.default_template.clone();
        self.reload_current_template_from_default();
    }

    fn reload_current_template_from_default(&mut self) {
        self.current_template = crate::export::resolve_template(
            self.settings.default_template.as_deref(),
            &self.template_dir,
        );
        self.export_ui.selected = self.current_template.clone();
        self.apply_template_selection();
        self.refresh_export_templates_options_only();
    }

    /// 只刷新导出下拉的选项列表，不改当前选中项（模板写盘 / 重命名 / 删除后用）。
    fn refresh_export_templates_options_only(&mut self) {
        let mut options = vec![TemplateOption {
            choice: TemplateChoice::Builtin,
            label: TemplateChoice::Builtin.label(),
            selectable: true,
        }];
        let entries = crate::export::list_templates(&self.template_dir);
        let (valid, invalid): (Vec<_>, Vec<_>) =
            entries.into_iter().partition(|entry| entry.is_valid());
        options.extend(valid.into_iter().map(|entry| TemplateOption {
            choice: entry.choice.clone(),
            label: entry.label(),
            selectable: true,
        }));
        options.extend(invalid.into_iter().map(|entry| TemplateOption {
            choice: entry.choice.clone(),
            label: entry.label(),
            selectable: false,
        }));
        self.export_ui.options = options;
    }

    /// 列出模板库并按 §3.1 的规则选默认模板：内置默认模板在前，通过校验的自定义模板
    /// 紧随其后，不合法的列在末尾且不可选；`ui.toml` 的 `default_template` 指向的模板
    /// 存在但不合法时**不悄悄换回默认**（选中它，由校验按 C-73 拒绝并说明原因）。
    fn refresh_export_templates(&mut self) {
        let mut options = vec![TemplateOption {
            choice: TemplateChoice::Builtin,
            label: TemplateChoice::Builtin.label(),
            selectable: true,
        }];
        let entries = crate::export::list_templates(&self.template_dir);
        let (valid, invalid): (Vec<_>, Vec<_>) =
            entries.into_iter().partition(|entry| entry.is_valid());
        options.extend(valid.into_iter().map(|entry| TemplateOption {
            choice: entry.choice.clone(),
            label: entry.label(),
            selectable: true,
        }));
        options.extend(invalid.into_iter().map(|entry| TemplateOption {
            choice: entry.choice.clone(),
            label: entry.label(),
            selectable: false,
        }));
        self.export_ui.options = options;
        self.export_ui.selected = self.current_template.clone();
    }

    /// 跑一次只读校验（不落盘、不写任何文件），结果放进导出对话框。
    fn refresh_export_check(&mut self) {
        let Some(inputs) = self.export_inputs() else {
            self.export_ui.check = None;
            self.export_ui.check_error = Some("尚未选中公文".to_owned());
            return;
        };
        match crate::export::check(&inputs) {
            Ok(check) => {
                self.export_ui.check = Some(check);
                self.export_ui.check_error = None;
            }
            Err(err) => {
                self.export_ui.check = None;
                self.export_ui.check_error = Some(err.to_string());
            }
        }
    }

    /// 打开导出对话框：列模板、按规则选默认模板，并立即跑一次校验显示计数。
    fn open_export_dialog(&mut self) {
        self.export_ui.message = None;
        self.refresh_export_templates();
        self.refresh_export_check();
    }

    /// 执行导出对话框一帧收集到的请求。
    fn handle_export_request(&mut self, request: ExportRequest) {
        match request {
            ExportRequest::SelectTemplate(choice) => {
                self.export_ui.selected = choice.clone();
                self.current_template = choice;
                self.apply_template_selection();
                self.refresh_export_check();
            }
            ExportRequest::OpenFontSettings => {
                // 导出对话框“去配置字体”：关闭导出对话框并由顶层打开设置 → 字体（S5.8 §3.4）。
                self.export_ui.message = None;
                self.export_ui.close_requested = true;
                self.open_settings_at(SettingsSection::Fonts);
            }
            ExportRequest::Export => {
                // 再跑一次校验（对话框开着时正文可能又变了）：先落盘再校验，通过才选路径。
                let Some(inputs) = self.export_inputs() else {
                    self.export_ui.check = None;
                    self.export_ui.check_error = Some("尚未选中公文".to_owned());
                    return;
                };
                let result = {
                    let mut flush = || self.flush().map(|_| ());
                    crate::export::check_flushed(&mut flush, &inputs)
                };
                match result {
                    Ok(check) if check.can_export => {
                        self.export_ui.check = Some(check);
                        self.export_ui.check_error = None;
                        self.export_ui.message = None;
                        // 默认文件名取**当前生效的公文标题** + `.docx`（S4.7 §3.2）；顶层把它
                        // 原样交给 `FileDialog::save_file().file_name(..)`。
                        self.export_ui.save_default_name =
                            Some(crate::export::default_file_name(&self.effective_title()));
                        self.pending_export_save = true;
                    }
                    Ok(check) => {
                        self.export_ui.check = Some(check);
                        self.export_ui.check_error = None;
                        self.export_ui.message =
                            Some("校验未通过，已刷新清单；没有写出任何文件。".to_owned());
                    }
                    Err(err) => {
                        self.export_ui.check = None;
                        self.export_ui.check_error = Some(err.to_string());
                    }
                }
            }
        }
    }

    /// 当前公文导出到作者选好的路径（界面层文件对话框回调与离屏测试都走这一条）。
    pub fn handle_export_save_result(&mut self, target: &Path) {
        let Some(inputs) = self.export_inputs() else {
            self.export_ui.message = Some("尚未选中公文".to_owned());
            return;
        };
        let result = {
            let mut flush = || self.flush().map(|_| ());
            crate::export::export(&mut flush, &inputs)
        };
        self.finish_export(result, target, false);
    }

    /// 历史版本另存到作者选好的路径（S4.7 §3.4）。
    pub fn handle_version_save_result(&mut self, target: &Path) {
        let Some(commit) = self.awaiting_version_export.take() else {
            return;
        };
        let Some(repo) = self.repo.clone() else {
            self.history_ui.message = Some("版本库不可用，无法另存历史版本".to_owned());
            return;
        };
        let Some(project_toml) = self
            .workspace
            .as_ref()
            .map(|ws| ws.root.join("project.toml"))
        else {
            self.history_ui.message = Some("尚未打开项目".to_owned());
            return;
        };
        // 历史版本导出用的是**当前**的 `project.toml`：先把未落盘的改动落盘。
        if let Err(err) = self.flush() {
            let reason = format!("保存失败，未另存历史版本：{err}");
            self.history_ui.message = Some(reason.clone());
            self.sidebar_state.status_bar = reason;
            return;
        }
        // 拿到目标路径后再防御一次（S5.8 §3.4）：字体在弹框期间失效时不检出、不写文件。
        if let Some(reason) = crate::export::font_block_reason(&self.fonts_toml_path) {
            self.history_ui.message = Some(reason.clone());
            self.history_ui.export_font_block = Some(reason);
            self.sidebar_state.status_bar =
                "字体配置不可用，未另存历史版本；请到设置 → 字体配置 处理。".to_owned();
            return;
        }
        let inputs = VersionExportInputs {
            commit,
            target: target.to_path_buf(),
            project_toml,
            fonts_toml: self.fonts_toml_path.clone(),
            // 历史版本按**当前选中的模板**导出（模板不进快照，C-74）。
            template: self.current_template.clone(),
            template_dir: self.template_dir.clone(),
        };
        let result = crate::export::export_version(&repo, &inputs);
        self.finish_export(result, target, true);
    }

    /// 导出结果的统一收尾：写盘（原子写）、成功提示与待补要素清单、失败原因。
    fn finish_export(
        &mut self,
        result: Result<ExportOutcome, ExportError>,
        target: &Path,
        mirror_to_history: bool,
    ) {
        let outcome = match result {
            Ok(outcome) => outcome,
            Err(err) => {
                let reason = err.to_string();
                self.export_ui.check_error = Some(reason.clone());
                self.report_export_message(reason, mirror_to_history);
                return;
            }
        };
        let (docx, template) = match outcome {
            ExportOutcome::Ready { docx, template, .. } => (docx, template),
            ExportOutcome::Refused { .. } => {
                // 校验未通过（对话框开着时正文又变了）：刷新清单并拒绝，不写任何文件。
                self.refresh_export_check();
                self.report_export_message(
                    "校验未通过，已刷新清单；没有写出任何文件。".to_owned(),
                    mirror_to_history,
                );
                return;
            }
        };
        match dnx_doc::write_atomically(target, &docx) {
            Ok(()) => {
                let path = target.display().to_string();
                self.report_export_message(
                    format!("已导出 {path}（模板：{template}）"),
                    mirror_to_history,
                );
                self.export_ui.exported_path = Some(path);
                self.export_ui.close_requested = true;
                // 待补要素清单每次导出都出现，不提供“不再提示”（C-67、D-11）。
                self.export_ui.missing_items_open = true;
            }
            Err(err) => {
                // 原子写不留半截文件；作者可以直接再试。
                self.report_export_message(
                    format!("写盘失败（不留半截文件）：{err}"),
                    mirror_to_history,
                );
            }
        }
    }

    /// 把导出结果或失败原因写到导出对话框、状态栏（历史版本另存时也写历史页）。
    fn report_export_message(&mut self, message: String, mirror_to_history: bool) {
        self.export_ui.message = Some(message.clone());
        self.sidebar_state.status_bar = message.clone();
        if mirror_to_history {
            self.history_ui.message = Some(message);
        }
    }

    /// 把当前项目名同步到外壳顶栏（空态时为 `None`）。
    pub fn sync_shell_project_name(&mut self) {
        self.shell.project_name = self.workspace.as_ref().map(|w| w.name.clone());
    }

    /// 当前生效的 `cpui` 主题（每次从 `settings.theme` 推导，切换后自动对齐）。
    pub fn cpui_theme(&self) -> cpui::Theme {
        cpui_theme(self.settings.theme)
    }

    /// 当前主题偏好（只读）。
    pub fn theme_preference(&self) -> ThemePreference {
        self.settings.theme
    }

    /// 当前界面字体种类（展示 / 编辑区 / 界面；只读）。
    pub fn ui_fonts(&self) -> UiFonts {
        self.ui_fonts
    }

    /// 本机字体探测是否未启动（启动后 `Idle` → `Running` / `Done` / `Failed`）。
    pub fn font_detection_idle(&self) -> bool {
        self.font_detection.is_idle()
    }

    /// 启动一次后台字体探测（S5.9 §3.2）。
    ///
    /// 运行中忽略重复触发；已有 `Done` 缓存时由调用方决定是否启动（“重新探测”会
    /// 清掉旧报告后调用本方法）。线程只发送一次结果，不阻塞 UI，也不写任何配置。
    pub fn start_font_detection(&mut self) {
        if self.font_detection.is_running() {
            return;
        }
        let (sender, receiver) = std::sync::mpsc::channel();
        // 先置为 Running 再起线程：线程若立即完成并在发送后唤醒，下一帧一定能取到结果。
        self.font_detection = FontDetectionState::Running { receiver };
        let detector = Arc::clone(&self.font_detector);
        let waker = self.frame_waker.clone();
        std::thread::spawn(move || {
            let result = detector();
            let _ = sender.send(result);
            // 空闲时框架不会自动重绘：完成后主动请求下一帧，让 `poll_font_detection` 取走结果。
            if let Some(waker) = waker {
                waker.wake();
            }
        });
    }

    /// 记下当前帧的唤醒器（每帧由 `shell::show_screen` 刷新；仅用于后台探测完成后请求重绘）。
    pub(crate) fn remember_frame_waker(&mut self, waker: Waker) {
        self.frame_waker = Some(waker);
    }

    /// 测试注入当前帧唤醒器：验证后台字体探测完成后会请求下一帧重绘。
    pub fn set_frame_waker_for_test(&mut self, waker: Waker) {
        self.remember_frame_waker(waker);
    }

    /// 每帧轮询后台探测结果（`shell::show_screen` 开头统一调用）：`Ok` → `Done`，
    /// `Err` → `Failed`；线程提前断开按失败处理。运行中 `try_recv` 为空时保持。
    pub fn poll_font_detection(&mut self) {
        let next = match &self.font_detection {
            FontDetectionState::Running { receiver } => match receiver.try_recv() {
                Ok(Ok(report)) => Some(FontDetectionState::Done(report)),
                Ok(Err(reason)) => Some(FontDetectionState::Failed(reason)),
                Err(std::sync::mpsc::TryRecvError::Empty) => None,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => Some(
                    FontDetectionState::Failed("字体探测线程提前结束".to_owned()),
                ),
            },
            _ => None,
        };
        if let Some(state) = next {
            self.font_detection = state;
        }
    }

    /// 测试注入确定性探测函数（重置会话状态为 `Idle`；不依赖真实线程时序与真实字体）。
    pub fn set_font_detector_for_test<F>(&mut self, detector: F)
    where
        F: Fn() -> Result<DetectionReport, String> + Send + Sync + 'static,
    {
        self.font_detector = Arc::new(detector);
        self.font_detection = FontDetectionState::Idle;
    }

    /// 测试直接设置探测结果：状态立即为 `Done` / `Failed`，并把后续探测函数固定为
    /// 同一结果（“重新探测”也走注入结果，不触碰真实系统字体）。
    pub fn set_font_detection_for_test(&mut self, result: Result<DetectionReport, String>) {
        let injected = result.clone();
        self.font_detection = match result {
            Ok(report) => FontDetectionState::Done(report),
            Err(reason) => FontDetectionState::Failed(reason),
        };
        self.font_detector = Arc::new(move || injected.clone());
    }

    /// 当前是否已关闭首次字体引导横幅（S5.9 §3.4）。
    pub fn font_guide_dismissed(&self) -> bool {
        self.settings.font_guide_dismissed
    }

    /// 写入 `font_guide_dismissed`（`true` 为点“稍后”，`false` 为成功保存字体后重置）。
    ///
    /// 先置内存值（写盘失败时内存状态仍生效），写盘前合并磁盘上的 `default_template` /
    /// `last_project`（不覆盖其它键，`theme` 以当前会话为准）；写盘失败给出非阻断提示。
    pub fn set_font_guide_dismissed(&mut self, dismissed: bool) {
        self.settings.font_guide_dismissed = dismissed;
        if let Ok(disk) = load_settings(&self.settings_path) {
            self.settings.default_template = disk.default_template;
            self.settings.last_project = disk.last_project;
        }
        if let Err(err) = save_settings(&self.settings_path, &self.settings) {
            let warning = format!("字体引导关闭状态未能保存：{err}");
            self.font_guide_warning = Some(warning.clone());
            self.sidebar_state.status_bar = warning;
        } else {
            self.font_guide_warning = None;
        }
    }

    /// 重新检查当前 `fonts.toml` 与字体文件是否仍可加载（S4.9 §3.1 顶部状态；S5.8 §3.1）。
    ///
    /// 更新 [`FontState`] 并联动编辑器：由通过变失败时清空有效字体缓存并作废编辑器字体
    /// 相关校验；由失败变通过时按当前模板重新应用字体覆盖并强制重算。字体文件的运行期
    /// 变化只在本次检查或下一次导出（读盘）时被发现。
    pub fn recheck_fonts_status(&mut self) {
        self.font_state = FontState::load(&self.fonts_toml_path);
        if self.font_state.is_available() {
            self.history_ui.export_font_block = None;
        }
        self.apply_template_selection();
        if let Some(session) = self.editor.as_mut() {
            session.draft.invalidate();
        }
    }

    /// 设置悬浮面板字体表单保存成功后（S4.9 §3.1、S5.7 §3.4、S5.8 §3.1）：从磁盘重读字体
    /// 状态；成功时刷新 `editor_fonts`、应用模板字体覆盖、作废并重算编辑器缓存；失败时把
    /// 状态置为字体配置异常，绝不继续使用旧的 `FontSet`。
    pub fn reload_fonts_after_settings_save(&mut self) {
        self.font_state = FontState::load(&self.fonts_toml_path);
        let available = self.font_state.is_available();
        if available {
            self.history_ui.export_font_block = None;
        }
        // 可用时按当前模板刷新 `editor_fonts`；不可用时由 `apply_template_selection` 清空
        // `editor_fonts` 并回到标准参数（不会沿用旧字体集）。
        self.apply_template_selection();
        if let Some(session) = self.editor.as_mut() {
            session.draft.invalidate();
        }
        if available {
            // S5.9 §3.4：成功保存字体后重置引导关闭标记（字体再次失效时横幅再出现一次）。
            self.set_font_guide_dismissed(false);
        }
        let mut status = if available {
            "字体配置已保存并生效（已打开的公文实时重算校验）".to_owned()
        } else {
            "字体配置已写盘，但重新加载字体集失败，请检查配置。".to_owned()
        };
        if available && let Some(warning) = self.font_guide_warning.as_deref() {
            status.push_str(&format!("；{warning}"));
        }
        self.sidebar_state.status_bar = status;
    }

    /// 处理设置页发起的导出备份文件对话框回调：`export_meta_backup`（C-65）。
    pub fn handle_backup_export_save_result(&mut self, target: &Path) {
        let Some(root) = self.workspace.as_ref().map(|ws| ws.root.clone()) else {
            self.backup_error = Some("尚未打开项目，无法导出属性备份".to_owned());
            return;
        };
        match attrs::export_project_meta_backup(&root, target) {
            Ok(summary) => {
                self.backup_error = None;
                self.backup_message = Some(format!(
                    "已导出 {} 份公文的属性到 {}（正文与版本历史不在备份内）。",
                    summary.documents,
                    target.display()
                ));
            }
            Err(err) => {
                self.backup_message = None;
                self.backup_error = Some(err.to_string());
            }
        }
    }

    /// 处理设置页发起的“选择备份文件”回调：先弹确认对话框，确认后才真正恢复。
    pub fn handle_backup_open_result(&mut self, selected: &Path) {
        self.pending_restore_backup = Some(selected.to_path_buf());
        self.pending_backup_restore_confirm = true;
    }

    /// 确认后执行属性备份恢复（S4.9 §3.2）：库层整体校验，失败一个字节都不写并原样显示原因；
    /// 成功后重读项目与文档属性草稿、取消防抖、强制重算、刷新文档列表与历史工作区脏标记。
    pub fn confirm_restore_backup(&mut self) {
        let Some(backup) = self.pending_restore_backup.take() else {
            return;
        };
        let Some(root) = self.workspace.as_ref().map(|ws| ws.root.clone()) else {
            self.backup_error = Some("尚未打开项目，无法恢复属性备份".to_owned());
            return;
        };
        // 恢复只覆盖属性文件，不先 flush 未保存的属性草稿（规格：丢弃未保存的属性草稿）；
        // 正文缓冲与正文防抖不动（正文不属于恢复范围）。
        match attrs::restore_project_meta_and_reload(
            &root,
            &backup,
            &mut self.project_attrs,
            self.editor.as_mut(),
        ) {
            Ok(restored) => {
                self.backup_error = None;
                let name = self
                    .project_attrs
                    .as_ref()
                    .map(ProjectAttrs::display_name)
                    .unwrap_or_else(|| {
                        root.file_name()
                            .map(|s| s.to_string_lossy().into_owned())
                            .unwrap_or_default()
                    });
                if let Some(ws) = self.workspace.as_mut() {
                    ws.name = name;
                    ws.refresh();
                    if self.sidebar_state.selected_doc.is_none() {
                        self.sidebar_state.selected_doc = ws
                            .documents
                            .first()
                            .and_then(|e| e.doc_id().map(str::to_owned));
                    }
                }
                self.sync_editor_with_selection();
                if let Some(session) = self.editor.as_mut() {
                    session.meta_autosave.cancel();
                    session.draft.set_spec(self.editor_spec.clone());
                    session.draft.invalidate();
                }
                self.sync_shell_project_name();
                self.history_dirty = true;
                self.refresh_templates_library();
                self.backup_message = Some(format!(
                    "已从备份恢复 {} 份公文的属性；项目默认与当前公文属性已重新读取。",
                    restored.summary.restored_documents
                ));
                self.sidebar_state.status_bar = self.backup_message.clone().unwrap_or_default();
            }
            Err(err) => {
                self.backup_message = None;
                self.backup_error = Some(err.to_string());
            }
        }
    }

    fn persist_theme(&mut self, next: ThemePreference) {
        self.settings.theme = next;
        // 写盘前合并磁盘上最新的 font_guide_dismissed / default_template / last_project，
        // 避免用内存快照覆盖刚写入的其它键（S5.9：关闭标记只增不减）。
        if let Ok(disk) = load_settings(&self.settings_path) {
            self.settings.font_guide_dismissed |= disk.font_guide_dismissed;
            self.settings.default_template = disk.default_template;
            self.settings.last_project = disk.last_project;
        }
        if let Err(err) = save_settings(&self.settings_path, &self.settings) {
            // 主题已在本次会话生效（S4.9 §3.3）；写盘失败显示“主题选择未能保存”提示。
            self.theme_save_warning = Some(format!("主题选择未能保存：{err}"));
            self.sidebar_state.status_bar = format!("主题选择未能保存：{err}");
        } else {
            self.theme_save_warning = None;
        }
    }

    /// 处理目录选择对话框的结果：`dir` 为选中的目录。`key` 为首页的
    /// [`home::OPEN_EXISTING_DIALOG_KEY`] / [`home::NEW_PROJECT_PARENT_DIALOG_KEY`]。
    ///
    /// 界面层文件对话框回调与离屏测试都走这一条路径。
    pub fn handle_folder_dialog_result(&mut self, key: &str, dir: &Path) {
        match key {
            home::OPEN_EXISTING_DIALOG_KEY => {
                let _ = self.open_project_from_library(dir);
            }
            home::NEW_PROJECT_PARENT_DIALOG_KEY => {
                self.library.pending_new_project_parent = Some(dir.to_path_buf());
                self.library.new_project_name.clear();
                self.library.new_project_error = None;
            }
            _ => {}
        }
    }
    /// 打开设置悬浮面板并定位到指定子页（S5.7 §3.1）；记录当前屏幕作为返回屏幕。
    ///
    /// 不切换独立页面、不卸载当前屏幕；S5.8 的“去配置字体”入口可复用本方法传
    /// [`SettingsSection::Fonts`]，齿轮入口传 [`SettingsSection::General`]。
    pub fn open_settings_at(&mut self, section: SettingsSection) {
        self.settings_overlay.open_at(section, self.screen);
        self.enter_settings_section(section);
    }

    /// 打开设置悬浮面板（无参形式，默认常规子页）。
    pub fn open_settings(&mut self) {
        self.open_settings_at(SettingsSection::General);
    }

    /// 关闭设置悬浮面板：只关闭覆盖层，不改当前屏幕（底层未变时即回到 `return_screen`）。
    pub fn close_settings(&mut self) {
        self.settings_overlay.close();
    }

    /// 进入设置子页时的一次性重读（不每帧读盘）：
    /// - 字体：重新检查字体验证状态并从 `fonts.toml` 重载表单实例（沿用原进入设置常规页的触发）；
    /// - 模板库：重新读取模板列表（每次打开子页都读，不缓存）。
    fn enter_settings_section(&mut self, section: SettingsSection) {
        match section {
            SettingsSection::Fonts => {
                self.recheck_fonts_status();
                self.font_form = FontSetupForm::from_config_file(&self.fonts_toml_path);
                // S5.9 §3.2：首次进入字体子页且为 Idle 时懒启动一次探测；Done 用缓存不重跑。
                if self.font_detection.is_idle() {
                    self.start_font_detection();
                }
            }
            SettingsSection::Templates => {
                self.templates_ui.refreshed_once = true;
                self.refresh_templates_library();
            }
            SettingsSection::General | SettingsSection::VersionHistory | SettingsSection::About => {}
        }
    }

    /// 渲染悬浮设置面板（仅面板打开时由 `shell::show_screen` 叠加在当前屏幕之后调用）。
    pub(crate) fn show_settings_overlay(
        &mut self,
        ui: &mut Ui<'_>,
        tokens: &theme::Tokens,
    ) -> settings_panel::SettingsPanelOutcome {
        let args = settings_panel::SettingsPanelArgs {
            section: self.settings_overlay.section,
            theme_pref: self.settings.theme,
            font_form: &mut self.font_form,
            fonts_toml: &self.fonts_toml_path,
            font_state: &self.font_state,
            font_detection: &self.font_detection,
            font_guide_warning: self.font_guide_warning.as_deref(),
            theme_save_warning: self.theme_save_warning.as_deref(),
            backup_message: self.backup_message.as_deref(),
            backup_error: self.backup_error.as_deref(),
            has_project: self.workspace.is_some(),
            templates: &mut self.templates_ui,
        };
        settings_panel::show_settings_panel(ui, args, tokens, self.ui_fonts)
    }

    /// 处理设置面板一帧的交互结果：主题持久化、字体重载 / 重查、备份文件对话框与关闭。
    pub(crate) fn apply_settings_panel_outcome(
        &mut self,
        ui: &mut Ui<'_>,
        outcome: settings_panel::SettingsPanelOutcome,
    ) {
        if outcome.close_clicked || outcome.scrim_clicked {
            self.settings_overlay.close();
        }
        if let Some(next) = outcome.section_changed
            && next != self.settings_overlay.section
        {
            self.settings_overlay.section = next;
            self.enter_settings_section(next);
        }
        if let Some(next) = outcome.theme_changed {
            self.persist_theme(next);
        }
        if outcome.font_saved {
            self.reload_fonts_after_settings_save();
        }
        if outcome.recheck_fonts_requested {
            self.recheck_fonts_status();
        }
        if outcome.redetect_fonts_requested {
            // S5.9 §3.2：清掉旧报告并重新启动；运行中 start_font_detection 会忽略。
            self.start_font_detection();
        }
        if outcome.export_backup_clicked {
            self.backup_message = None;
            self.backup_error = None;
            ui.show_file_dialog(
                inspector::BACKUP_EXPORT_SAVE_KEY,
                FileDialog::save_file()
                    .title("导出项目属性备份")
                    .file_name("属性备份.toml")
                    .filter("TOML 属性备份", &["toml"]),
            );
        }
        if outcome.restore_backup_clicked {
            self.backup_message = None;
            self.backup_error = None;
            ui.show_file_dialog(
                inspector::BACKUP_OPEN_FILE_KEY,
                FileDialog::open_file()
                    .title("选择要恢复的属性备份")
                    .filter("TOML 属性备份", &["toml"]),
            );
        }
    }

    /// 每帧统一处理模板库与属性备份的请求、文件对话框结果与模态对话框（所有屏幕共用，
    /// 面板关闭时也不丢失写作页回调）。对话框通过 cpui 的模态层绘制，位于设置面板之上。
    pub(crate) fn process_settings_requests(&mut self, ui: &mut Ui<'_>, tokens: &theme::Tokens) {
        if let Some(paths) = ui.file_dialog_result(inspector::BACKUP_EXPORT_SAVE_KEY)
            && let Some(target) = paths.first()
        {
            self.handle_backup_export_save_result(target);
        }
        if let Some(paths) = ui.file_dialog_result(inspector::BACKUP_OPEN_FILE_KEY)
            && let Some(selected) = paths.first()
        {
            self.handle_backup_open_result(selected);
        }
        for request in std::mem::take(&mut self.templates_ui.requests) {
            self.handle_template_request(request);
        }
        inspector::show_template_dialogs(ui, &mut self.templates_ui, tokens);

        if self.pending_backup_restore_confirm {
            self.pending_backup_restore_confirm = false;
            ui.open_dialog(inspector::BACKUP_RESTORE_CONFIRM_KEY);
        }
        if self.pending_restore_backup.is_some()
            && ui.is_dialog_open(inspector::BACKUP_RESTORE_CONFIRM_KEY)
        {
            let confirmed = ui
                .alert_dialog(
                    inspector::BACKUP_RESTORE_CONFIRM_KEY,
                    "从备份恢复项目属性？",
                )
                .description(
                    "将覆盖项目属性与全部公文的属性；正文、资源与版本历史不受影响。未保存的属性草稿会被丢弃。",
                )
                .confirm("确认恢复")
                .cancel("取消")
                .danger()
                .confirmed();
            if confirmed {
                self.confirm_restore_backup();
            }
            if !ui.is_dialog_open(inspector::BACKUP_RESTORE_CONFIRM_KEY) {
                self.pending_restore_backup = None;
            }
        } else if self.pending_restore_backup.is_some() {
            self.pending_restore_backup = None;
        }
    }

    /// 渲染首页项目库（S5.3 §3.2）：界面结果转交导航/编排方法，并处理首页的文件对话框回调。
    pub(crate) fn show_home_screen(&mut self, ui: &mut Ui<'_>, tokens: &theme::Tokens) {
        let outcome = home::show_home(
            ui,
            &mut self.library,
            tokens,
            self.ui_fonts,
            self.font_state.issue(),
            self.settings.font_guide_dismissed,
            self.font_guide_warning.as_deref(),
        );
        if let Some(key) = outcome.folder_request {
            let title = match key {
                home::OPEN_EXISTING_DIALOG_KEY => "打开已有项目",
                home::NEW_PROJECT_PARENT_DIALOG_KEY => "选择新建项目的父目录",
                _ => "选择目录",
            };
            ui.show_file_dialog(key, FileDialog::open_folder().title(title));
        }
        if let Some(root) = outcome.open_project {
            let _ = self.open_project_from_library(&root);
        }
        if outcome.submit_new_project && self.create_project_from_home().is_ok() {
            ui.close_dialog(home::NEW_PROJECT_DIALOG_KEY);
        }
        if let Some(root) = outcome.remove_confirmed {
            let _ = self.remove_project_from_library(&root);
        }
        if let Some(paths) = ui.file_dialog_result(home::OPEN_EXISTING_DIALOG_KEY)
            && let Some(dir) = paths.first()
        {
            let _ = self.open_project_from_library(dir);
        }
        if let Some(paths) = ui.file_dialog_result(home::NEW_PROJECT_PARENT_DIALOG_KEY)
            && let Some(dir) = paths.first()
        {
            self.library.pending_new_project_parent = Some(dir.clone());
            self.library.new_project_name.clear();
            self.library.new_project_error = None;
        }
        if outcome.settings_clicked {
            self.open_settings_at(SettingsSection::General);
        }
        if outcome.font_settings_clicked || outcome.font_guide_settings_clicked {
            self.open_settings_at(SettingsSection::Fonts);
        }
        if outcome.font_guide_dismissed_clicked {
            self.set_font_guide_dismissed(true);
        }
    }

    /// 渲染项目页（S5.4 §3.1 ~ §3.4）：完整项目头部与公文列表、新建公文、项目设置对话框
    /// 与“从项目库移除”入口。项目设置的 400 ms 防抖在本屏也通过 `tick_autosave` 与到点
    /// 唤醒排程生效。
    pub(crate) fn show_project_screen(&mut self, ui: &mut Ui<'_>, tokens: &theme::Tokens) {
        self.tick_autosave();
        let Some(workspace) = self.workspace.as_ref() else {
            self.project_page.reset();
            self.library.error = Some("尚未打开项目，已返回项目库".to_owned());
            self.screen = Screen::Home;
            self.refresh_library_summaries();
            return;
        };
        let name = workspace.name.clone();
        let outcome = project_page::show_project_page(
            ui,
            project_page::ProjectPageArgs {
                project_name: name.as_str(),
                page: &mut self.project_page,
                error: self.library.error.as_deref(),
                attrs: self.project_attrs.as_mut(),
                tokens,
                ui_fonts: self.ui_fonts,
                font_issue: self.font_state.issue(),
                font_guide_dismissed: self.settings.font_guide_dismissed,
                font_guide_warning: self.font_guide_warning.as_deref(),
            },
        );
        if outcome.back_clicked {
            let _ = self.back_to_home();
        } else if let Some(doc_id) = outcome.open_doc {
            let _ = self.open_document_in_current_project(&doc_id);
        } else if self.screen == Screen::Project {
            if outcome.new_doc_clicked {
                self.project_page.new_doc_open = true;
                self.project_page.new_doc_title.clear();
                self.project_page.new_doc_error = None;
            }
            if outcome.submit_new_doc {
                match self.create_document_in_current_project() {
                    Ok(_) => {
                        ui.close_dialog(project_page::NEW_DOC_DIALOG_KEY);
                    }
                    Err(_) => {
                        // 错误已写入 new_doc_error；对话框保持打开，草稿标题保留。
                    }
                }
            }
            if outcome.settings_clicked {
                self.project_page.settings_open = true;
                self.project_page.settings_error = None;
            }
            if outcome.global_settings_clicked {
                self.open_settings_at(SettingsSection::General);
            }
            if outcome.font_settings_clicked || outcome.font_guide_settings_clicked {
                self.open_settings_at(SettingsSection::Fonts);
            }
            if outcome.font_guide_dismissed_clicked {
                self.set_font_guide_dismissed(true);
            }
            if outcome.close_settings_clicked {
                match self.flush() {
                    Ok(_) => {
                        self.project_page.settings_open = false;
                        self.project_page.settings_error = None;
                        ui.close_dialog(project_page::SETTINGS_DIALOG_KEY);
                    }
                    Err(err) => {
                        let message = format!("保存失败，项目设置未关闭：{err}");
                        self.project_page.settings_error = Some(message.clone());
                        self.sidebar_state.status_bar = message;
                    }
                }
            }
            if outcome.settings_dismissed {
                match self.flush() {
                    Ok(_) => {
                        self.project_page.settings_open = false;
                        self.project_page.settings_error = None;
                    }
                    Err(err) => {
                        // Esc / 遮罩关闭也要先落盘；失败时不清草稿，下一帧重新打开对话框。
                        let message = format!("保存失败，项目设置未关闭：{err}");
                        self.project_page.settings_error = Some(message.clone());
                        self.sidebar_state.status_bar = message;
                    }
                }
            }
            if outcome.remove_clicked {
                match self.flush() {
                    Ok(_) => {
                        self.project_page.settings_open = false;
                        self.project_page.settings_error = None;
                        ui.close_dialog(project_page::SETTINGS_DIALOG_KEY);
                        if let Some(ws) = self.workspace.as_ref() {
                            self.library.pending_remove = Some(PendingRemove {
                                root: ws.root.clone(),
                                name: ws.name.clone(),
                            });
                        }
                    }
                    Err(err) => {
                        let message = format!("保存失败，未从项目库移除：{err}");
                        self.project_page.settings_error = Some(message.clone());
                        self.sidebar_state.status_bar = message;
                    }
                }
            }
        }

        // 项目设置底部与首页行尾共用同一个移除确认对话框与编排方法。
        if self.screen == Screen::Project
            && self.workspace.is_some()
            && let Some(root) = home::show_remove_confirm_dialog(ui, &mut self.library)
        {
            let _ = self.remove_project_from_library(&root);
        }

        // 到点唤醒排程：正文 / 文档属性 / 项目属性三者取最早到点时刻（项目设置防抖在项目页生效）。
        let next_due = [
            self.editor.as_ref().and_then(|session| session.due()),
            self.editor.as_ref().and_then(|session| session.meta_due()),
            self.project_attrs.as_ref().and_then(|attrs| attrs.due()),
        ]
        .into_iter()
        .flatten()
        .min();
        editor::schedule_wake_if_needed(ui, &mut self.editor_ui, next_due);
    }

    /// 渲染写作页（S5.5 C 方向写作页外框：窄图标栏、写作顶栏、纸面编辑区、左侧滑出、
    /// 文档属性悬浮面板；S5.6 历史栏与历史面板；S5.7 设置由全局悬浮面板承载）。
    pub(crate) fn show_writing_screen(&mut self, ui: &mut Ui<'_>, tokens: &theme::Tokens) {
        let ui_fonts = self.ui_fonts;
        // 离开写作页或重置后，若属性对话框还留着上一轮的打开状态则先关闭。
        if !self.writing_ui.properties_open
            && ui.is_dialog_open(editor_screen::META_PANEL_KEY)
        {
            ui.close_dialog(editor_screen::META_PANEL_KEY);
        }
        // 进入写作页必须有当前项目与编辑会话：缺失时显示简短空态（无可编辑输入框），
        // 由作者返回项目页选择公文。
        if self.workspace.is_none() || self.editor.is_none() {
            let back = editor_screen::show_writing_empty_state(ui, tokens, ui_fonts);
            if back {
                if self.workspace.is_some() {
                    let _ = self.back_to_project();
                } else {
                    self.screen = Screen::Home;
                }
            }
            return;
        }
        self.tick_autosave();
        if self.history_dirty {
            self.refresh_history();
        }
        let (commit_enabled, commit_blocked_reason) = self.commit_button_state();
        let workspace_dirty = self.workspace_dirty();
        let export_enabled = self.editor.is_some();
        let outcome = editor_screen::show_editor_screen(
            ui,
            editor_screen::EditorScreenArgs {
                writing: &mut self.writing_ui,
                state: &self.shell,
                ui_fonts,
                workspace: &mut self.workspace,
                sidebar: &mut self.sidebar_state,
                fonts: self.editor_fonts.as_ref().or(self.font_state.fonts()),
                font_issue: self.font_state.issue(),
                editor: &mut self.editor,
                editor_ui: &mut self.editor_ui,
                project_attrs: &mut self.project_attrs,
                history: &mut self.history_ui,
                history_snapshot: &self.history_snapshot,
                commit_enabled,
                commit_blocked_reason: commit_blocked_reason.clone(),
                workspace_dirty,
                export_enabled,
                settings_open: self.settings_overlay.open,
                font_guide_dismissed: self.settings.font_guide_dismissed,
                font_guide_warning: self.font_guide_warning.as_deref(),
            },
            tokens,
        );
        if outcome.back_clicked {
            let left = self.back_to_project();
            if left.is_ok() && ui.is_dialog_open(editor_screen::META_PANEL_KEY) {
                ui.close_dialog(editor_screen::META_PANEL_KEY);
            }
        }
        if let Some(doc_id) = outcome.doc_clicked.clone() {
            if self.open_document_in_current_project(&doc_id).is_ok() {
                self.writing_ui.left_panel = None;
            }
        }
        if outcome.open_settings_clicked {
            self.open_settings_at(SettingsSection::General);
        }
        if outcome.font_settings_clicked || outcome.font_guide_settings_clicked {
            self.open_settings_at(SettingsSection::Fonts);
        }
        if outcome.font_guide_dismissed_clicked {
            self.set_font_guide_dismissed(true);
        }
        if outcome.commit_clicked {
            ui.open_dialog(inspector::COMMIT_DIALOG_KEY);
        }
        if outcome.export_clicked {
            // 打开导出对话框：列模板、选默认模板、立即跑一次校验（S4.7 §3.2）。
            self.open_export_dialog();
            ui.open_dialog(export::EXPORT_DIALOG_KEY);
        }
        // 历史相关对话框（S4.6）：提交说明、回滚 / 删标签确认、清除历史两次确认、写锁提示。
        inspector::show_history_dialogs(ui, &mut self.history_ui, tokens);
        for request in std::mem::take(&mut self.history_ui.requests) {
            self.handle_history_request(request);
        }
        if self.history_ui.commit_close {
            self.history_ui.commit_close = false;
            ui.close_dialog(inspector::COMMIT_DIALOG_KEY);
        }
        if self.history_ui.commit_reopen {
            self.history_ui.commit_reopen = false;
            ui.open_dialog(inspector::COMMIT_DIALOG_KEY);
        }
        if self.history_ui.lock.is_none() {
            ui.close_dialog(inspector::LOCK_DIALOG_KEY);
        }

        // 导出对话框与待补要素清单（S4.7 §3.2 §3.3）。
        export::show_export_dialog(ui, &mut self.export_ui, tokens);
        export::show_missing_items_dialog(ui, &mut self.export_ui, tokens);
        for request in std::mem::take(&mut self.export_ui.requests) {
            self.handle_export_request(request);
        }
        if self.export_ui.close_requested {
            self.export_ui.close_requested = false;
            ui.close_dialog(export::EXPORT_DIALOG_KEY);
        }
        if self.pending_export_save {
            self.pending_export_save = false;
            // 默认文件名在请求时就已算好并存进 `export_ui.save_default_name`
            // （当前生效标题 + `.docx`）；这里原样交给对话框。
            let name = self.export_ui.save_default_name.clone().unwrap_or_else(|| {
                crate::export::default_file_name(&self.effective_title())
            });
            ui.show_file_dialog(
                export::EXPORT_SAVE_KEY,
                FileDialog::save_file()
                    .title("导出 docx")
                    .file_name(name)
                    .filter("Word 文档", &["docx"]),
            );
        }
        if let Some(commit) = self.pending_version_save.take() {
            self.awaiting_version_export = Some(commit);
            let name = crate::export::default_file_name(&format!(
                "{}-{}",
                self.effective_title(),
                &commit.to_hex()[..8]
            ));
            self.export_ui.save_default_name = Some(name.clone());
            ui.show_file_dialog(
                export::VERSION_SAVE_KEY,
                FileDialog::save_file()
                    .title("把历史版本另存为 docx")
                    .file_name(name)
                    .filter("Word 文档", &["docx"]),
            );
        }
        if let Some(paths) = ui.file_dialog_result(export::EXPORT_SAVE_KEY) {
            if let Some(target) = paths.first() {
                self.handle_export_save_result(target);
            }
        }
        if let Some(paths) = ui.file_dialog_result(export::VERSION_SAVE_KEY) {
            if let Some(target) = paths.first() {
                self.handle_version_save_result(target);
            }
        }

        // Ctrl+S（S4.4 §3.4）：统一落盘正文与两类属性。
        if self.editor_ui.flush_requested {
            self.editor_ui.flush_requested = false;
            if let Err(err) = self.flush() {
                self.sidebar_state.status_bar = format!("保存失败：{err}");
            }
        }

        self.sync_project_attrs();
        self.sync_repo();
        self.sync_shell_project_name();
        self.sync_editor_with_selection();
        if self.history_dirty {
            self.refresh_history();
        }

        // 到点唤醒排程：正文 / 文档属性 / 项目属性三者取最早到点时刻（S4.5 §3.2 §3.3）。
        let next_due = [
            self.editor.as_ref().and_then(|session| session.due()),
            self.editor.as_ref().and_then(|session| session.meta_due()),
            self.project_attrs.as_ref().and_then(|attrs| attrs.due()),
        ]
        .into_iter()
        .flatten()
        .min();
        editor::schedule_wake_if_needed(ui, &mut self.editor_ui, next_due);
    }

}

impl App for DnxApp {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        ui.set_theme(self.cpui_theme());
        ui.set_appearance(appearance_for(self.settings.theme));
        let tokens = theme::Tokens::for_preference(self.settings.theme);

        // 配置损坏对话框（首次打开一次；关闭后不再反复弹出）。
        if self.config_notice.is_some() && !self.config_notice_dialog_opened {
            ui.open_dialog("ui-config-notice");
            self.config_notice_dialog_opened = true;
        }
        let mut close_notice = false;
        if let Some(reason) = &self.config_notice {
            ui.dialog("ui-config-notice")
                .title("应用级配置已损坏，已按默认值继续")
                .children(|ui| {
                    ui.text(reason.as_str());
                    ui.text("本次以浅色主题、不打开上次项目继续；保存设置时会覆盖该配置文件。")
                        .muted();
                    if ui.button("知道了").primary().clicked() {
                        close_notice = true;
                    }
                });
        }
        if close_notice {
            ui.close_dialog("ui-config-notice");
            self.config_notice = None;
        }

        // S5.7/S5.8：不再有字体启动门禁页，所有屏与设置悬浮面板统一由外壳分发。
        shell::show_screen(self, ui, &tokens);
    }

    /// 关窗请求（S4.4 §3.6、S4.5 §3.4）：先把正文与两类属性未落盘的改动同步落盘；
    /// 任一失败则记录原因并返回 `false` 不关窗，成功返回 `true`。
    fn close_requested(&mut self, _window: Window) -> bool {
        if let Err(err) = self.flush() {
            self.sidebar_state.status_bar = format!("无法关闭：{err}");
            return false;
        }
        true
    }
}

/// 启动桌面应用并阻塞直到窗口关闭。
///
/// `config_dir` 为 `%APPDATA%\Docunexus`（只在 `main.rs` 解析一次）。
pub fn run(config_dir: PathBuf) -> Result<(), Box<dyn std::error::Error>> {
    let app = DnxApp::new(
        config_dir.join("ui.toml"),
        config_dir.join("fonts.toml"),
        config_dir.join("templates"),
    );
    // 初始窗口主题、原生标题栏外观与界面字体栈取自应用级配置（与首帧 ui.set_theme / set_appearance 一致）。
    let options = Options::new("Docunexus")
        .size(WINDOW_WIDTH, WINDOW_HEIGHT)
        .min_size(WINDOW_MIN_WIDTH, WINDOW_MIN_HEIGHT)
        .theme(app.cpui_theme())
        .appearance(appearance_for(app.theme_preference()))
        .fonts(app_font_set());
    cpui::run(options, app)?;
    Ok(())
}
