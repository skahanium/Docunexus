//! 导出编排层（S4.7 §3.1，不依赖 cpui）：磁盘 → 串联 → [`ExportOutcome::Ready`] /
//! [`ExportOutcome::Refused`]。
//!
//! 三件界面层不该各自重做的事：
//!
//! - **输入来源是磁盘，不是缓冲区**：导出前先 `flush()`（失败即停），然后读
//!   `docs/<doc-id>/正文.md` 与属性文件——导出的内容与一次提交会记录的内容一致。
//! - **串联顺序与 [`dnx-cli`] 的 `prepare` 相同**（核心管线 §4.1）：
//!   `load_meta → parse → load_font_config + load_fonts → load_template + validate_template
//!   → to_spec → with_family_overrides → validate →（无 error 才）number → render`。
//!   **不缓存**（核心管线 §7）：每次导出都用当前最新结果。
//! - **一次报全**：字体不可用时用内置默认模板的 `Spec` 把其余校验跑完；模板错误与正文诊断
//!   分开返回，不早停。有任何 error 级诊断或模板错误都**不产出 docx**（C-36、C-73）。
//!
//! 写盘由调用方在拿到目标路径后进行（[`dnx_doc::write_atomically`]，C-58）。
//!
//! 历史版本另存（§3.4）在目标文件所在目录建受控临时目录 `.dnx-export-<pid>-<seq>`，
//! 检出该版本后用**当前**的 `project.toml`、字体配置与选中的模板走同一条串联
//! （C-74：模板不进快照），离开作用域一定删掉临时目录。
//!
//! [`dnx-cli`]: ../../dnx-cli/src/pipeline.rs

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use dnx_core::{
    Diagnostic, Document, FontFamilies, Level, Meta, OutputCaps, Spec, Span, Template,
};
use dnx_doc::{
    BUILTIN_TEMPLATE_NAME, DocError, TemplateError, load_font_config, load_fonts, load_meta,
    load_template, number, parse, template_path, to_spec, validate, validate_template,
};
use dnx_docx::render;
use dnx_vcs::{ObjectId, Repository, VcsError};

use crate::autosave::SaveError;

/// 阶段 1 / 阶段 4 前的输出能力：表格与图片都还不支持，由校验期拦下
/// （与 `dnx-cli`、编辑区同一口径）。
const OUTPUT_CAPS: OutputCaps = OutputCaps {
    tables: false,
    images: false,
};

/// 导出用的模板：内置默认模板，或模板库里的一个模板（名字不含扩展名）。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum TemplateChoice {
    /// 内置默认模板 `标准公文`（纯代码内置，不在磁盘上）。
    #[default]
    Builtin,
    /// 模板库里的模板。
    Named(String),
}

impl TemplateChoice {
    /// 界面上显示的名字（内置默认模板写 `标准公文`）。
    pub fn label(&self) -> String {
        match self {
            Self::Builtin => BUILTIN_TEMPLATE_NAME.to_owned(),
            Self::Named(name) => name.clone(),
        }
    }

    /// 是否内置默认模板。
    pub fn is_builtin(&self) -> bool {
        matches!(self, Self::Builtin)
    }
}

/// 模板库里的一个模板及其校验结果（校验不通过的那些界面要列在末尾、不可选）。
#[derive(Debug, Clone)]
pub struct TemplateEntry {
    /// 模板名（不含 `.toml`）。
    pub name: String,
    /// 选中它时的取值。
    pub choice: TemplateChoice,
    /// 加载或值层校验的错误；空表示通过。
    pub errors: Vec<TemplateError>,
}

impl TemplateEntry {
    /// 是否通过校验。
    pub fn is_valid(&self) -> bool {
        self.errors.is_empty()
    }

    /// 下拉里的显示文字：不合法的带上“（校验不通过）”。
    pub fn label(&self) -> String {
        if self.is_valid() {
            self.name.clone()
        } else {
            format!("{}（校验不通过）", self.name)
        }
    }
}

/// 读模板库目录：每个 `.toml` 一条，按名字排序，校验结果一并带上。
///
/// 目录不存在或读不出时返回空列表——模板库为空是正常情形（只有内置默认模板）。
pub fn list_templates(dir: &Path) -> Vec<TemplateEntry> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut paths: Vec<(String, PathBuf)> = entries
        .filter_map(|entry| entry.ok().map(|entry| entry.path()))
        .filter(|path| {
            path.is_file()
                && path
                    .extension()
                    .and_then(|ext| ext.to_str())
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("toml"))
        })
        .filter_map(|path| {
            let name = path.file_stem()?.to_str()?.to_owned();
            Some((name, path))
        })
        .collect();
    paths.sort();
    paths
        .into_iter()
        .map(|(name, path)| {
            let errors = match load_template(&path) {
                Ok(template) => validate_template(&template),
                Err(errors) => errors,
            };
            TemplateEntry {
                choice: TemplateChoice::Named(name.clone()),
                name,
                errors,
            }
        })
        .collect()
}

