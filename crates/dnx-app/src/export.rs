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

use std::fmt;

use dnx_core::{
    Align, Diagnostic, Document, FontFamilies, Level, Meta, OutputCaps, Spec, Span, Template,
    TemplateFonts, TemplatePage, TemplatePageNumber, TemplateStyle, TemplateStyles,
};
use dnx_doc::{
    BUILTIN_TEMPLATE_NAME, DocError, TemplateError, load_font_config, load_fonts, load_meta,
    load_template, number, parse, save_template, template_name_problem, template_path, to_spec,
    validate, validate_template,
};
use dnx_docx::render;
use dnx_vcs::{ObjectId, Repository, VcsError};

use crate::autosave::SaveError;
use crate::settings::{AppSettings, SettingsError, load_settings, save_settings};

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
            if name == BUILTIN_TEMPLATE_NAME {
                return None;
            }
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

// ============================================================================
// S4.8 模板库：列表、五项操作与字段表单（编排层，不依赖 cpui）
// ============================================================================

/// 模板库列表里一条模板的状态。
#[derive(Debug, Clone, PartialEq)]
pub enum TemplateStatus {
    /// 内置默认模板 `标准公文`（纯代码内置，不在磁盘上）。
    Builtin,
    /// 加载与校验都通过；携带解析出的 `Template` 供编辑器载入。
    Available(Box<Template>),
    /// 加载或校验不通过；照常列出并带原因。
    Invalid(Vec<TemplateError>),
}

impl TemplateStatus {
    /// 是否通过校验（内置默认模板恒为通过）。
    pub fn is_valid(&self) -> bool {
        !matches!(self, Self::Invalid(_))
    }
}

/// 模板库列表里的一项（§3.2）：第一项固定是内置默认模板。
#[derive(Debug, Clone, PartialEq)]
pub struct TemplateListItem {
    /// 模板名（不含 `.toml`）。
    pub name: String,
    /// 选中它时的取值。
    pub choice: TemplateChoice,
    /// 内置 / 可用 / 不合法。
    pub status: TemplateStatus,
}

impl TemplateListItem {
    /// 是否通过校验。
    pub fn is_valid(&self) -> bool {
        self.status.is_valid()
    }
}

/// 读模板库列表（不缓存，核心管线 §7）：
///
/// - 第一项固定是内置默认模板 `标准公文`（纯代码内置）；
/// - 其余是目录下的 `*.toml`，按模板名的 UTF-8 字节序（Rust `String` 的 `Ord`）升序；
/// - 目录不存在视为没有自定义模板；非 `.toml` 文件与名为 `标准公文.toml` 的文件不出现。
pub fn template_library_list(dir: &Path) -> Vec<TemplateListItem> {
    let mut list = vec![TemplateListItem {
        name: BUILTIN_TEMPLATE_NAME.to_owned(),
        choice: TemplateChoice::Builtin,
        status: TemplateStatus::Builtin,
    }];
    list.extend(list_templates(dir).into_iter().map(|entry| {
        let status = if entry.is_valid() {
            let template = template_path(dir, &entry.name)
                .map_err(|_| ())
                .and_then(|path| load_template(&path).map_err(|_| ()))
                .ok();
            match template {
                Some(template) => TemplateStatus::Available(Box::new(template)),
                None => TemplateStatus::Invalid(vec![TemplateError::Unreadable {
                    path: dir.join(format!("{}.toml", entry.name)),
                    reason: "模板文件读取后状态不一致".to_owned(),
                }]),
            }
        } else {
            TemplateStatus::Invalid(entry.errors)
        };
        TemplateListItem {
            name: entry.name,
            choice: entry.choice,
            status,
        }
    }));
    list
}

/// 模板库操作失败的原因（界面原样显示 `Display` 文案与逐条错误）。
#[derive(Debug)]
pub enum TemplateOpError {
    /// 模板名不合法或目标已存在或不允许对内建模板做此操作。
    Name(String),
    /// 取值校验或加载不通过（逐条列出）。
    Validation(Vec<TemplateError>),
    /// 输入框里的文本不是数值。
    Input(String),
    /// 文件改名 / 删除 / 建目录等 IO 失败。
    Io(String),
    /// `ui.toml` 读写失败（显示原因原文）。
    Settings(SettingsError),
}

impl fmt::Display for TemplateOpError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Name(msg) | Self::Io(msg) | Self::Input(msg) => write!(f, "{msg}"),
            Self::Validation(errors) => {
                write!(f, "模板校验未通过（未写盘）：")?;
                for (index, err) in errors.iter().enumerate() {
                    if index == 0 {
                        write!(f, "{err}")?;
                    } else {
                        write!(f, "；{err}")?;
                    }
                }
                Ok(())
            }
            Self::Settings(err) => write!(f, "{err}"),
        }
    }
}

impl std::error::Error for TemplateOpError {}

impl From<SettingsError> for TemplateOpError {
    fn from(err: SettingsError) -> Self {
        Self::Settings(err)
    }
}

/// 模板名 → `<目录>/<名字>.toml`（名字越界时返回 `None`）。
pub fn template_path_checked(dir: &Path, name: &str) -> Option<PathBuf> {
    template_path(dir, name).ok()
}

/// 校验一个自定义模板名（非内置名）并给出目标路径；目标已存在时报错。
fn new_template_target(dir: &Path, name: &str) -> Result<PathBuf, TemplateOpError> {
    if name == BUILTIN_TEMPLATE_NAME {
        return Err(TemplateOpError::Name(format!(
            "「{BUILTIN_TEMPLATE_NAME}」是内置默认模板名，不能用作自定义模板名"
        )));
    }
    if let Some(reason) = template_name_problem(name) {
        return Err(TemplateOpError::Name(format!(
            "模板名「{name}」不能用：{reason}"
        )));
    }
    let path = dir
        .join(format!("{name}.toml"));
    if path.exists() {
        return Err(TemplateOpError::Name(format!(
            "模板「{name}」已存在，请换一个名字"
        )));
    }
    Ok(path)
}

