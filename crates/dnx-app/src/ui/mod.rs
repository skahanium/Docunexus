//! 界面层：唯一允许导入 cpui 的模块树（C-56）。

use std::path::{Path, PathBuf};
use std::time::Instant;

use cpui::{App, FileDialog, Options, Ui, Window};
use dnx_core::{Spec, Template};
use dnx_doc::{
    load_font_config, load_fonts, load_project_meta, load_template, template_path, to_spec,
    validate_template,
};
use dnx_font::FontSet;
use dnx_vcs::{ObjectId, Repository};

use crate::attrs::{self, FlushOutcome, ProjectAttrs};
use crate::autosave::SaveError;
use crate::draft::EditorSession;
use crate::export::{ExportError, ExportInputs, ExportOutcome, TemplateChoice, VersionExportInputs, TemplateForm};
use crate::history::{self, HistoryError, HistoryRequest, HistorySnapshot, PendingOp};
use crate::project;
use crate::settings::{AppSettings, SettingsError, ThemePreference, load_settings, save_settings};

pub mod editor;
// 界面层的导出对话框（`export`）与编排层的导出（`crate::export`）同名不同层：
// 本模块里的 `export::` 指界面层，编排层一律写全路径 `crate::export::`。
pub mod export;
pub mod font_gate;
pub mod inspector;
pub mod shell;
pub mod sidebar;
pub mod theme;

use export::{ExportRequest, ExportUi, TemplateOption};
use font_gate::FontSetupForm;
use shell::ShellState;
use sidebar::{ProjectWorkspace, SidebarState};
use theme::{cpui_theme, WINDOW_HEIGHT, WINDOW_MIN_HEIGHT, WINDOW_MIN_WIDTH, WINDOW_WIDTH};

/// 当前启动阶段：字体门禁页或应用外壳。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AppStage {
    /// 字体配置未配齐或未通过验证，停在字体配置页（C-64）。
    FontGate,
    /// 字体已验证通过，进入外壳。
    Shell,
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
    /// 设置抽屉里“模板库”子页的界面状态（S4.8 §3.3 §3.4）。
    pub templates_ui: inspector::TemplatesUi,
    /// 当前阶段。
    pub stage: AppStage,
    /// 可复用字体配置表单。
    pub font_form: FontSetupForm,
    /// 应用外壳状态。
    pub shell: ShellState,
    /// 左导航状态（当前选中公文与状态栏）。
    pub sidebar_state: SidebarState,
    /// 当前打开的项目工作区（`None` 表示空态）。
    pub workspace: Option<ProjectWorkspace>,
    /// 启动时加载成功的公文字体集（S4.3 起供编辑区校验用；不随公文切换重新读字体文件）。
    pub fonts: Option<FontSet>,
    /// 当前公文的编辑会话（`None` 表示未选中或打开失败）。
    pub editor: Option<EditorSession>,
    /// 当前项目的项目级属性草稿与自动保存（S4.5；`None` 表示未打开项目）。
    pub project_attrs: Option<ProjectAttrs>,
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
    /// 侧栏请求在本帧打开的目录选择对话框 key。
    pending_folder_request: Option<&'static str>,
}