/// 按 §3.1 的规则决定导出用哪个模板。
///
/// `ui.toml` 的 `default_template` 指向的模板存在就用它（**存在但不合法不悄悄换回默认**，
/// 由导出时的模板校验按 C-73 拒绝并说明是哪一条）；键没写、名字指向不存在的模板、或名字
/// 本身不合法（越出模板目录）时用内置默认模板 `标准公文`。
pub fn resolve_template(default_template: Option<&str>, dir: &Path) -> TemplateChoice {
    let Some(name) = default_template else {
        return TemplateChoice::Builtin;
    };
    if name == BUILTIN_TEMPLATE_NAME {
        return TemplateChoice::Builtin;
    }
    match template_path(dir, name) {
        Ok(path) if path.is_file() => TemplateChoice::Named(name.to_owned()),
        _ => TemplateChoice::Builtin,
    }
}

/// 一次导出 / 校验需要的全部输入——**全部来自磁盘**。
#[derive(Debug, Clone)]
pub struct ExportInputs {
    /// 正文 `正文.md`。
    pub body: PathBuf,
    /// 文档级属性 `属性.toml`。
    pub doc_meta: PathBuf,
    /// 当前项目的 `project.toml`。
    pub project_toml: PathBuf,
    /// 当前字体配置 `fonts.toml`。
    pub fonts_toml: PathBuf,
    /// 公文目录：图片 `src` 相对它解析（C-59）。
    pub doc_dir: PathBuf,
    /// 选中的模板。
    pub template: TemplateChoice,
    /// 模板库目录。
    pub template_dir: PathBuf,
}

/// 导出结果：通过（docx 字节）或拒绝（正文诊断与模板错误分开）。
#[derive(Debug)]
pub enum ExportOutcome {
    /// 校验通过，可以写盘。
    Ready {
        /// docx 字节（未写盘；写盘由调用方做）。
        docx: Vec<u8>,
        /// 剩下的警告级诊断（不阻止导出）。
        warnings: Vec<Diagnostic>,
        /// 实际取用的模板名。
        template: String,
    },
    /// 被拒绝：没有任何 docx 字节。
    Refused {
        /// 正文、属性与字体的全部诊断（含 error 与 warning）。
        diagnostics: Vec<Diagnostic>,
        /// 模板的加载 / 校验错误。
        template_errors: Vec<TemplateError>,
        /// 实际取用的模板名。
        template: String,
    },
}

impl ExportOutcome {
    /// 是否通过校验。
    pub fn is_ready(&self) -> bool {
        matches!(self, Self::Ready { .. })
    }

    /// docx 字节（被拒绝时为 `None`）。
    pub fn docx(&self) -> Option<&[u8]> {
        match self {
            Self::Ready { docx, .. } => Some(docx),
            Self::Refused { .. } => None,
        }
    }

    /// 实际取用的模板名。
    pub fn template(&self) -> &str {
        match self {
            Self::Ready { template, .. } | Self::Refused { template, .. } => template,
        }
    }
}

/// 一条诊断的显示行：级别、位置（第 N 行第 M 列）、消息。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiagnosticView {
    /// 级别。
    pub level: Level,
    /// 位置文字；没有跨度的诊断（属性、字体、页码类）为 `None`。
    pub position: Option<String>,
    /// 消息。
    pub message: String,
}

/// 一次校验的结果（导出对话框的“校验结果区”）。
#[derive(Debug, Clone, Default)]
pub struct ExportCheck {
    /// 实际取用的模板名。
    pub template: String,
    /// 全部诊断的显示行（级别、位置、消息）。
    pub views: Vec<DiagnosticView>,
    /// 模板错误（每条一句）。
    pub template_errors: Vec<String>,
    /// error 级诊断条数。
    pub error_count: usize,
    /// warning 级诊断条数。
    pub warning_count: usize,
    /// 是否可以导出（无 error、无模板错误、输入齐全）。
    pub can_export: bool,
}

/// 导出失败的原因：不是“校验不通过”，而是根本没法跑完串联。
#[derive(Debug)]
pub enum ExportError {
    /// 动手前落盘失败（正文或属性没写下去）。
    Save(SaveError),
    /// 读不出输入文件（正文、字体配置）。
    Read {
        /// 出错的文件。
        path: PathBuf,
        /// 底层 IO 错误消息。
        reason: String,
    },
    /// 模板名不合法（越出模板目录）。
    TemplateName(String),
    /// 渲染失败。
    Render(String),
    /// 历史版本检出失败（库层错误原样透出）。
    Vcs(VcsError),
    /// 建不出受控临时目录。
    Staging {
        /// 临时目录（或输出目录）。
        path: PathBuf,
        /// 原因。
        reason: String,
    },
}