/// "新建"第一步：只校验名字与目标不存在，**不写盘**；返回编辑器应载入的表单。
///
/// 取值从内置默认模板起步（全部字段为空，即全部走默认值，公文版式规范 §11.1）。
pub fn prepare_new_template(dir: &Path, name: &str) -> Result<TemplateForm, TemplateOpError> {
    new_template_target(dir, name)?;
    Ok(TemplateForm::from_template(&Template::default()))
}

/// 新建模板落盘（作者点"保存"时调用）：名字规则同上，经 `save_template` 先校验再原子写。
pub fn create_template(dir: &Path, name: &str, form: &TemplateForm) -> Result<Template, TemplateOpError> {
    let path = new_template_target(dir, name)?;
    save_new_template_at(&path, form)
}

fn save_new_template_at(path: &Path, form: &TemplateForm) -> Result<Template, TemplateOpError> {
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent)
            .map_err(|err| TemplateOpError::Io(format!("建不出模板目录 {}：{err}", parent.display())))?;
    }
    let template = form.to_template()?;
    save_template(path, &template).map_err(TemplateOpError::Validation)?;
    Ok(template)
}

/// 把当前编辑中的取值另存为新名字（立即写盘，经 `save_template`）；返回新模板。
pub fn save_as_template(
    dir: &Path,
    new_name: &str,
    form: &TemplateForm,
) -> Result<Template, TemplateOpError> {
    let path = new_template_target(dir, new_name)?;
    save_new_template_at(&path, form)
}

/// 保存已存在的模板（"编辑后保存"）：目标路径必须是合法的非内置模板名；
/// 失败时 `save_template` 不写盘，原文件逐字节不变。
pub fn save_existing_template(path: &Path, form: &TemplateForm) -> Result<Template, TemplateOpError> {
    let name = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or_default();
    if name == BUILTIN_TEMPLATE_NAME {
        return Err(TemplateOpError::Name(format!(
            "「{BUILTIN_TEMPLATE_NAME}」是内置默认模板，不在磁盘上保存"
        )));
    }
    let template = form.to_template()?;
    save_template(path, &template).map_err(TemplateOpError::Validation)?;
    Ok(template)
}

/// 重命名结果：新名字与改名后读到的 `ui.toml` 默认模板值（未改名默认模板则为 `None` 或原值）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RenameOutcome {
    /// 改名后的模板名。
    pub new_name: String,
    /// 改名后生效的 `default_template`（用于同步内存中的设置）。
    pub default_template: Option<String>,
}

/// 重命名模板文件：目标名规则同新建且不得已存在；若原名是 `ui.toml` 的默认模板，
/// 同步写 `ui.toml` 的 `default_template`。`ui.toml` 写失败时回滚文件名，保证两者都不变。
pub fn rename_template(
    dir: &Path,
    settings_path: &Path,
    old_name: &str,
    new_name: &str,
) -> Result<RenameOutcome, TemplateOpError> {
    if old_name == BUILTIN_TEMPLATE_NAME {
        return Err(TemplateOpError::Name(format!(
            "内置默认模板「{BUILTIN_TEMPLATE_NAME}」不可重命名"
        )));
    }
    let old_path = template_path(dir, old_name).map_err(TemplateOpError::Name)?;
    if !old_path.is_file() {
        return Err(TemplateOpError::Name(format!("模板「{old_name}」不存在")));
    }
    if old_name == new_name {
        return Err(TemplateOpError::Name("新模板名与原模板名相同".to_owned()));
    }
    let new_path = new_template_target(dir, new_name)?;

    let mut settings = match load_settings(settings_path) {
        Ok(settings) => settings,
        Err(SettingsError::NotFound { .. }) => AppSettings::default(),
        Err(err) => return Err(TemplateOpError::Settings(err)),
    };
    let was_default = settings.default_template.as_deref() == Some(old_name);

    std::fs::rename(&old_path, &new_path).map_err(|err| {
        TemplateOpError::Io(format!("把「{old_name}」改名为「{new_name}」失败：{err}"))
    })?;

    if was_default {
        settings.default_template = Some(new_name.to_owned());
        if let Err(err) = save_settings(settings_path, &settings) {
            let _ = std::fs::rename(&new_path, &old_path);
            return Err(TemplateOpError::Settings(err));
        }
    }
    Ok(RenameOutcome {
        new_name: new_name.to_owned(),
        default_template: settings.default_template,
    })
}

/// 删除自定义模板：删除文件；若它是默认模板，清掉 `ui.toml` 的 `default_template`。
/// 内置默认模板无删除入口，调用即报错。
pub fn delete_template(
    dir: &Path,
    settings_path: &Path,
    name: &str,
) -> Result<Option<String>, TemplateOpError> {
    if name == BUILTIN_TEMPLATE_NAME {
        return Err(TemplateOpError::Name(format!(
            "内置默认模板「{BUILTIN_TEMPLATE_NAME}」不可删除"
        )));
    }
    let path = template_path(dir, name).map_err(TemplateOpError::Name)?;
    if !path.is_file() {
        return Err(TemplateOpError::Name(format!("模板「{name}」不存在")));
    }
    std::fs::remove_file(&path)
        .map_err(|err| TemplateOpError::Io(format!("删除模板「{name}」失败：{err}")))?;

    let settings = match load_settings(settings_path) {
        Ok(settings) => settings,
        Err(SettingsError::NotFound { .. }) => AppSettings::default(),
        Err(err) => return Err(TemplateOpError::Settings(err)),
    };
    let mut next = settings;
    if next.default_template.as_deref() == Some(name) {
        next.default_template = None;
        save_settings(settings_path, &next)?;
    }
    Ok(next.default_template)
}

