//! 端到端串联：markdown + 属性 + 字体配置 + 模板 → docx。
//!
//! 顺序即 `dnx-doc` 文档写的调用链（核心管线 §4）：
//! `load_meta → parse → load_fonts → [load_template + validate_template] → to_spec`
//! `→ （模板覆盖字体时）with_family_overrides → validate → （无 error 才）number`
//! `→ render → write_atomically`。
//!
//! **一次报全**：字体加载失败、模板不通过都不早停——字体不可用时用内置默认模板的
//! `Spec` 把其余校验跑完，模板错误另起一段打印（`TemplateError` 不是 `Diagnostic`）。
//! 有任何 error 级诊断或模板错误都**不写文件**（C-36、C-73）。

use std::io::{self, Write};
use std::path::{Path, PathBuf};

use dnx_core::{Diagnostic, Document, FontFamilies, Level, Meta, OutputCaps, Spec, Template};
use dnx_doc::{
    load_font_config, load_fonts, load_meta, load_template, number, parse, to_spec, validate,
    validate_template, write_atomically, TemplateError,
};
use dnx_docx::render;

use crate::report::{write_diagnostics, write_template_errors};
use crate::template_dir::{default_template_dir, template_path};

/// 阶段 1 的输出能力：表格与图片都还不支持，由校验期拦下。
const STAGE_1_CAPS: OutputCaps = OutputCaps {
    tables: false,
    images: false,
};

/// 一次校验 / 导出需要的全部输入。
#[derive(Debug, Clone)]
pub struct Request {
    /// markdown 正文。
    pub markdown: PathBuf,
    /// 项目级属性 TOML。
    pub project: PathBuf,
    /// 文档级属性 TOML。
    pub meta: PathBuf,
    /// 字体配置 TOML（公文版式规范 §5.1.1）。
    pub fonts: PathBuf,
    /// 模板名；`None` 用内置默认模板。
    pub template: Option<String>,
    /// 模板目录；`None` 用 `%APPDATA%\Docunexus\templates\`。
    pub template_dir: Option<PathBuf>,
}

/// CLI 的失败：用法错与业务失败分开，退出码不同。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CliError {
    /// 用法错误（退出码 2）：参数写错、模板名越界。
    Usage(String),
    /// 业务失败（退出码 1）：校验不通过、文件读不出、渲染或写盘失败。
    Failure(String),
}

impl CliError {
    /// 退出码：用法错 2，其余 1。
    pub fn exit_code(&self) -> u8 {
        match self {
            CliError::Usage(_) => 2,
            CliError::Failure(_) => 1,
        }
    }

    /// 给用户看的一句话。
    pub fn message(&self) -> &str {
        match self {
            CliError::Usage(message) | CliError::Failure(message) => message,
        }
    }
}

impl From<io::Error> for CliError {
    fn from(err: io::Error) -> Self {
        CliError::Failure(format!("输出失败：{err}"))
    }
}

/// 已通过校验、可以导出的状态。
struct Prepared {
    /// 草稿（未编号）；导出前由调用方 `number`。
    document: Document,
    meta: Meta,
    spec: Spec,
    /// 写进 docx 的字体名；字体不可用时为 `None`（此时必然已被拦下）。
    families: Option<FontFamilies>,
}

/// `validate` 子命令：列诊断，有 error 则失败。
pub fn run_validate(request: &Request, out: &mut dyn Write) -> Result<(), CliError> {
    let prepared = prepare(request, out)?;
    let _ = prepared;
    writeln!(out, "校验通过")?;
    Ok(())
}

/// `export-docx` 子命令：先校验，通过才渲染并原子写。
pub fn run_export(request: &Request, out: &mut dyn Write, target: &Path) -> Result<(), CliError> {
    let mut prepared = prepare(request, out)?;
    let Some(families) = prepared.families.take() else {
        return Err(CliError::Failure("字体不可用，无法导出".to_string()));
    };

    number(&mut prepared.document);
    let docx = render(&prepared.document, &prepared.meta, &prepared.spec, &families)
        .map_err(|err| CliError::Failure(format!("渲染失败：{err}")))?;
    let bytes = docx.to_package().to_zip();
    write_atomically(target, &bytes)
        .map_err(|err| CliError::Failure(format!("写盘失败（不留半截文件）：{err}")))?;
    writeln!(out, "已写出 {}（{} 字节）", target.display(), bytes.len())?;
    Ok(())
}