impl std::fmt::Display for ExportError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Save(err) => write!(f, "{err}"),
            Self::Read { path, reason } => write!(f, "读不出 {}：{reason}", path.display()),
            Self::TemplateName(reason) => write!(f, "{reason}"),
            Self::Render(reason) => write!(f, "渲染失败：{reason}"),
            Self::Vcs(err) => write!(f, "{err}"),
            Self::Staging { path, reason } => {
                write!(f, "建临时目录失败（{}）：{reason}", path.display())
            }
        }
    }
}

impl std::error::Error for ExportError {}

/// 只读校验：读盘跑完串联，**不落盘、不写任何文件**（打开导出对话框时用）。
pub fn check(inputs: &ExportInputs) -> Result<ExportCheck, ExportError> {
    Ok(to_check(prepare(inputs)?))
}

/// 先落盘再校验（点“导出…”时用：对话框开着时正文可能又变了）。
pub fn check_flushed(
    flush: &mut dyn FnMut() -> Result<(), SaveError>,
    inputs: &ExportInputs,
) -> Result<ExportCheck, ExportError> {
    flush().map_err(ExportError::Save)?;
    check(inputs)
}

/// 导出：先 `flush()`（失败即停），再读盘跑完串联；通过才渲染出 docx 字节。
///
/// **不写盘**——目标路径由调用方拿到后用 [`dnx_doc::write_atomically`] 原子写（C-58）。
pub fn export(
    flush: &mut dyn FnMut() -> Result<(), SaveError>,
    inputs: &ExportInputs,
) -> Result<ExportOutcome, ExportError> {
    flush().map_err(ExportError::Save)?;
    finish(prepare(inputs)?)
}

/// 历史版本另存为 docx 的输入（S4.7 §3.4）。
#[derive(Debug, Clone)]
pub struct VersionExportInputs {
    /// 要另存的那个提交。
    pub commit: ObjectId,
    /// 目标 docx 路径（临时目录建在它所在的目录）。
    pub target: PathBuf,
    /// **当前**项目的 `project.toml`。
    pub project_toml: PathBuf,
    /// **当前**字体配置。
    pub fonts_toml: PathBuf,
    /// **当前**选中的模板（模板不进快照，C-74）。
    pub template: TemplateChoice,
    /// 模板库目录。
    pub template_dir: PathBuf,
}

/// 把历史版本另存为 docx：检出到目标文件同目录的受控临时目录，用当前的项目属性、
/// 字体配置与模板走同一条串联；**无论成功失败，离开时删除临时目录**。
///
/// 不写盘：返回的 docx 字节由调用方原子写到 [`VersionExportInputs::target`]。
pub fn export_version(
    repo: &Repository,
    inputs: &VersionExportInputs,
) -> Result<ExportOutcome, ExportError> {
    let staging = StagingDir::new(&inputs.target)?;
    repo.export_version(inputs.commit, staging.path())
        .map_err(ExportError::Vcs)?;
    let staged = ExportInputs {
        body: staging.path().join("正文.md"),
        doc_meta: staging.path().join("属性.toml"),
        project_toml: inputs.project_toml.clone(),
        fonts_toml: inputs.fonts_toml.clone(),
        doc_dir: staging.path().to_path_buf(),
        template: inputs.template.clone(),
        template_dir: inputs.template_dir.clone(),
    };
    // 历史版本的正文与属性来自版本库，没有“未落盘的缓冲区”要落盘。
    let mut nothing_to_flush = || Ok(());
    export(&mut nothing_to_flush, &staged)
}

/// 导出对话框的默认文件名：当前生效的公文标题 + `.docx`。
///
/// 标题为空时用 `未命名公文`；Windows 文件名里非法的字符换成 `_`。
pub fn default_file_name(title: &str) -> String {
    let mut name: String = title
        .trim()
        .chars()
        .map(|ch| match ch {
            '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '_',
            control if control.is_control() => '_',
            other => other,
        })
        .collect();
    if name.is_empty() {
        name = "未命名公文".to_owned();
    }
    name.push_str(".docx");
    name
}

/// 字节偏移 → （行号, 列号），都从 1 开始；**列按字符计**（多字节字符算一个）。
///
/// 偏移越过末尾时给末尾位置；偏移落在一个多字节字符中间时算那个字符的起点。
pub fn line_col(source: &str, offset: usize) -> (usize, usize) {
    let mut line = 1;
    let mut column = 1;
    for (index, ch) in source.char_indices() {
        if index >= offset {
            break;
        }
        if ch == '\n' {
            line += 1;
            column = 1;
        } else {
            column += 1;
        }
    }
    (line, column)
}