/// 设为默认：写 `ui.toml` 的 `default_template`；对内置默认模板执行即清掉这个键。
/// 指向不合法的自定义模板时拒绝（不合法模板不能设为默认）。返回新的 `default_template`。
pub fn set_default_template(
    dir: &Path,
    settings_path: &Path,
    choice: &TemplateChoice,
) -> Result<Option<String>, TemplateOpError> {
    let default_template = match choice {
        TemplateChoice::Builtin => None,
        TemplateChoice::Named(name) => {
            let path = template_path(dir, name).map_err(TemplateOpError::Name)?;
            if name == BUILTIN_TEMPLATE_NAME || !path.is_file() {
                return Err(TemplateOpError::Name(format!(
                    "模板「{name}」不存在或不是自定义模板"
                )));
            }
            let template = load_template(&path).map_err(TemplateOpError::Validation)?;
            let errors = validate_template(&template);
            if !errors.is_empty() {
                return Err(TemplateOpError::Validation(errors));
            }
            Some(name.clone())
        }
    };
    let mut settings = match load_settings(settings_path) {
        Ok(settings) => settings,
        Err(SettingsError::NotFound { .. }) => AppSettings::default(),
        Err(err) => return Err(TemplateOpError::Settings(err)),
    };
    settings.default_template = default_template.clone();
    save_settings(settings_path, &settings)?;
    Ok(default_template)
}

/// 对齐下拉的一项中文标签对应的 TOML 字面量（供 UI 下拉构造与测试核对）。
pub fn align_literal(align: Option<Align>) -> &'static str {
    match align {
        None => "默认",
        Some(Align::Left) => "左对齐",
        Some(Align::Center) => "居中",
        Some(Align::Right) => "右对齐",
        Some(Align::Justify) => "两端对齐",
    }
}

/// 下拉框的可选对齐项：留空（走默认）或四种对齐之一。
pub const ALIGN_OPTIONS: [Option<Align>; 5] = [
    None,
    Some(Align::Left),
    Some(Align::Center),
    Some(Align::Right),
    Some(Align::Justify),
];

fn num_text(value: Option<f64>) -> String {
    match value {
        None => String::new(),
        Some(v) if v.fract() == 0.0 && v.is_finite() && v.abs() < 1e15 => {
            format!("{v:.0}")
        }
        Some(v) => format!("{v}"),
    }
}

fn parse_num(label: &str, text: &str) -> Result<Option<f64>, TemplateOpError> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    match trimmed.parse::<f64>() {
        Ok(v) if v.is_finite() => Ok(Some(v)),
        _ => Err(TemplateOpError::Input(format!(
            "{label} 的取值「{text}」不是有效数值"
        ))),
    }
}

fn str_opt(text: &str) -> Option<String> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(text.to_owned())
    }
}

/// 字段编辑器的表单模型（编排层，不依赖 cpui）。
///
/// 所有数值字段都用 `String` 保存原始输入：空串表示"不写这个键，走默认值"，
/// 非空非数在点"保存"时给出可读原因。范围与默认值由 `dnx_doc::TEMPLATE_RANGES`
/// 与 `dnx_doc::template_range_default` 提供，界面不抄数字。
#[derive(Debug, Clone, PartialEq)]
pub struct TemplateForm {
    /// 模板名（编辑目标的名字或新名字提示）。
    pub target_name: Option<String>,
    /// 保存时覆盖的已有文件（重命名后 / 编辑不合法文件时指向原文件）。
    pub target_path: Option<PathBuf>,
    /// 是否尚未在磁盘上存在（新建未保存）。
    pub is_new: bool,
    /// 当前文件本身不合法、编辑器以默认取值载入（保存成功后覆盖原文件）。
    pub loaded_from_invalid: bool,
    /// `[page] margin_top_mm`。
    pub margin_top_mm: String,
    /// `[page] margin_bottom_mm`。
    pub margin_bottom_mm: String,
    /// `[page] margin_left_mm`。
    pub margin_left_mm: String,
    /// `[page] margin_right_mm`。
    pub margin_right_mm: String,
    /// `[page] footer_mm`。
    pub footer_mm: String,
    /// `[page] line_pt`。
    pub line_pt: String,
    /// `[fonts] xiao_biao_song`。
    pub font_xiao_biao_song: String,
    /// `[fonts] fang_song`。
    pub font_fang_song: String,
    /// `[fonts] hei_ti`。
    pub font_hei_ti: String,
    /// `[fonts] kai_ti`。
    pub font_kai_ti: String,
    /// `[fonts] song_ti`。
    pub font_song_ti: String,
    /// `[styles.title] size_pt`。
    pub title_size_pt: String,
    /// `[styles.title] align`。
    pub title_align: Option<Align>,
    /// `[styles.body] size_pt`。
    pub body_size_pt: String,
    /// `[styles.body] align`。
    pub body_align: Option<Align>,
    /// `[styles.body] indent_chars`。
    pub body_indent_chars: String,
    /// `[styles.heading1] size_pt`。
    pub heading1_size_pt: String,
    /// `[styles.heading1] align`。
    pub heading1_align: Option<Align>,
    /// `[styles.heading2] size_pt`。
    pub heading2_size_pt: String,
    /// `[styles.heading2] align`。
    pub heading2_align: Option<Align>,
    /// `[styles.heading3] size_pt`。
    pub heading3_size_pt: String,
    /// `[styles.heading3] align`。
    pub heading3_align: Option<Align>,
    /// `[styles.heading4] size_pt`。
    pub heading4_size_pt: String,
    /// `[styles.heading4] align`。
    pub heading4_align: Option<Align>,
    /// `[styles.signature] size_pt`。
    pub signature_size_pt: String,
    /// `[styles.signature] align`。
    pub signature_align: Option<Align>,
    /// `[styles.date] size_pt`。
    pub date_size_pt: String,
    /// `[styles.date] align`。
    pub date_align: Option<Align>,
    /// `[page_number] size_pt`。
    pub page_number_size_pt: String,
    /// `[page_number] odd_align`。
    pub page_number_odd_align: Option<Align>,
    /// `[page_number] even_align`。
    pub page_number_even_align: Option<Align>,
    /// `[page_number] inset_chars`。
    pub page_number_inset_chars: String,
    /// `[page_number] format`。
    pub page_number_format: String,
    /// `[page_number] restart_per_section`。
    pub page_number_restart_per_section: bool,
}