impl DnxApp {
    /// 用显式路径构造应用状态并执行启动门禁（`main.rs` 与离屏测试共用同一条路径）。
    pub fn new(settings_path: PathBuf, fonts_toml_path: PathBuf, template_dir: PathBuf) -> Self {
        let (settings, config_notice) = match load_settings(&settings_path) {
            Ok(s) => (s, None),
            Err(SettingsError::NotFound { .. }) => (AppSettings::default(), None),
            Err(err) => (AppSettings::default(), Some(err.to_string())),
        };

        // 字体门禁（C-64）：load_font_config + load_fonts 任一步失败都进入字体配置页。
        // 成功时把 FontSet 留在状态里，S4.3 的编辑区校验直接使用，不随公文切换重新读字体。
        let (stage, font_form, fonts) = match load_font_config(&fonts_toml_path) {
            Ok(config) => match load_fonts(&config) {
                Ok(set) => (
                    AppStage::Shell,
                    FontSetupForm::from_config_file(&fonts_toml_path),
                    Some(set),
                ),
                Err(diags) => {
                    let mut form = FontSetupForm::load_from_config_form(&config);
                    form.last_ok = false;
                    form.messages = diags
                        .into_iter()
                        .map(|d| format!("字体加载失败：{}", d.message))
                        .collect();
                    form.messages.insert(
                        0,
                        format!(
                            "字体配置 {} 未通过验证，请检查路径与字体文件：",
                            fonts_toml_path.display()
                        ),
                    );
                    (AppStage::FontGate, form, None)
                }
            },
            Err(err) => {
                let mut form = FontSetupForm::empty();
                form.last_ok = false;
                form.messages.push(format!(
                    "字体配置尚未就绪：{err}（配置文件路径：{}）",
                    fonts_toml_path.display()
                ));
                (AppStage::FontGate, form, None)
            }
        };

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
            stage,
            font_form,
            shell: ShellState::default(),
            sidebar_state: SidebarState::default(),
            workspace: None,
            fonts,
            editor: None,
            project_attrs: None,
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
            pending_folder_request: None,
        };