/// 诊断的位置文字：`第 N 行第 M 列`；没有跨度的诊断返回 `None`。
pub fn position_text(source: &str, span: Option<Span>) -> Option<String> {
    let span = span?;
    let (line, column) = line_col(source, span.start);
    Some(format!("第 {line} 行第 {column} 列"))
}

/// 解析失败时把 `DocError` 里的跨度取出来（其余变体没有正文跨度）。
fn doc_error_span(err: &DocError) -> Option<Span> {
    match err {
        DocError::Unsupported { span, .. }
        | DocError::TooManyCells { span, .. }
        | DocError::AttachmentWithoutTitle { span } => Some(*span),
        DocError::EmptySection { span, .. } => *span,
        _ => None,
    }
}

fn error_diagnostic(span: Option<Span>, message: String) -> Diagnostic {
    Diagnostic {
        level: Level::Error,
        span,
        message,
    }
}

/// 跑完串联的中间结果。
struct Prepared {
    template: String,
    diagnostics: Vec<Diagnostic>,
    template_errors: Vec<TemplateError>,
    source: String,
    renderable: Option<Renderable>,
}

/// 可以渲染出 docx 的那一组输入。
struct Renderable {
    document: Document,
    meta: Meta,
    spec: Spec,
    families: FontFamilies,
}

/// 读盘并跑完校验（不渲染、不写盘）。
fn prepare(inputs: &ExportInputs) -> Result<Prepared, ExportError> {
    let source = std::fs::read_to_string(&inputs.body).map_err(|err| ExportError::Read {
        path: inputs.body.clone(),
        reason: err.to_string(),
    })?;

    // 模板：加载与值层校验都在这里（C-73）。选中模板不合法**不**回退内置默认模板。
    let mut template_errors: Vec<TemplateError> = Vec::new();
    let template: Option<Template> = match &inputs.template {
        TemplateChoice::Builtin => None,
        TemplateChoice::Named(name) => {
            let path = template_path(&inputs.template_dir, name).map_err(ExportError::TemplateName)?;
            match load_template(&path) {
                Ok(template) => {
                    let errors = validate_template(&template);
                    if errors.is_empty() {
                        Some(template)
                    } else {
                        template_errors.extend(errors);
                        None
                    }
                }
                Err(errors) => {
                    template_errors.extend(errors);
                    None
                }
            }
        }
    };

    let mut diagnostics: Vec<Diagnostic> = Vec::new();

    // 属性：读不出或不合法（缺标题、空标题等）算拒绝，理由进诊断清单。
    let meta = match load_meta(&inputs.project_toml, &inputs.doc_meta) {
        Ok(meta) => Some(meta),
        Err(err) => {
            diagnostics.push(error_diagnostic(None, format!("属性读取失败：{err}")));
            None
        }
    };

    // 正文：解析失败同样算拒绝（结构性错误，解析器一次只报一个）。
    let document = match parse(&source) {
        Ok(document) => Some(document),
        Err(err) => {
            diagnostics.push(error_diagnostic(
                doc_error_span(&err),
                format!("正文解析失败：{err}"),
            ));
            None
        }
    };

    // 字体配置 → 字体集。坏文件逐个报诊断（C-19），其余校验照跑。
    let font_config = load_font_config(&inputs.fonts_toml).map_err(|err| ExportError::Read {
        path: inputs.fonts_toml.clone(),
        reason: err.to_string(),
    })?;
    let fonts = match load_fonts(&font_config) {
        Ok(set) => Some(set),
        Err(font_diagnostics) => {
            diagnostics.extend(font_diagnostics);
            None
        }
    };

    // `Spec` 与写进 docx 的字体名。字体不可用时按内置默认模板校验其余项。
    let (spec, families, effective) = match &fonts {
        Some(fonts) => {
            let default_template = Template::default();
            let (spec, families) = to_spec(template.as_ref().unwrap_or(&default_template), fonts);
            // 模板覆盖了字体 → 换成 GDI 读到的字形数据源，缺字检查才覆盖模板字体（D-16）。
            match fonts.with_family_overrides(&families) {
                Ok(effective) => (spec, Some(families), Some(effective)),
                Err(errors) => {
                    for error in errors {
                        diagnostics.push(error_diagnostic(
                            None,
                            format!("模板字体不可用：{error}"),
                        ));
                    }
                    (spec, Some(families), None)
                }
            }
        }
        None => (Spec::standard(), None, None),
    };

    if let (Some(document), Some(meta)) = (document.as_ref(), meta.as_ref()) {
        let mut body_diagnostics = validate(
            document,
            meta,
            &spec,
            effective.as_ref(),
            &inputs.doc_dir,
            OUTPUT_CAPS,
        );
        diagnostics.append(&mut body_diagnostics);
    }

    let renderable = match (document, meta, families) {
        (Some(document), Some(meta), Some(families)) => Some(Renderable {
            document,
            meta,
            spec,
            families,
        }),
        _ => None,
    };

    Ok(Prepared {
        template: inputs.template.label(),
        diagnostics,
        template_errors,
        source,
        renderable,
    })
}