impl TemplateForm {
    /// 从 `Template` 载入表单（全部 `None` 时输入框留空）。
    pub fn from_template(template: &Template) -> Self {
        let page = template.page.clone().unwrap_or_default();
        let fonts = template.fonts.clone().unwrap_or_default();
        let styles = template.styles.clone().unwrap_or_default();
        let pn = template.page_number.clone().unwrap_or_default();
        let style = |s: Option<TemplateStyle>| s.unwrap_or_default();
        let (ts, ta) = {
            let s = style(styles.title);
            (s.size_pt, s.align)
        };
        let (bs, ba, bi) = {
            let s = style(styles.body);
            (s.size_pt, s.align, s.indent_chars)
        };
        let h1 = style(styles.heading1);
        let h2 = style(styles.heading2);
        let h3 = style(styles.heading3);
        let h4 = style(styles.heading4);
        let sig = style(styles.signature);
        let dt = style(styles.date);
        Self {
            target_name: None,
            target_path: None,
            is_new: false,
            loaded_from_invalid: false,
            margin_top_mm: num_text(page.margin_top_mm),
            margin_bottom_mm: num_text(page.margin_bottom_mm),
            margin_left_mm: num_text(page.margin_left_mm),
            margin_right_mm: num_text(page.margin_right_mm),
            footer_mm: num_text(page.footer_mm),
            line_pt: num_text(page.line_pt),
            font_xiao_biao_song: fonts.xiao_biao_song.unwrap_or_default(),
            font_fang_song: fonts.fang_song.unwrap_or_default(),
            font_hei_ti: fonts.hei_ti.unwrap_or_default(),
            font_kai_ti: fonts.kai_ti.unwrap_or_default(),
            font_song_ti: fonts.song_ti.unwrap_or_default(),
            title_size_pt: num_text(ts),
            title_align: ta,
            body_size_pt: num_text(bs),
            body_align: ba,
            body_indent_chars: num_text(bi),
            heading1_size_pt: num_text(h1.size_pt),
            heading1_align: h1.align,
            heading2_size_pt: num_text(h2.size_pt),
            heading2_align: h2.align,
            heading3_size_pt: num_text(h3.size_pt),
            heading3_align: h3.align,
            heading4_size_pt: num_text(h4.size_pt),
            heading4_align: h4.align,
            signature_size_pt: num_text(sig.size_pt),
            signature_align: sig.align,
            date_size_pt: num_text(dt.size_pt),
            date_align: dt.align,
            page_number_size_pt: num_text(pn.size_pt),
            page_number_odd_align: pn.odd_align,
            page_number_even_align: pn.even_align,
            page_number_inset_chars: num_text(pn.inset_chars),
            page_number_format: pn.format.unwrap_or_default(),
            page_number_restart_per_section: pn.restart_per_section.unwrap_or(false),
        }
    }

    /// 转成 `Template`（解析数值输入；非空非数报错）。
    pub fn to_template(&self) -> Result<Template, TemplateOpError> {
        let style = |size: &str, align: Option<Align>, label: &str| -> Result<TemplateStyle, TemplateOpError> {
            let size = parse_num(label, size)?;
            Ok(TemplateStyle {
                size_pt: size,
                align,
                indent_chars: None,
            })
        };
        let title = style(&self.title_size_pt, self.title_align, "标题字号")?;
        let body_size = parse_num("正文字号", &self.body_size_pt)?;
        let body = TemplateStyle {
            size_pt: body_size,
            align: self.body_align,
            indent_chars: parse_num("正文首行缩进", &self.body_indent_chars)?,
        };
        let h1 = style(&self.heading1_size_pt, self.heading1_align, "一级标题字号")?;
        let h2 = style(&self.heading2_size_pt, self.heading2_align, "二级标题字号")?;
        let h3 = style(&self.heading3_size_pt, self.heading3_align, "三级标题字号")?;
        let h4 = style(&self.heading4_size_pt, self.heading4_align, "四级标题字号")?;
        let sig = style(&self.signature_size_pt, self.signature_align, "署名字号")?;
        let dt = style(&self.date_size_pt, self.date_align, "成文日期字号")?;

        let page = TemplatePage {
            margin_top_mm: parse_num("上边距", &self.margin_top_mm)?,
            margin_bottom_mm: parse_num("下边距", &self.margin_bottom_mm)?,
            margin_left_mm: parse_num("左边距", &self.margin_left_mm)?,
            margin_right_mm: parse_num("右边距", &self.margin_right_mm)?,
            footer_mm: parse_num("页脚距", &self.footer_mm)?,
            line_pt: parse_num("行距", &self.line_pt)?,
        };
        let fonts = TemplateFonts {
            xiao_biao_song: str_opt(&self.font_xiao_biao_song),
            fang_song: str_opt(&self.font_fang_song),
            hei_ti: str_opt(&self.font_hei_ti),
            kai_ti: str_opt(&self.font_kai_ti),
            song_ti: str_opt(&self.font_song_ti),
        };
        let pn = TemplatePageNumber {
            size_pt: parse_num("页码字号", &self.page_number_size_pt)?,
            odd_align: self.page_number_odd_align,
            even_align: self.page_number_even_align,
            inset_chars: parse_num("页码空一字", &self.page_number_inset_chars)?,
            format: str_opt(&self.page_number_format),
            restart_per_section: if self.page_number_restart_per_section {
                Some(true)
            } else {
                None
            },
        };
        let any_page = page.margin_top_mm.is_some()
            || page.margin_bottom_mm.is_some()
            || page.margin_left_mm.is_some()
            || page.margin_right_mm.is_some()
            || page.footer_mm.is_some()
            || page.line_pt.is_some();
        let any_fonts = fonts.xiao_biao_song.is_some()
            || fonts.fang_song.is_some()
            || fonts.hei_ti.is_some()
            || fonts.kai_ti.is_some()
            || fonts.song_ti.is_some();
        let any_pn = pn.size_pt.is_some()
            || pn.odd_align.is_some()
            || pn.even_align.is_some()
            || pn.inset_chars.is_some()
            || pn.format.is_some()
            || pn.restart_per_section.is_some();
        let styles = TemplateStyles {
            title: (title.size_pt.is_some() || title.align.is_some()).then_some(title),
            body: (body.size_pt.is_some() || body.align.is_some() || body.indent_chars.is_some())
                .then_some(body),
            heading1: (h1.size_pt.is_some() || h1.align.is_some()).then_some(h1),
            heading2: (h2.size_pt.is_some() || h2.align.is_some()).then_some(h2),
            heading3: (h3.size_pt.is_some() || h3.align.is_some()).then_some(h3),
            heading4: (h4.size_pt.is_some() || h4.align.is_some()).then_some(h4),
            signature: (sig.size_pt.is_some() || sig.align.is_some()).then_some(sig),
            date: (dt.size_pt.is_some() || dt.align.is_some()).then_some(dt),
        };
        let any_styles = styles.title.is_some()
            || styles.body.is_some()
            || styles.heading1.is_some()
            || styles.heading2.is_some()
            || styles.heading3.is_some()
            || styles.heading4.is_some()
            || styles.signature.is_some()
            || styles.date.is_some();

        Ok(Template {
            page: any_page.then_some(page),
            fonts: any_fonts.then_some(fonts),
            styles: any_styles.then_some(styles),
            page_number: any_pn.then_some(pn),
        })
    }