        // 字体门禁通过后处理 last_project：目录已不存在或不再是项目时清键显示空态，不报错。
        app.apply_template_selection();
        if app.stage == AppStage::Shell {
            app.restore_last_project();
        }
        app
    }

    fn restore_last_project(&mut self) {
        self.workspace =
            sidebar::restore_last_project(&self.settings_path, &mut self.sidebar_state);
        self.sync_project_attrs();
        self.sync_repo();
        self.sync_shell_project_name();
        self.sync_editor_with_selection();
        self.history_dirty = true;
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
        } else if outcome.doc_meta_saved {
            if let Some(workspace) = self.workspace.as_mut() {
                workspace.refresh();
            }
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
                self.history_dirty = true;
            }
            Err(err) => {
                self.editor = None;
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
            self.history_ui.selected = None;
            self.history_ui.diff = None;
            self.history_ui.diff_error = None;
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
        // 选中的提交若已不在历史里（清除历史之后），清掉选中与 diff。
        if let Some(selected) = self.history_ui.selected
            && !self
                .history_snapshot
                .commits
                .iter()
                .any(|record| record.id == selected)
        {
            self.history_ui.selected = None;
            self.history_ui.diff = None;
            self.history_ui.diff_error = None;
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

    /// 执行历史页一帧收集到的操作请求。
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
            HistoryRequest::ExportVersion { commit } => {
                // 先弹保存路径对话框；选好之后才检出历史版本并导出（S4.7 §3.4）。
                self.pending_version_save = Some(commit);
            }
            HistoryRequest::RemoveLockAndRetry => self.do_remove_lock_and_retry(),
            HistoryRequest::Refresh => self.history_dirty = true,
        }
    }

    /// 选中一条提交并读取它带来的改动（只读，不加锁）。
    fn select_commit(&mut self, commit: ObjectId) {
        self.history_ui.selected = Some(commit);
        self.history_ui.diff = None;
        self.history_ui.diff_error = None;
        let Some(repo) = self.repo.as_ref() else {
            return;
        };
        match history::diff_commit(repo, commit) {
            Ok(diff) => self.history_ui.diff = Some(diff),
            Err(err) => self.history_ui.diff_error = Some(err.to_string()),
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
                self.history_ui.selected = None;
                self.history_ui.diff = None;
                self.history_ui.diff_error = None;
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
        let Some(base_fonts) = self.fonts.as_ref() else {
            self.editor_spec = Spec::standard();
            self.editor_fonts = None;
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

    /// 重新读取设置抽屉的模板库列表（打开子页与每次写盘 / 重命名 / 删除后调用，不缓存）。
    pub fn refresh_templates_library(&mut self) {
        self.templates_ui.items = crate::export::template_library_list(&self.template_dir);
        self.templates_ui.default_template = self.settings.default_template.clone();
        self.templates_ui.refreshed_once = true;
    }

    /// 执行设置抽屉模板子页收集到的请求。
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

    fn persist_theme(&mut self, next: ThemePreference) {
        self.settings.theme = next;
        if let Err(err) = save_settings(&self.settings_path, &self.settings) {
            // 主题已在本次会话生效；偏好写盘失败只在状态栏提示（界面规范 §7：保存失败在状态栏提示），
            // 不误报成“应用配置损坏”。
            self.sidebar_state.status_bar = format!("主题偏好保存失败：{err}");
        }
    }

    /// 处理目录选择对话框的结果：`key` 为 [`sidebar::OPEN_FOLDER_DIALOG_KEY`] 或
    /// [`sidebar::NEW_PROJECT_PARENT_DIALOG_KEY`]，`dir` 为选中的目录。
    ///
    /// 界面层文件对话框回调与离屏测试都走这一条路径。
    pub fn handle_folder_dialog_result(&mut self, key: &str, dir: &Path) {
        match key {
            sidebar::OPEN_FOLDER_DIALOG_KEY => {
                // 切换项目前先把正文与两类属性同步落盘（S4.5 §3.4）；失败则不切换项目。
                if let Err(err) = self.flush() {
                    self.sidebar_state.status_bar = format!("保存失败，未切换项目：{err}");
                    return;
                }
                match sidebar::open_project_dir(dir, &self.settings_path, &mut self.sidebar_state)
                {
                    Ok(ws) => {
                        self.workspace = Some(ws);
                        self.sync_project_attrs();
                        self.sync_repo();
                    }
                    Err(msg) => self.sidebar_state.status_bar = msg,
                }
            }
            sidebar::NEW_PROJECT_PARENT_DIALOG_KEY => {
                self.sidebar_state.pending_new_project_parent = Some(dir.to_path_buf());
                self.sidebar_state.new_project_name.clear();
                self.sidebar_state.new_project_error = None;
                self.sidebar_state.open_new_project_dialog = true;
            }
            _ => {}
        }
        self.sync_shell_project_name();
        self.sync_editor_with_selection();
    }
}

impl App for DnxApp {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        ui.set_theme(self.cpui_theme());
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

        match self.stage {
            AppStage::FontGate => {
                if self.font_form.show_gate(ui, &self.fonts_toml_path, &tokens) {
                    // 门禁通过后重新加载字体集并保存在状态里（C-64；之后只在字体配置保存后重载）。
                    let loaded = load_font_config(&self.fonts_toml_path)
                        .ok()
                        .and_then(|config| load_fonts(&config).ok());
                    match loaded {
                        Some(set) => {
                            self.fonts = Some(set);
                            self.apply_template_selection();
                            self.stage = AppStage::Shell;
                            self.restore_last_project();
                        }
                        None => {
                            self.font_form.messages.push(
                                "字体配置已保存，但重新加载字体集失败，请检查配置文件。".to_owned(),
                            );
                        }
                    }
                }
            }
            AppStage::Shell => {
                self.tick_autosave();
                if self.history_dirty {
                    self.refresh_history();
                }
                let (commit_enabled, commit_blocked_reason) = self.commit_button_state();
                let workspace_dirty = self.workspace_dirty();
                let export_enabled = self.editor.is_some();
                let outcome = shell::show_shell(
                    ui,
                    shell::ShellArgs {
                        state: &mut self.shell,
                        theme_pref: self.settings.theme,
                        workspace: &mut self.workspace,
                        sidebar: &mut self.sidebar_state,
                        fonts: self.editor_fonts.as_ref().or(self.fonts.as_ref()),
                        editor: &mut self.editor,
                        editor_ui: &mut self.editor_ui,
                        project_attrs: &mut self.project_attrs,
                        history: &mut self.history_ui,
                        history_snapshot: &self.history_snapshot,
                        templates: &mut self.templates_ui,
                        commit_enabled,
                        commit_blocked_reason: commit_blocked_reason.clone(),
                        workspace_dirty,
                        export_enabled,
                    },
                    &tokens,
                );
                if let Some(next) = outcome.theme_changed {
                    self.persist_theme(next);
                }
                for request in std::mem::take(&mut self.templates_ui.requests) {
                    self.handle_template_request(request);
                }
                inspector::show_template_dialogs(ui, &mut self.templates_ui, &tokens);
                if outcome.commit_clicked {
                    ui.open_dialog(inspector::COMMIT_DIALOG_KEY);
                }
                if outcome.export_clicked {
                    // 打开导出对话框：列模板、选默认模板、立即跑一次校验（S4.7 §3.2）。
                    self.open_export_dialog();
                    ui.open_dialog(export::EXPORT_DIALOG_KEY);
                }
                if let Some(req) = outcome.folder_dialog_request {
                    self.pending_folder_request = Some(req);
                }
                if let Some(req) = self.pending_folder_request.take() {
                    let title = match req {
                        sidebar::OPEN_FOLDER_DIALOG_KEY => "打开项目目录",
                        sidebar::NEW_PROJECT_PARENT_DIALOG_KEY => "选择新建项目的父目录",
                        _ => "选择目录",
                    };
                    ui.show_file_dialog(req, FileDialog::open_folder().title(title));
                }

                if let Some(paths) = ui.file_dialog_result(sidebar::OPEN_FOLDER_DIALOG_KEY) {
                    if let Some(dir) = paths.first() {
                        self.handle_folder_dialog_result(sidebar::OPEN_FOLDER_DIALOG_KEY, dir);
                    }
                }
                if let Some(paths) = ui.file_dialog_result(sidebar::NEW_PROJECT_PARENT_DIALOG_KEY) {
                    if let Some(dir) = paths.first() {
                        self.handle_folder_dialog_result(
                            sidebar::NEW_PROJECT_PARENT_DIALOG_KEY,
                            dir,
                        );
                    }
                }

                let old_root = self.workspace.as_ref().map(|ws| ws.root.clone());
                let mut flushed_outcome: Option<FlushOutcome> = None;
                let mut before_switch = || {
                    attrs::flush_all(&mut self.editor, &mut self.project_attrs)
                        .map(|outcome| {
                            flushed_outcome = Some(outcome);
                        })
                        .map_err(|err| err.to_string())
                };
                sidebar::show_project_dialogs(
                    ui,
                    &mut self.workspace,
                    &mut self.sidebar_state,
                    &self.settings_path,
                    &mut before_switch,
                    &tokens,
                );
                if let Some(outcome) = flushed_outcome
                    && self.workspace.as_ref().map(|ws| ws.root.clone()) == old_root
                {
                    self.apply_flush_outcome(outcome);
                    self.history_dirty = true;
                }

                // 历史相关对话框（S4.6）：提交说明、回滚 / 删标签确认、清除历史两次确认、写锁提示。
                inspector::show_history_dialogs(ui, &mut self.history_ui, &tokens);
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
                export::show_export_dialog(ui, &mut self.export_ui, &tokens);
                export::show_missing_items_dialog(ui, &mut self.export_ui, &tokens);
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
    // 初始窗口主题取自应用级配置（与首帧 ui.set_theme 一致）。
    let options = Options::new("Docunexus")
        .size(WINDOW_WIDTH, WINDOW_HEIGHT)
        .min_size(WINDOW_MIN_WIDTH, WINDOW_MIN_HEIGHT)
        .theme(app.cpui_theme());
    cpui::run(options, app)?;
    Ok(())
}