/// 通过才编号并渲染；有任何 error 或模板错误都返回 `Refused`（不产出 docx）。
fn finish(prepared: Prepared) -> Result<ExportOutcome, ExportError> {
    let Prepared {
        template,
        diagnostics,
        template_errors,
        renderable,
        ..
    } = prepared;
    let has_error = diagnostics
        .iter()
        .any(|diagnostic| diagnostic.level == Level::Error)
        || !template_errors.is_empty();
    let Some(mut renderable) = renderable.filter(|_| !has_error) else {
        return Ok(ExportOutcome::Refused {
            diagnostics,
            template_errors,
            template,
        });
    };

    number(&mut renderable.document);
    let docx = render(
        &renderable.document,
        &renderable.meta,
        &renderable.spec,
        &renderable.families,
    )
    .map_err(|err| ExportError::Render(err.to_string()))?;
    Ok(ExportOutcome::Ready {
        docx: docx.to_package().to_zip(),
        warnings: diagnostics,
        template,
    })
}

/// 把中间结果整理成界面要显示的校验结果。
fn to_check(prepared: Prepared) -> ExportCheck {
    let Prepared {
        template,
        diagnostics,
        template_errors,
        source,
        renderable,
    } = prepared;
    let mut error_count = 0;
    let mut warning_count = 0;
    let mut views = Vec::with_capacity(diagnostics.len());
    for diagnostic in &diagnostics {
        match diagnostic.level {
            Level::Error => error_count += 1,
            Level::Warning => warning_count += 1,
        }
        views.push(DiagnosticView {
            level: diagnostic.level,
            position: position_text(&source, diagnostic.span),
            message: diagnostic.message.clone(),
        });
    }
    ExportCheck {
        can_export: error_count == 0 && template_errors.is_empty() && renderable.is_some(),
        template,
        views,
        template_errors: template_errors.iter().map(ToString::to_string).collect(),
        error_count,
        warning_count,
    }
}

/// 历史版本另存用的受控临时目录：建在目标文件所在目录，离开作用域一定删掉。
struct StagingDir {
    path: PathBuf,
}