    /// 当前字段对应的数值越界原因（供界面把输入框标成错误态；关系校验在保存时做）。
    pub fn field_range_error(key: &str, text: &str) -> Option<String> {
        let trimmed = text.trim();
        if trimmed.is_empty() {
            return None;
        }
        let range = dnx_doc::template_range(key)?;
        match trimmed.parse::<f64>() {
            Ok(value) if value >= range.min && value <= range.max => None,
            Ok(_) => Some(format!(
                "{} 应在 {} ~ {} {} 之间",
                range.label, range.min, range.max, range.unit
            )),
            Err(_) => Some(format!("{} 须为数值（{} ~ {}）", range.label, range.min, range.max)),
        }
    }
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
    /// 字体配置缺失/读不出/解析失败或字体文件加载失败（S5.8 §3.3）：硬拒绝导出，
    /// 导出对话框据此显示“去配置字体”入口；与其余错误一起一次报全。
    pub font_blocked: bool,
}

/// 导出失败的原因：不是“校验不通过”，而是根本没法跑完串联。
#[derive(Debug)]
pub enum ExportError {
    /// 动手前落盘失败（正文或属性没写下去）。
    Save(SaveError),
    /// 读不出输入文件（正文等其他输入；字体配置失败不转本错误，见 `ExportCheck::font_blocked`）。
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

/// 字体预检失败的阻塞信息（与 [`prepare`] 的字体段共用同一套读盘逻辑）。
struct FontBlock {
    /// 面向作者的一句话阻塞原因（历史面板消息 / 导出对话框提示）。
    summary: String,
    /// 逐条诊断（导出对话框“一次报全”用）。
    diagnostics: Vec<Diagnostic>,
}

/// 读盘加载公文字体（每次调用都重新读 `fonts.toml` 与字体文件，不缓存、不读内存快照）：
/// - `fonts.toml` 缺失、读不出或解析失败：转成一条带路径与“到设置 → 字体配置”提示的 error 诊断；
/// - 配置可解析但字体文件加载失败：沿用 `load_fonts` 的逐条诊断。
fn load_export_fonts(fonts_toml: &Path) -> Result<dnx_font::FontSet, FontBlock> {
    let config = match load_font_config(fonts_toml) {
        Ok(config) => config,
        Err(err) => {
            let summary = if fonts_toml.exists() {
                format!(
                    "字体配置无法读取或解析失败：{}（{err}）。请到设置 → 字体配置 检查并保存字体配置后再导出。",
                    fonts_toml.display()
                )
            } else {
                format!(
                    "字体配置缺失：找不到 {}。请到设置 → 字体配置 填写并保存字体配置后再导出。",
                    fonts_toml.display()
                )
            };
            return Err(FontBlock {
                diagnostics: vec![error_diagnostic(None, summary.clone())],
                summary,
            });
        }
    };
    match load_fonts(&config) {
        Ok(set) => Ok(set),
        Err(diagnostics) => {
            let reasons = diagnostics
                .iter()
                .map(|diagnostic| diagnostic.message.clone())
                .collect::<Vec<_>>()
                .join("；");
            let reasons = if reasons.is_empty() {
                "字体文件加载失败".to_owned()
            } else {
                reasons
            };
            let summary = format!(
                "字体配置异常：{reasons}。请到设置 → 字体配置 检查并保存字体配置后再导出。"
            );
            Err(FontBlock {
                summary,
                diagnostics,
            })
        }
    }
}

/// 字体配置预检（S5.8 §3.3）：字体配置缺失/读不出/解析失败或字体文件加载失败时返回
/// 阻塞原因；字体可用时返回 `None`。**每次读磁盘**，不读内存里的 `FontState`。
pub fn font_block_reason(fonts_toml: &Path) -> Option<String> {
    match load_export_fonts(fonts_toml) {
        Ok(_) => None,
        Err(block) => Some(block.summary),
    }
}

/// 跑完串联的中间结果。
struct Prepared {
    template: String,
    diagnostics: Vec<Diagnostic>,
    template_errors: Vec<TemplateError>,
    source: String,
    renderable: Option<Renderable>,
    font_blocked: bool,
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

