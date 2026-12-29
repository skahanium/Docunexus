//! 阶段 1~3 的临时验证入口，**不是产品**；阶段 4 被 `dnx-app` 替代后删除。
//!
//! 子命令：
//!
//! - `validate`：列诊断（级别 + 行列 + 消息），有 error 退出 1
//! - `export-docx`：先校验，通过才渲染并原子写；失败不产生文件
//! - `template-check`：加载并校验一个导出模板
//! - `probe-grid`：S1.1 的 7 个版式探针（`--out`）或只读检视外部 docx（`--inspect`）
//! - `vcs <操作>`：版本管理（初始化、提交、历史、差异、标签、回滚、检出、导出历史版本、
//!   彻底清除历史、GC、完整性校验、解锁），见 `vcs.rs`
//! - `meta-backup`：项目属性备份的导出与恢复（C-65）
//!
//! 退出码：0 成功（只有 Warning 也成功）；1 业务失败；2 用法错误。

#![forbid(unsafe_code)]

mod args;
mod inspect;
mod pipeline;
mod probe;
mod report;
mod template_dir;
mod vcs;

use std::path::PathBuf;
use std::process::ExitCode;

use args::RawArgs;
use dnx_core::FontFamilies;
use dnx_doc::{load_font_config, load_fonts};
use pipeline::{CliError, Request};

const USAGE: &str = "用法：
  dnx-cli validate <markdown> --project <project.toml> --meta <属性.toml> --fonts <fonts.toml>
                              [--template <名> --template-dir <目录>]
  dnx-cli export-docx <markdown> --project <project.toml> --meta <属性.toml> --fonts <fonts.toml>
                              -o <out.docx> [--template <名> --template-dir <目录>]
  dnx-cli template-check <名> [--template-dir <目录>]
  dnx-cli probe-grid --out <目录> --fonts <fonts.toml>
  dnx-cli probe-grid --inspect <docx>";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(command) = args.first().map(String::as_str) else {
        eprintln!("{USAGE}");
        return ExitCode::from(2);
    };
    let versioning = matches!(command, "vcs" | "meta-backup");

    let result = match command {
        "validate" => run_validate(&args[1..]),
        "export-docx" => run_export(&args[1..]),
        "template-check" => run_template_check(&args[1..]),
        "probe-grid" => run_probe_grid(&args[1..]),
        "vcs" => match args.get(1).map(String::as_str) {
            Some(operation) => vcs::run_vcs(operation, &args[2..]),
            None => Err(CliError::Usage("vcs 后面要跟一个操作".to_string())),
        },
        "meta-backup" => vcs::run_meta_backup(&args[1..]),
        other => {
            eprintln!("未知子命令：{other}\n{USAGE}");
            return ExitCode::from(2);
        }
    };

    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("{}", err.message());
            if matches!(err, CliError::Usage(_)) {
                // vcs 与 meta-backup 的用法单独打印，不和四个顶层子命令混在一起。
                if versioning {
                    eprintln!("{}", vcs::VCS_USAGE);
                } else {
                    eprintln!("{USAGE}");
                }
            }
            ExitCode::from(err.exit_code())
        }
    }
}

fn run_validate(args: &[String]) -> Result<(), CliError> {
    let mut raw = RawArgs::parse(args).map_err(CliError::Usage)?;
    let request = request_from(&mut raw)?;
    raw.finish().map_err(CliError::Usage)?;
    let mut out = std::io::stdout();
    pipeline::run_validate(&request, &mut out)
}

fn run_export(args: &[String]) -> Result<(), CliError> {
    let mut raw = RawArgs::parse(args).map_err(CliError::Usage)?;
    let request = request_from(&mut raw)?;
    let target = PathBuf::from(raw.required("-o").map_err(CliError::Usage)?);
    raw.finish().map_err(CliError::Usage)?;
    let mut out = std::io::stdout();
    pipeline::run_export(&request, &mut out, &target)
}

fn run_template_check(args: &[String]) -> Result<(), CliError> {
    let mut raw = RawArgs::parse(args).map_err(CliError::Usage)?;
    let name = raw.positional(0, "模板名").map_err(CliError::Usage)?;
    let dir = raw.optional("--template-dir").map(PathBuf::from);
    raw.finish().map_err(CliError::Usage)?;
    let mut out = std::io::stdout();
    pipeline::run_template_check(&name, dir, &mut out)
}

fn run_probe_grid(args: &[String]) -> Result<(), CliError> {
    let mut raw = RawArgs::parse(args).map_err(CliError::Usage)?;
    let out_dir = raw.optional("--out").map(PathBuf::from);
    let inspect_path = raw.optional("--inspect").map(PathBuf::from);
    let fonts = raw.optional("--fonts").map(PathBuf::from);
    raw.finish().map_err(CliError::Usage)?;

    match (out_dir, inspect_path) {
        (Some(dir), None) => {
            let Some(fonts) = fonts else {
                return Err(CliError::Usage("--out 需要同时给 --fonts".to_string()));
            };
            let families = load_families(&fonts)?;
            probe::write_all(&dir, &families)
                .map_err(|err| CliError::Failure(format!("生成探针失败：{err}")))
        }
        (None, Some(path)) => {
            inspect::inspect(&path).map_err(|err| CliError::Failure(format!("检视失败：{err}")))
        }
        _ => Err(CliError::Usage("--out 与 --inspect 二选一".to_string())),
    }
}

/// 三个子命令共用的输入。
fn request_from(raw: &mut RawArgs) -> Result<Request, CliError> {
    let markdown = PathBuf::from(
        raw.positional(0, " markdown 路径")
            .map_err(CliError::Usage)?,
    );
    let project = PathBuf::from(raw.required("--project").map_err(CliError::Usage)?);
    let meta = PathBuf::from(raw.required("--meta").map_err(CliError::Usage)?);
    let fonts = PathBuf::from(raw.required("--fonts").map_err(CliError::Usage)?);
    let template = raw.optional("--template");
    let template_dir = raw.optional("--template-dir").map(PathBuf::from);
    if template.is_none() && template_dir.is_some() {
        return Err(CliError::Usage(
            "--template-dir 需要同时给 --template".to_string(),
        ));
    }
    Ok(Request {
        markdown,
        project,
        meta,
        fonts,
        template,
        template_dir,
    })
}

/// 字体配置 → 写进 docx 的五个注册显示名（探针用）。
fn load_families(fonts_toml: &std::path::Path) -> Result<FontFamilies, CliError> {
    let config = load_font_config(fonts_toml)
        .map_err(|err| CliError::Failure(format!("字体配置读取失败：{err}")))?;
    match load_fonts(&config) {
        Ok(set) => Ok(set.families()),
        Err(diagnostics) => {
            let messages: Vec<String> = diagnostics
                .into_iter()
                .map(|diagnostic| diagnostic.message)
                .collect();
            Err(CliError::Failure(format!(
                "字体加载失败：{}",
                messages.join("；")
            )))
        }
    }
}