impl StagingDir {
    fn new(near: &Path) -> Result<Self, ExportError> {
        static SEQUENCE: AtomicU32 = AtomicU32::new(0);
        if near.file_name().is_none() {
            return Err(ExportError::Staging {
                path: near.to_path_buf(),
                reason: "输出路径没有文件名".to_owned(),
            });
        }
        let parent = match near.parent() {
            Some(parent) if !parent.as_os_str().is_empty() => parent,
            _ => Path::new("."),
        };
        if !parent.is_dir() {
            return Err(ExportError::Staging {
                path: parent.to_path_buf(),
                reason: "输出目录不存在".to_owned(),
            });
        }
        let path = parent.join(format!(
            ".dnx-export-{}-{}",
            std::process::id(),
            SEQUENCE.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir(&path).map_err(|err| ExportError::Staging {
            path: path.clone(),
            reason: err.to_string(),
        })?;
        Ok(Self { path })
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for StagingDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::write_fonts_toml;
    use dnx_doc::{DocMeta, ProjectMeta, save_doc_meta, save_project_meta};
    use dnx_vcs::ObjectId;
    use std::sync::atomic::AtomicU64;

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(tag: &str) -> Self {
            static SEQ: AtomicU64 = AtomicU64::new(0);
            let seq = SEQ.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!(
                "dnx-export-test-{}-{seq}-{tag}",
                std::process::id()
            ));
            std::fs::create_dir_all(&dir).expect("建临时目录");
            Self(dir)
        }

        fn join(&self, name: &str) -> PathBuf {
            self.0.join(name)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            std::fs::remove_dir_all(&self.0).ok();
        }
    }

    const DOC_ID: &str = "doc-export";

    /// 一份合法的项目 + 公文 + 字体配置 + 空模板库。
    struct Fixture {
        dir: TempDir,
        root: PathBuf,
        doc_dir: PathBuf,
        body: PathBuf,
        doc_meta: PathBuf,
        project_toml: PathBuf,
        fonts_toml: PathBuf,
        templates: PathBuf,
    }

    fn fixture(tag: &str, body: &str) -> Fixture {
        let dir = TempDir::new(tag);
        let root = dir.join("项目");
        let doc_dir = root.join("docs").join(DOC_ID);
        std::fs::create_dir_all(&doc_dir).expect("建公文目录");
        let project_toml = root.join("project.toml");
        save_project_meta(
            &project_toml,
            &ProjectMeta {
                name: Some("导出项目".to_owned()),
                title: Some("项目默认标题".to_owned()),
                signature: Some("某某办公室".to_owned()),
                date: None,
            },
        )
        .expect("写项目属性");
        let doc_meta = doc_dir.join("属性.toml");
        save_doc_meta(
            &doc_meta,
            &DocMeta {
                doc_id: DOC_ID.to_owned(),
                title: Some("导出测试公文".to_owned()),
                signature: Some("某某市人民政府办公室".to_owned()),
                date: Some("2026年12月31日".to_owned()),
            },
        )
        .expect("写文档属性");
        let body_path = doc_dir.join("正文.md");
        std::fs::write(&body_path, body).expect("写正文");
        let fonts_toml = write_fonts_toml(&dir.0);
        let templates = dir.join("templates");
        std::fs::create_dir_all(&templates).expect("建模板库目录");
        Fixture {
            dir,
            root,
            doc_dir,
            body: body_path,
            doc_meta,
            project_toml,
            fonts_toml,
            templates,
        }
    }

    impl Fixture {
        fn inputs(&self, template: TemplateChoice) -> ExportInputs {
            ExportInputs {
                body: self.body.clone(),
                doc_meta: self.doc_meta.clone(),
                project_toml: self.project_toml.clone(),
                fonts_toml: self.fonts_toml.clone(),
                doc_dir: self.doc_dir.clone(),
                template,
                template_dir: self.templates.clone(),
            }
        }

        fn no_flush() -> impl FnMut() -> Result<(), SaveError> {
            || Ok(())
        }

        fn document_xml(docx: &[u8]) -> String {
            let parts = dnx_docx::zip::read_zip(docx).expect("应能读回 docx");
            parts
                .iter()
                .find(|part| part.name == "word/document.xml")
                .map(|part| String::from_utf8_lossy(&part.data).into_owned())
                .expect("应有 document.xml")
        }
    }

    const CLEAN_BODY: &str = "# 导出测试公文\n\n各地区、各部门要认真贯彻执行本通知要求。\n";

    #[test]
    fn a_clean_document_is_ready_and_reads_back_with_every_part() {
        let fx = fixture("ready", CLEAN_BODY);
        let outcome = export(&mut Fixture::no_flush(), &fx.inputs(TemplateChoice::Builtin))
            .expect("串联应跑完");
        assert!(outcome.is_ready(), "合法公文应通过：{outcome:?}");
        let docx = outcome.docx().expect("应有 docx 字节");
        let parts = dnx_docx::zip::read_zip(docx).expect("应能读回");
        let mut names: Vec<&str> = parts.iter().map(|part| part.name.as_str()).collect();
        names.sort_unstable();
        assert_eq!(
            names,
            [
                "[Content_Types].xml",
                "_rels/.rels",
                "word/_rels/document.xml.rels",
                "word/document.xml",
                "word/footer1.xml",
                "word/footer2.xml",
                "word/settings.xml",
                "word/styles.xml",
            ],
            "最小部件集 8 个"
        );
        assert_eq!(outcome.template(), "标准公文");
    }

    #[test]
    fn a_heading_skip_is_refused_and_the_caller_writes_nothing() {
        let fx = fixture("skip", "# 一级标题\n\n### 三级标题\n\n正文一段。\n");
        let target = fx.dir.join("不该出现.docx");
        let outcome = export(&mut Fixture::no_flush(), &fx.inputs(TemplateChoice::Builtin))
            .expect("串联应跑完");
        let ExportOutcome::Refused { diagnostics, .. } = &outcome else {
            panic!("标题跳级应被拒绝：{outcome:?}");
        };
        assert!(
            diagnostics
                .iter()
                .any(|d| d.level == Level::Error && d.message.contains("跳到")),
            "诊断里应有跳级那条：{diagnostics:?}"
        );
        assert!(outcome.docx().is_none(), "被拒绝时没有 docx 字节");
        assert!(!target.exists(), "调用方没有写任何文件");
    }

    #[test]
    fn a_document_without_a_title_is_refused() {
        let fx = fixture("no-title", CLEAN_BODY);
        save_doc_meta(
            &fx.doc_meta,
            &DocMeta {
                doc_id: DOC_ID.to_owned(),
                title: Some(String::new()),
                signature: None,
                date: None,
            },
        )
        .expect("改文档属性");
        let outcome = export(&mut Fixture::no_flush(), &fx.inputs(TemplateChoice::Builtin))
            .expect("串联应跑完");
        let ExportOutcome::Refused { diagnostics, .. } = &outcome else {
            panic!("空标题应被拒绝：{outcome:?}");
        };
        assert!(
            diagnostics
                .iter()
                .any(|d| d.level == Level::Error && d.message.contains("属性读取失败")),
            "应报属性读取失败：{diagnostics:?}"
        );
    }

    #[test]
    fn an_invalid_selected_template_is_refused_without_falling_back() {
        let fx = fixture("bad-template", CLEAN_BODY);
        std::fs::write(
            fx.templates.join("坏模板.toml"),
            "[page]\nfooter_mm = 40\nmargin_bottom_mm = 35\n",
        )
        .expect("写坏模板");
        let outcome = export(
            &mut Fixture::no_flush(),
            &fx.inputs(TemplateChoice::Named("坏模板".to_owned())),
        )
        .expect("串联应跑完");
        let ExportOutcome::Refused {
            template_errors,
            template,
            ..
        } = &outcome
        else {
            panic!("不合法模板应被拒绝：{outcome:?}");
        };
        assert_eq!(template, "坏模板", "不回退到内置默认模板");
        let text = template_errors
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            text.contains("footer_mm") && text.contains("下边距"),
            "应说明是哪一条：{text}"
        );
        assert!(outcome.docx().is_none());
    }