    // 字体配置 → 字体集（S5.8 §3.3）：任何字体不可用都转成诊断 + `font_blocked`，
    // 继续跑模板、属性、正文与其余校验（一次报全），不再转 `ExportError::Read`。
    let (fonts, font_blocked) = match load_export_fonts(&inputs.fonts_toml) {
        Ok(set) => (Some(set), false),
        Err(block) => {
            diagnostics.extend(block.diagnostics);
            (None, true)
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
        font_blocked,
    })
}

/// 通过才编号并渲染；有任何 error 或模板错误都返回 `Refused`（不产出 docx）。
fn finish(prepared: Prepared) -> Result<ExportOutcome, ExportError> {
    let Prepared {
        template,
        diagnostics,
        template_errors,
        renderable,
        font_blocked,
        ..
    } = prepared;
    let has_error = diagnostics
        .iter()
        .any(|diagnostic| diagnostic.level == Level::Error)
        || !template_errors.is_empty()
        || font_blocked;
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
        font_blocked,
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
        can_export: !font_blocked
            && error_count == 0
            && template_errors.is_empty()
            && renderable.is_some(),
        template,
        views,
        template_errors: template_errors.iter().map(ToString::to_string).collect(),
        error_count,
        warning_count,
        font_blocked,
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
                description: None,
                tags: Vec::new(),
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
    fn missing_or_broken_fonts_config_blocks_export_and_still_reports_other_errors() {
        // 缺失 fonts.toml：返回 Ok(ExportCheck) 而非 Err(ExportError::Read)。
        let fx = fixture("font-missing", "# 一级标题\n\n### 三级标题\n\n正文一段。\n");
        std::fs::remove_file(&fx.fonts_toml).expect("删 fonts.toml");
        let checked = check(&fx.inputs(TemplateChoice::Builtin)).expect("字体缺失不应变成 Err");
        assert!(checked.font_blocked);
        assert!(!checked.can_export, "字体阻塞时不得导出");
        let text = checked
            .views
            .iter()
            .map(|view| view.message.as_str())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(text.contains("字体配置缺失"), "{text}");
        assert!(text.contains("设置 → 字体配置"), "应给出下一步引导: {text}");
        assert!(text.contains("跳到"), "其他正文错误仍应在清单里: {text}");
        assert!(checked.error_count >= 2, "字体与正文错误一起计入: {text}");

        // 拒绝路径：export 返回 Refused，不产出 docx。
        let outcome = export(&mut Fixture::no_flush(), &fx.inputs(TemplateChoice::Builtin))
            .expect("字体阻塞不应是 Err");
        let ExportOutcome::Refused { diagnostics, .. } = &outcome else {
            panic!("字体阻塞应被拒绝: {outcome:?}");
        };
        assert!(diagnostics.iter().any(|d| d.message.contains("字体配置缺失")));
        assert!(outcome.docx().is_none());

        // 坏 fonts.toml（解析失败）：同样 Ok + font_blocked。
        std::fs::write(&fx.fonts_toml, "这不是合法的 TOML [[[").expect("写坏 fonts.toml");
        let broken = check(&fx.inputs(TemplateChoice::Builtin)).expect("坏配置也不应变成 Err");
        assert!(broken.font_blocked);
        assert!(!broken.can_export);
        assert!(
            broken.views.iter().any(|view| view.message.contains("字体配置无法读取或解析失败")
                && view.message.contains("设置 → 字体配置")),
            "{:?}",
            broken.views
        );
        assert!(broken.views.iter().any(|view| view.message.contains("跳到")));

        // 字体文件加载失败（配置可解析但路径不存在）：仍阻塞且保留其他校验。
        let missing_font = fx.dir.join("不存在的字体.ttf");
        let config = dnx_font::FontConfig {
            xiao_biao_song: missing_font.clone(),
            fang_song: missing_font.clone(),
            hei_ti: missing_font.clone(),
            kai_ti: missing_font.clone(),
            song_ti: missing_font,
            ext_b: None,
            face_indices: dnx_font::FontFaceIndices::default(),
        };
        dnx_doc::save_font_config(&fx.fonts_toml, &config).expect("写缺文件配置");
        let invalid = check(&fx.inputs(TemplateChoice::Builtin)).expect("字体文件缺失不应变成 Err");
        assert!(invalid.font_blocked);
        assert!(!invalid.can_export);
        let text = invalid
            .views
            .iter()
            .map(|view| view.message.as_str())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(text.contains("不存在的字体.ttf"), "{text}");
        assert!(text.contains("跳到"), "{text}");
    }

    #[test]
    fn font_block_reason_reads_disk_each_time_and_export_version_refuses_when_blocked() {
        let fx = fixture("font-reason", CLEAN_BODY);
        assert_eq!(font_block_reason(&fx.fonts_toml), None, "有效配置不应阻塞");

        // 有效 → 无效（改写 fonts.toml 指向不存在的字体文件）：下一次检查立即阻塞。
        let missing_font = fx.dir.join("不存在的字体.ttf");
        let config = dnx_font::FontConfig {
            xiao_biao_song: missing_font.clone(),
            fang_song: missing_font.clone(),
            hei_ti: missing_font.clone(),
            kai_ti: missing_font.clone(),
            song_ti: missing_font,
            ext_b: None,
            face_indices: dnx_font::FontFaceIndices::default(),
        };
        dnx_doc::save_font_config(&fx.fonts_toml, &config).expect("写缺文件配置");
        let reason = font_block_reason(&fx.fonts_toml).expect("字体失效应立即阻塞");
        assert!(reason.contains("字体配置异常"), "{reason}");
        assert!(reason.contains("设置 → 字体配置"), "{reason}");
        let checked = check(&fx.inputs(TemplateChoice::Builtin)).expect("检查应返回 Ok");
        assert!(checked.font_blocked);
        assert!(!checked.can_export);

        // 再删 fonts.toml：原因变为缺失。
        std::fs::remove_file(&fx.fonts_toml).expect("删 fonts.toml");
        let reason = font_block_reason(&fx.fonts_toml).expect("缺失应阻塞");
        assert!(reason.contains("字体配置缺失"), "{reason}");

        // export_version 防御：即使绕过界面预检也拒绝，且不写目标、不留 staging。
        let fx = fixture("version-font-block", CLEAN_BODY);
        let repo = Repository::init(&fx.root).expect("初始化版本库");
        let v1 = repo.commit(DOC_ID, &fx.doc_dir, "v1").expect("提交 v1");
        std::fs::remove_file(&fx.fonts_toml).expect("删 fonts.toml");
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
                template: TemplateChoice::Builtin,
                template_dir: fx.templates.clone(),
            },
        )
        .expect("字体阻塞不应是 Err");
        assert!(!outcome.is_ready(), "应拒绝历史版本另存: {outcome:?}");
        assert!(outcome.docx().is_none());
        assert!(!target.exists(), "不得写出目标文件");
        let leftovers: Vec<String> = std::fs::read_dir(&out_dir)
            .unwrap()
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