/// `template-check` 子命令：加载并校验一个模板。**不需要字体配置**——
/// 模板校验只查模板显式给了的角色装没装（公文版式规范 §11.4）。
pub fn run_template_check(
    name: &str,
    dir: Option<PathBuf>,
    out: &mut dyn Write,
) -> Result<(), CliError> {
    let dir = dir.unwrap_or_else(default_template_dir);
    let path = template_path(&dir, name).map_err(CliError::Usage)?;
    let template = match load_template(&path) {
        Ok(template) => template,
        Err(errors) => {
            write_template_errors(out, &errors)?;
            return Err(CliError::Failure(format!("模板 {name} 加载失败")));
        }
    };
    let errors = validate_template(&template);
    if errors.is_empty() {
        writeln!(out, "模板 {name} 通过校验")?;
        return Ok(());
    }
    write_template_errors(out, &errors)?;
    Err(CliError::Failure(format!("模板 {name} 校验未通过")))
}

/// 读输入、跑完校验，把诊断写出来；有任何 error 就失败。
fn prepare(request: &Request, out: &mut dyn Write) -> Result<Prepared, CliError> {
    let meta = load_meta(&request.project, &request.meta)
        .map_err(|err| CliError::Failure(format!("属性读取失败：{err}")))?;
    let markdown = std::fs::read_to_string(&request.markdown).map_err(|err| {
        CliError::Failure(format!("读不出正文 {}：{err}", request.markdown.display()))
    })?;
    let document =
        parse(&markdown).map_err(|err| CliError::Failure(format!("正文解析失败：{err}")))?;

    let mut diagnostics: Vec<Diagnostic> = Vec::new();
    let mut template_errors: Vec<TemplateError> = Vec::new();

    // 字体配置 → 字体集。坏文件逐个报诊断（C-19），其余校验照跑。
    let font_config = load_font_config(&request.fonts)
        .map_err(|err| CliError::Failure(format!("字体配置读取失败：{err}")))?;
    let fonts = match load_fonts(&font_config) {
        Ok(set) => Some(set),
        Err(font_diagnostics) => {
            diagnostics.extend(font_diagnostics);
            None
        }
    };

    // 模板：加载与值层校验都在这里（加载时也查，C-73）。
    let template = match &request.template {
        None => None,
        Some(name) => {
            let dir = request
                .template_dir
                .clone()
                .unwrap_or_else(default_template_dir);
            let path = template_path(&dir, name).map_err(CliError::Usage)?;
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
                        diagnostics.push(Diagnostic {
                            level: Level::Error,
                            span: None,
                            message: format!("模板字体不可用：{error}"),
                        });
                    }
                    (spec, Some(families), None)
                }
            }
        }
        None => (Spec::standard(), None, None),
    };

    let doc_dir = request
        .markdown
        .parent()
        .filter(|dir| !dir.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let mut body_diagnostics = validate(
        &document,
        &meta,
        &spec,
        effective.as_ref(),
        doc_dir,
        STAGE_1_CAPS,
    );
    diagnostics.append(&mut body_diagnostics);

    write_template_errors(out, &template_errors)?;
    write_diagnostics(out, &markdown, &diagnostics)?;

    let has_error = diagnostics
        .iter()
        .any(|diagnostic| diagnostic.level == Level::Error);
    if has_error || !template_errors.is_empty() {
        return Err(CliError::Failure("校验未通过".to_string()));
    }

    Ok(Prepared {
        document,
        meta,
        spec,
        families,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn usage_errors_exit_with_two_and_failures_with_one() {
        assert_eq!(CliError::Usage("x".into()).exit_code(), 2);
        assert_eq!(CliError::Failure("x".into()).exit_code(), 1);
        assert_eq!(CliError::Failure("原因".into()).message(), "原因");
    }
}