    #[test]
    fn a_default_template_key_pointing_at_nothing_uses_the_builtin_one() {
        let fx = fixture("missing-template", CLEAN_BODY);
        assert_eq!(
            resolve_template(Some("这个模板并不存在"), &fx.templates),
            TemplateChoice::Builtin
        );
        assert_eq!(resolve_template(None, &fx.templates), TemplateChoice::Builtin);
        let outcome = export(&mut Fixture::no_flush(), &fx.inputs(TemplateChoice::Builtin))
            .expect("串联应跑完");
        assert!(outcome.is_ready(), "应能用内置默认模板导出：{outcome:?}");
    }

    #[test]
    fn export_flushes_first_and_reads_what_was_written_to_disk() {
        let fx = fixture("flush", "# 旧标题\n\n旧正文一段。\n");
        let flushed = "# 落盘后的标题\n\n落盘后的正文一段。\n".to_owned();
        let mut flush_calls = 0;
        let mut flush = || {
            flush_calls += 1;
            std::fs::write(&fx.body, &flushed).map_err(|err| SaveError {
                path: fx.body.clone(),
                reason: err.to_string(),
            })
        };
        let outcome = export(&mut flush, &fx.inputs(TemplateChoice::Builtin)).expect("串联应跑完");
        assert_eq!(flush_calls, 1, "导出前应先落盘一次");
        assert!(outcome.is_ready(), "{outcome:?}");
        let on_disk = std::fs::read(&fx.body).expect("读正文");
        assert_eq!(on_disk, flushed.as_bytes(), "磁盘上应是落盘后的内容");
        assert_eq!(
            ObjectId::hash(&on_disk),
            ObjectId::hash(flushed.as_bytes()),
            "导出读的是落盘后的文件"
        );
        let document = Fixture::document_xml(outcome.docx().expect("应有 docx"));
        assert!(document.contains("落盘后的正文一段"), "{document}");
        assert!(!document.contains("旧正文一段"), "不应导出落盘前的内容");
    }

    #[test]
    fn a_failing_flush_stops_the_export() {
        let fx = fixture("flush-fail", CLEAN_BODY);
        let mut flush = || {
            Err(SaveError {
                path: fx.body.clone(),
                reason: "磁盘只读".to_owned(),
            })
        };
        let err = export(&mut flush, &fx.inputs(TemplateChoice::Builtin)).expect_err("落盘失败应报错");
        assert!(matches!(err, ExportError::Save(_)), "{err}");
        assert!(err.to_string().contains("磁盘只读"), "{err}");
    }

    #[test]
    fn byte_offsets_become_line_and_character_columns() {
        // 首行。
        assert_eq!(line_col("abc", 0), (1, 1));
        assert_eq!(line_col("abc", 2), (1, 3));
        // 跨行。
        assert_eq!(line_col("ab\ncd", 3), (2, 1));
        assert_eq!(line_col("ab\ncd", 4), (2, 2));
        // 多字节字符：列按字符计。
        assert_eq!(line_col("公文标题", 3), (1, 2));
        assert_eq!(line_col("公文\n标题", 7), (2, 1));
        assert_eq!(line_col("公文\n标题", 10), (2, 2));
        // 无跨度。
        assert_eq!(position_text("abc", None), None);
        assert_eq!(
            position_text("ab\ncd", Some(Span { start: 3, end: 5 })),
            Some("第 2 行第 1 列".to_owned())
        );
        // 偏移越过末尾时给末尾位置。
        assert_eq!(line_col("ab", 99), (1, 3));
    }