    // ---- S4.8 §4 编排层单元测试 ----

    #[test]
    fn s4_8_template_library_list_has_builtin_first_and_invalid_entries_with_reasons() {
        let fx = fixture("s48-list", CLEAN_BODY);
        // 目录不存在时也只有内置默认模板。
        let empty = template_library_list(&fx.dir.join("no-such-dir"));
        assert_eq!(empty.len(), 1);
        assert_eq!(empty[0].name, BUILTIN_TEMPLATE_NAME);
        assert!(matches!(empty[0].status, TemplateStatus::Builtin));

        std::fs::write(fx.templates.join("甲模板.toml"), "[page]\nmargin_top_mm = 40\n").unwrap();
        std::fs::write(fx.templates.join("越界模板.toml"), "[page]\nline_pt = 999\n").unwrap();
        std::fs::write(fx.templates.join("坏语法.toml"), "[page\nmargin_top_mm = ").unwrap();
        std::fs::write(fx.templates.join("说明.txt"), "不是模板").unwrap();
        std::fs::write(fx.templates.join("标准公文.toml"), "[page]\nline_pt = 20\n").unwrap();

        let list = template_library_list(&fx.templates);
        let names: Vec<&str> = list.iter().map(|i| i.name.as_str()).collect();
        assert_eq!(
            names,
            vec![BUILTIN_TEMPLATE_NAME, "坏语法", "甲模板", "越界模板"],
            "第一项是内置默认，其余按 UTF-8 字节序且不含非 .toml 与保留名"
        );
        assert!(matches!(list[0].status, TemplateStatus::Builtin));
        match &list[2].status {
            TemplateStatus::Available(t) => assert_eq!(t.page.as_ref().unwrap().margin_top_mm, Some(40.0)),
            other => panic!("甲模板应可用：{other:?}"),
        }
        match &list[1].status {
            TemplateStatus::Invalid(errors) => assert!(!errors.is_empty()),
            other => panic!("坏语法应不合法：{other:?}"),
        }
        match &list[3].status {
            TemplateStatus::Invalid(errors) => {
                assert!(errors.iter().any(|e| matches!(e, TemplateError::OutOfRange { .. })), "{errors:?}");
            }
            other => panic!("越界模板应不合法：{other:?}"),
        }
    }

    #[test]
    fn s4_8_prepare_new_rejects_bad_names_and_existing_targets_without_writing() {
        let fx = fixture("s48-new", CLEAN_BODY);
        for bad in ["a/b", "a\\b", "..", "x.toml", ""] {
            assert!(prepare_new_template(&fx.templates, bad).is_err(), "{bad} 应拒绝");
        }
        assert!(prepare_new_template(&fx.templates, BUILTIN_TEMPLATE_NAME).is_err());

        // 目录不存在时新建不落盘，保存时才建目录并写文件。
        let nested = fx.dir.join("new-lib");
        let form = prepare_new_template(&nested, "新建稿").unwrap();
        assert!(!nested.join("新建稿.toml").exists(), "新建只开始编辑，不写盘");
        let tpl = create_template(&nested, "新建稿", &form).unwrap();
        assert_eq!(tpl, Template::default());
        assert!(nested.join("新建稿.toml").is_file());

        // 目标已存在：拒绝且原文件逐字节不变。
        let existing = fx.templates.join("已存在.toml");
        std::fs::write(&existing, b"[page]\nline_pt = 28\n# comment\n").unwrap();
        let before = std::fs::read(&existing).unwrap();
        assert!(prepare_new_template(&fx.templates, "已存在").is_err());
        assert!(create_template(&fx.templates, "已存在", &form).is_err());
        assert_eq!(std::fs::read(&existing).unwrap(), before);
    }

    #[test]
    fn s4_8_saving_footer_ge_bottom_margin_leaves_file_byte_identical() {
        let fx = fixture("s48-refuse", CLEAN_BODY);
        let path = fx.templates.join("关系校验.toml");
        let good = TemplateForm {
            margin_bottom_mm: "35".to_owned(),
            footer_mm: "24".to_owned(),
            ..TemplateForm::from_template(&Template::default())
        };
        save_existing_template(&path, &good).expect("合法时应能保存");
        let before = std::fs::read(&path).unwrap();

        for (footer, bottom) in [("35", "35"), ("36", "35")] {
            let mut bad = good.clone();
            bad.footer_mm = footer.to_owned();
            bad.margin_bottom_mm = bottom.to_owned();
            let err = save_existing_template(&path, &bad).expect_err("页脚距 >= 下边距应拒绝");
            assert!(err.to_string().contains("footer_mm"), "{err}");
            assert_eq!(std::fs::read(&path).unwrap(), before, "拒绝后文件必须逐字节不变");
        }
    }