    #[test]
    fn a_historical_version_exports_with_the_current_template_and_leaves_no_staging() {
        let fx = fixture("version", CLEAN_BODY);
        let repo = Repository::init(&fx.root).expect("初始化版本库");

        // v1：样例公文原样。
        let v1 = repo
            .commit(DOC_ID, &fx.doc_dir, "v1")
            .expect("提交 v1");

        // v2：标题与正文都改了。
        std::fs::write(
            &fx.body,
            "# 第二版标题\n\n第二版追加的一段。\n",
        )
        .expect("改正文");
        save_doc_meta(
            &fx.doc_meta,
            &DocMeta {
                doc_id: DOC_ID.to_owned(),
                title: Some("第二版标题".to_owned()),
                signature: Some("某某市人民政府办公室".to_owned()),
                date: Some("2026年12月31日".to_owned()),
            },
        )
        .expect("改属性");
        repo.commit(DOC_ID, &fx.doc_dir, "v2").expect("提交 v2");

        // 当前选中的模板：上边距 40 mm（内置默认模板是 37 mm）。
        std::fs::write(
            fx.templates.join("内部稿.toml"),
            "[page]\nmargin_top_mm = 40\n",
        )
        .expect("写模板");
        assert!(
            list_templates(&fx.templates)
                .iter()
                .any(|entry| entry.name == "内部稿" && entry.is_valid()),
            "模板库应列出内部稿"
        );

        let out_dir = fx.dir.join("输出");
        std::fs::create_dir_all(&out_dir).expect("建输出目录");
        let target = out_dir.join("v1.docx");
        let outcome = export_version(
            &repo,
            &VersionExportInputs {
                commit: v1.id,
                target: target.clone(),
                project_toml: fx.project_toml.clone(),
                fonts_toml: fx.fonts_toml.clone(),
                template: TemplateChoice::Named("内部稿".to_owned()),
                template_dir: fx.templates.clone(),
            },
        )
        .expect("历史版本另存应跑完");
        assert!(outcome.is_ready(), "{outcome:?}");
        let document = Fixture::document_xml(outcome.docx().expect("应有 docx"));

        // 正文与标题是 v1 的，不是 v2 的。
        assert!(document.contains("导出测试公文"), "标题应是 v1 的：{document}");
        assert!(!document.contains("第二版标题"), "不应出现 v2 的标题");
        assert!(!document.contains("第二版追加的一段"), "不应出现 v2 的正文");

        // 页面参数是当前模板的：内部稿上边距 40 mm，内置默认模板 37 mm。
        let top = dnx_core::units::round_to_i32(dnx_core::units::mm_to_twips(40.0));
        let default_top = dnx_core::units::round_to_i32(dnx_core::units::mm_to_twips(37.0));
        assert_ne!(top, default_top);
        assert!(
            document.contains(&format!("w:top=\"{top}\"")),
            "应按当前模板的页边距导出，而不是默认模板的 {default_top}"
        );

        // 临时目录已删除。
        let leftovers: Vec<String> = std::fs::read_dir(&out_dir)
            .expect("读输出目录")
            .filter_map(|entry| entry.ok())
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .filter(|name| name.starts_with(".dnx-export-"))
            .collect();
        assert!(leftovers.is_empty(), "临时目录应被删除：{leftovers:?}");
    }

    #[test]
    fn the_default_file_name_uses_the_title_and_stays_a_valid_file_name() {
        assert_eq!(default_file_name("关于做好2026年度工作的通知"), "关于做好2026年度工作的通知.docx");
        assert_eq!(default_file_name("  "), "未命名公文.docx");
        assert_eq!(default_file_name("A/B:C*D"), "A_B_C_D.docx");
    }

    #[test]
    fn listing_templates_reports_invalid_ones_with_their_reason() {
        let fx = fixture("list", CLEAN_BODY);
        std::fs::write(fx.templates.join("好模板.toml"), "[page]\nline_pt = 30\n").unwrap();
        std::fs::write(fx.templates.join("坏模板.toml"), "[page]\nline_pt = 999\n").unwrap();
        let entries = list_templates(&fx.templates);
        let names: Vec<&str> = entries.iter().map(|entry| entry.name.as_str()).collect();
        assert_eq!(names, vec!["坏模板", "好模板"], "按名字排序");
        let bad = &entries[0];
        assert!(!bad.is_valid(), "行距越界应不通过");
        assert!(bad.label().contains("校验不通过"), "{}", bad.label());
        assert!(entries[1].is_valid());
    }
}