    #[test]
    fn s4_8_rename_and_delete_default_template_sync_ui_toml_and_roll_back_on_failure() {
        let fx = fixture("s48-rename", CLEAN_BODY);
        let ui_toml = fx.dir.join("ui.toml");
        save_template(
            &fx.templates.join("旧名.toml"),
            &TemplateForm::from_template(&Template::default()).to_template().unwrap(),
        )
        .unwrap();
        set_default_template(&fx.templates, &ui_toml, &TemplateChoice::Named("旧名".to_owned())).unwrap();

        let out = rename_template(&fx.templates, &ui_toml, "旧名", "新名").unwrap();
        assert_eq!(out.new_name, "新名");
        assert_eq!(out.default_template.as_deref(), Some("新名"));
        assert!(!fx.templates.join("旧名.toml").exists());
        assert!(fx.templates.join("新名.toml").exists());
        assert_eq!(load_settings(&ui_toml).unwrap().default_template.as_deref(), Some("新名"));

        // 改名冲突：文件与 ui.toml 都不变。
        std::fs::write(fx.templates.join("占用名.toml"), "x").unwrap();
        assert!(rename_template(&fx.templates, &ui_toml, "新名", "占用名").is_err());
        assert!(fx.templates.join("新名.toml").is_file());
        assert_eq!(load_settings(&ui_toml).unwrap().default_template.as_deref(), Some("新名"));

        // 重命名非默认模板不动 ui.toml 的 default_template。
        std::fs::write(fx.templates.join("非默认.toml"), "[page]\nline_pt = 28\n").unwrap();
        rename_template(&fx.templates, &ui_toml, "非默认", "非默认改名").unwrap();
        assert_eq!(load_settings(&ui_toml).unwrap().default_template.as_deref(), Some("新名"));

        // ui.toml 在改名时写失败（改成只读目录权限在 Windows 上不稳，改用同名临时冲突注入）：
        // 直接把 ui.toml 父目录里塞同名目标不行（write_atomically 用 rename 覆盖），
        // 改为用 load_settings 读不出（白名单外键）保证“两者都不变”分支。
        std::fs::write(&ui_toml, "unknown_key = 1\n").unwrap();
        assert!(rename_template(&fx.templates, &ui_toml, "新名", "回滚目标").is_err());
        assert!(fx.templates.join("新名.toml").is_file());
        assert!(!fx.templates.join("回滚目标.toml").exists());
        assert_eq!(std::fs::read_to_string(&ui_toml).unwrap(), "unknown_key = 1\n");
        save_settings(&ui_toml, &AppSettings { default_template: Some("新名".to_owned()), ..AppSettings::default() }).unwrap();

        // 再设为默认，然后删除默认模板清掉 default_template。
        set_default_template(&fx.templates, &ui_toml, &TemplateChoice::Named("新名".to_owned())).unwrap();
        delete_template(&fx.templates, &ui_toml, "新名").unwrap();
        assert!(!fx.templates.join("新名.toml").exists());
        assert_eq!(load_settings(&ui_toml).unwrap().default_template, None);
        assert!(delete_template(&fx.templates, &ui_toml, BUILTIN_TEMPLATE_NAME).is_err());
    }

    #[test]
    fn s4_8_set_default_writes_ui_toml_and_builtin_clears_key_and_rejects_invalid() {
        let fx = fixture("s48-default", CLEAN_BODY);
        let ui_toml = fx.dir.join("ui.toml");
        std::fs::write(fx.templates.join("自定义.toml"), "[page]\nmargin_top_mm = 40\n").unwrap();
        std::fs::write(fx.templates.join("坏模板.toml"), "[page]\nline_pt = 999\n").unwrap();

        let chosen = set_default_template(&fx.templates, &ui_toml, &TemplateChoice::Named("自定义".to_owned())).unwrap();
        assert_eq!(chosen.as_deref(), Some("自定义"));
        assert_eq!(load_settings(&ui_toml).unwrap().default_template.as_deref(), Some("自定义"));
        assert_eq!(
            resolve_template(load_settings(&ui_toml).unwrap().default_template.as_deref(), &fx.templates),
            TemplateChoice::Named("自定义".to_owned())
        );

        // 不合法模板不能设为默认，ui.toml 保持原样。
        assert!(set_default_template(&fx.templates, &ui_toml, &TemplateChoice::Named("坏模板".to_owned())).is_err());
        assert_eq!(load_settings(&ui_toml).unwrap().default_template.as_deref(), Some("自定义"));

        let cleared = set_default_template(&fx.templates, &ui_toml, &TemplateChoice::Builtin).unwrap();
        assert_eq!(cleared, None);
        assert_eq!(load_settings(&ui_toml).unwrap().default_template, None);
        assert!(!std::fs::read_to_string(&ui_toml).unwrap().contains("default_template"));
    }

    #[test]
    fn s4_8_template_form_round_trips_all_whitelisted_fields() {
        let form = TemplateForm {
            margin_top_mm: "36".into(),
            footer_mm: "23".into(),
            font_fang_song: "仿宋_GB2312".into(),
            body_size_pt: "16".into(),
            body_align: Some(Align::Justify),
            body_indent_chars: "2".into(),
            page_number_format: "— {n} —".into(),
            page_number_restart_per_section: true,
            ..TemplateForm::from_template(&Template::default())
        };
        let template = form.to_template().unwrap();
        let back = TemplateForm::from_template(&template);
        assert_eq!(back.margin_top_mm, "36");
        assert_eq!(back.footer_mm, "23");
        assert_eq!(back.font_fang_song, "仿宋_GB2312");
        assert_eq!(back.body_size_pt, "16");
        assert_eq!(back.body_align, Some(Align::Justify));
        assert_eq!(back.body_indent_chars, "2");
        assert_eq!(back.page_number_format, "— {n} —");
        assert!(back.page_number_restart_per_section);
        assert!(TemplateForm::field_range_error("margin_top_mm", "101").is_some());
        assert!(TemplateForm::field_range_error("margin_top_mm", "0").is_none());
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
