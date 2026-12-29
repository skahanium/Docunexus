//! `vcs` 子命令组与 `meta-backup`：把 `dnx-vcs` 与 `dnx-doc` 的属性备份接到命令行。
//!
//! 集中放在 `vcs` 之下，不与阶段 1 的四个顶层子命令混在一起。退出码沿用全局约定：
//! 0 成功；1 业务或完整性失败（无改动、有损坏、工作区脏、备份不合法……）；2 用法错误。
//! 库层的错误消息直接给用户看，不包装成别的说法。
//!
//! `vcs export-docx` 是 C-74 的闭环：历史版本检出到输出文件同目录下的受控临时目录
//! `.dnx-export-<pid>-<seq>`，用**当前**的 `project.toml`、字体配置与模板导出，离开作用域时
//! 必须把临时目录删掉——绝不落进系统 `%TEMP%`（C-13）。

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use dnx_vcs::{
    AssetChange, CommitDiff, LineChange, MetaField, MetaValue, PurgeOptions, Repository,
    validate_doc_id,
};

use crate::args::RawArgs;
use crate::pipeline::{self, CliError, Request};

pub(crate) const VCS_USAGE: &str = "vcs 用法：
  dnx-cli vcs init --project-dir <目录>
  dnx-cli vcs commit --project-dir <目录> --doc-id <id> [--doc-dir <目录>] [-m <说明>]
  dnx-cli vcs log --project-dir <目录> --doc-id <id>
  dnx-cli vcs diff --project-dir <目录> (--from <提交> --to <提交> | --commit <提交>)
  dnx-cli vcs tag --project-dir <目录> --doc-id <id> (--create <名> --commit <提交> | --list | --delete <名>)
  dnx-cli vcs checkout --project-dir <目录> --doc-id <id> --commit <提交> [--doc-dir <目录>] [--force]
  dnx-cli vcs export-version --project-dir <目录> --commit <提交> --out-dir <目录>
  dnx-cli vcs export-docx --project-dir <目录> --commit <提交> --fonts <fonts.toml> -o <out.docx>
                              [--template <名> --template-dir <目录>]
  dnx-cli vcs purge --project-dir <目录> --doc-id <id> [--delete-workspace]
  dnx-cli vcs gc --project-dir <目录>
  dnx-cli vcs fsck --project-dir <目录>
  dnx-cli vcs unlock --project-dir <目录>
  dnx-cli meta-backup (--export | --restore) --project-dir <目录> --file <备份.toml>";

/// 命令的输出与错误汇报方式：成功信息进标准输出，库层错误原样进标准错误并以 1 退出。
type CliResult = Result<(), CliError>;

fn failed(err: impl std::fmt::Display) -> CliError {
    CliError::Failure(err.to_string())
}

/// `vcs` 之后的分发。`args` 不含 `vcs` 本身。
pub fn run_vcs(operation: &str, args: &[String]) -> CliResult {
    let mut out = std::io::stdout();
    match operation {
        "init" => init(args, &mut out),
        "commit" => commit(args, &mut out),
        "log" => log(args, &mut out),
        "diff" => diff(args, &mut out),
        "tag" => tag(args, &mut out),
        "checkout" => checkout(args, &mut out),
        "export-version" => export_version(args, &mut out),
        "export-docx" => export_docx(args, &mut out),
        "purge" => purge(args, &mut out),
        "gc" => gc(args, &mut out),
        "fsck" => fsck(args, &mut out),
        "unlock" => unlock(args, &mut out),
        other => Err(CliError::Usage(format!("未知的 vcs 操作：{other}"))),
    }
}

/// `meta-backup` 子命令。`args` 不含子命令名本身。
pub fn run_meta_backup(args: &[String]) -> CliResult {
    let mut raw = RawArgs::parse_with_flags(args, FLAGS_EXPORT_RESTORE).map_err(CliError::Usage)?;
    let export = raw.flag("--export");
    let restore = raw.flag("--restore");
    let project_dir = project_dir(&mut raw)?;
    let file = PathBuf::from(raw.required("--file").map_err(CliError::Usage)?);
    raw.finish().map_err(CliError::Usage)?;
    match (export, restore) {
        (true, false) => {
            let summary = dnx_doc::export_meta_backup(&project_dir, &file).map_err(failed)?;
            writeln!(
                std::io::stdout(),
                "已导出 {} 份公文的属性到 {}",
                summary.documents,
                file.display()
            )
            .map_err(CliError::from)?;
            Ok(())
        }
        (false, true) => {
            let summary = dnx_doc::restore_meta_backup(&project_dir, &file).map_err(failed)?;
            writeln!(
                std::io::stdout(),
                "已从 {} 恢复 {} 份公文的属性",
                file.display(),
                summary.restored_documents
            )
            .map_err(CliError::from)?;
            Ok(())
        }
        _ => Err(CliError::Usage(
            "--export 与 --restore 必须二选一".to_string(),
        )),
    }
}

const FLAGS_EXPORT_RESTORE: &[&str] = &["--export", "--restore"];
const FLAGS_LIST: &[&str] = &["--list"];

fn parse(args: &[String], flags: &[&str]) -> Result<RawArgs, CliError> {
    RawArgs::parse_with_flags(args, flags).map_err(CliError::Usage)
}

/// `--project-dir`；同时确认目录存在（没初始化过的项目由各命令自己报"未初始化"）。
fn project_dir(raw: &mut RawArgs) -> Result<PathBuf, CliError> {
    let dir = PathBuf::from(raw.required("--project-dir").map_err(CliError::Usage)?);
    if !dir.is_dir() {
        return Err(failed(format!("项目目录不存在：{}", dir.display())));
    }
    Ok(dir)
}

fn open(project_dir: &Path) -> Result<Repository, CliError> {
    Repository::open(project_dir).map_err(failed)
}

fn parse_id(text: &str) -> Result<dnx_vcs::ObjectId, CliError> {
    dnx_vcs::ObjectId::parse(text).map_err(|_| {
        CliError::Usage(format!(
            "`{text}` 不是合法的对象 ID（应为 64 位小写十六进制）"
        ))
    })
}

fn init(args: &[String], out: &mut dyn Write) -> CliResult {
    let mut raw = parse(args, &[])?;
    let dir = PathBuf::from(raw.required("--project-dir").map_err(CliError::Usage)?);
    raw.finish().map_err(CliError::Usage)?;
    Repository::init(&dir).map_err(failed)?;
    writeln!(out, "已在 {} 初始化版本库", dir.display()).map_err(CliError::from)?;
    Ok(())
}

/// `--doc-id`：在命令行这一层就校验，非法值按用法错误退出 2（所有带 `--doc-id` 的命令一致）。
fn doc_id(raw: &mut RawArgs) -> Result<String, CliError> {
    let doc_id = raw.required("--doc-id").map_err(CliError::Usage)?;
    validate_doc_id(&doc_id).map_err(|err| CliError::Usage(err.to_string()))?;
    Ok(doc_id)
}

fn doc_id_and_dir(raw: &mut RawArgs, project_dir: &Path) -> Result<(String, PathBuf), CliError> {
    let doc_id = doc_id(raw)?;
    let dir = match raw.optional("--doc-dir") {
        Some(dir) => PathBuf::from(dir),
        None => project_dir.join("docs").join(&doc_id),
    };
    Ok((doc_id, dir))
}

fn commit(args: &[String], out: &mut dyn Write) -> CliResult {
    let mut raw = parse(args, &[])?;
    let project_dir = project_dir(&mut raw)?;
    let (doc_id, doc_dir) = doc_id_and_dir(&mut raw, &project_dir)?;
    let message = raw.optional("-m").unwrap_or_default();
    raw.finish().map_err(CliError::Usage)?;
    let repository = open(&project_dir)?;
    let record = repository
        .commit(&doc_id, &doc_dir, &message)
        .map_err(failed)?;
    writeln!(
        out,
        "已提交 {}（{} 个资源）",
        record.id,
        record.commit.assets.len()
    )
    .map_err(CliError::from)?;
    Ok(())
}

fn log(args: &[String], out: &mut dyn Write) -> CliResult {
    let mut raw = parse(args, &[])?;
    let project_dir = project_dir(&mut raw)?;
    let doc_id = doc_id(&mut raw)?;
    raw.finish().map_err(CliError::Usage)?;
    let repository = open(&project_dir)?;
    let records = repository.log(&doc_id).map_err(failed)?;
    for record in &records {
        let message = record
            .commit
            .message
            .lines()
            .next()
            .unwrap_or("")
            .to_string();
        writeln!(
            out,
            "{}  {}  {}",
            record.id, record.commit.timestamp, message
        )
        .map_err(CliError::from)?;
    }
    writeln!(out, "共 {} 个提交", records.len()).map_err(CliError::from)?;
    Ok(())
}

fn diff(args: &[String], out: &mut dyn Write) -> CliResult {
    let mut raw = parse(args, &[])?;
    let project_dir = project_dir(&mut raw)?;
    let from = raw.optional("--from");
    let to = raw.optional("--to");
    let one = raw.optional("--commit");
    raw.finish().map_err(CliError::Usage)?;
    let repository = open(&project_dir)?;
    let result = match (&from, &to, &one) {
        (Some(from), Some(to), None) => repository
            .diff(parse_id(from)?, parse_id(to)?)
            .map_err(failed)?,
        (None, None, Some(commit)) => repository.diff_commit(parse_id(commit)?).map_err(failed)?,
        _ => {
            return Err(CliError::Usage(
                "--from 与 --to 成对给出，或者只给 --commit".to_string(),
            ));
        }
    };
    write_diff(out, &result).map_err(CliError::from)?;
    Ok(())
}

fn write_diff(out: &mut dyn Write, diff: &CommitDiff) -> std::io::Result<()> {
    let mut changed = false;
    let mut body = false;
    for line in &diff.body {
        let (mark, text) = match line {
            LineChange::Equal(_) => continue,
            LineChange::Insert(text) => ("+", text),
            LineChange::Delete(text) => ("-", text),
        };
        if !body {
            writeln!(out, "正文：")?;
            body = true;
            changed = true;
        }
        writeln!(out, "{mark} {}", text.trim_end_matches(['\r', '\n']))?;
    }
    if !diff.meta.is_empty() {
        changed = true;
        writeln!(out, "属性：")?;
        for change in &diff.meta {
            writeln!(
                out,
                "~ {}：{} → {}",
                field_name(change.field),
                value_name(&change.before),
                value_name(&change.after)
            )?;
        }
    }
    if !diff.assets.is_empty() {
        changed = true;
        writeln!(out, "资源：")?;
        for change in &diff.assets {
            match change {
                AssetChange::Added { path, .. } => writeln!(out, "+ {path}")?,
                AssetChange::Removed { path, .. } => writeln!(out, "- {path}")?,
                AssetChange::Modified { path, .. } => writeln!(out, "~ {path}")?,
            }
        }
    }
    if !changed {
        writeln!(out, "没有变化")?;
    }
    Ok(())
}

fn field_name(field: MetaField) -> &'static str {
    match field {
        MetaField::Title => "标题",
        MetaField::Signature => "署名",
        MetaField::Date => "成文日期",
    }
}

fn value_name(value: &MetaValue) -> String {
    match value {
        MetaValue::Absent => "（缺键）".to_string(),
        MetaValue::Blank => "\"\"（显式空串）".to_string(),
        MetaValue::Present(text) => format!("\"{text}\""),
    }
}

fn tag(args: &[String], out: &mut dyn Write) -> CliResult {
    let mut raw = parse(args, FLAGS_LIST)?;
    let project_dir = project_dir(&mut raw)?;
    let doc_id = doc_id(&mut raw)?;
    let create = raw.optional("--create");
    let delete = raw.optional("--delete");
    let list = raw.flag("--list");
    let commit = raw.optional("--commit");
    raw.finish().map_err(CliError::Usage)?;
    let repository = open(&project_dir)?;
    match (create, delete, list) {
        (Some(name), None, false) => {
            let commit = commit
                .ok_or_else(|| CliError::Usage("--create 需要同时给 --commit".to_string()))?;
            repository
                .create_tag(&doc_id, &name, parse_id(&commit)?)
                .map_err(failed)?;
            writeln!(out, "已创建标签 {name} → {commit}").map_err(CliError::from)?;
        }
        (None, Some(name), false) => {
            if commit.is_some() {
                return Err(CliError::Usage("--delete 不接受 --commit".to_string()));
            }
            repository.delete_tag(&doc_id, &name).map_err(failed)?;
            writeln!(out, "已删除标签 {name}").map_err(CliError::from)?;
        }
        (None, None, true) => {
            if commit.is_some() {
                return Err(CliError::Usage("--list 不接受 --commit".to_string()));
            }
            let tags = repository.list_tags(&doc_id).map_err(failed)?;
            for tag in &tags {
                writeln!(out, "{}  {}", tag.name, tag.commit).map_err(CliError::from)?;
            }
            writeln!(out, "共 {} 个标签", tags.len()).map_err(CliError::from)?;
        }
        _ => {
            return Err(CliError::Usage(
                "--create <名> --commit <提交>、--list 或 --delete <名> 三选一".to_string(),
            ));
        }
    }
    Ok(())
}

fn checkout(args: &[String], out: &mut dyn Write) -> CliResult {
    let mut raw = parse(args, FLAGS_FORCE)?;
    let force = raw.flag("--force");
    let project_dir = project_dir(&mut raw)?;
    let (doc_id, doc_dir) = doc_id_and_dir(&mut raw, &project_dir)?;
    let commit = raw.required("--commit").map_err(CliError::Usage)?;
    raw.finish().map_err(CliError::Usage)?;
    let repository = open(&project_dir)?;
    let report = repository
        .checkout(&doc_id, parse_id(&commit)?, &doc_dir, force)
        .map_err(failed)?;
    writeln!(
        out,
        "已把 {doc_id} 回滚到 {commit}：写回 {} 个资源，删除 {} 个多余资源",
        report.written_assets, report.removed_assets
    )
    .map_err(CliError::from)?;
    Ok(())
}

fn export_version(args: &[String], out: &mut dyn Write) -> CliResult {
    let mut raw = parse(args, &[])?;
    let project_dir = project_dir(&mut raw)?;
    let commit = raw.required("--commit").map_err(CliError::Usage)?;
    let out_dir = PathBuf::from(raw.required("--out-dir").map_err(CliError::Usage)?);
    raw.finish().map_err(CliError::Usage)?;
    let repository = open(&project_dir)?;
    let report = repository
        .export_version(parse_id(&commit)?, &out_dir)
        .map_err(failed)?;
    writeln!(
        out,
        "已把 {commit} 检出到 {}（{} 个资源）",
        out_dir.display(),
        report.written_assets
    )
    .map_err(CliError::from)?;
    Ok(())
}

/// 导出历史版本时用的临时目录：建在输出文件的同目录，离开作用域一定删掉。
struct ExportDir {
    path: PathBuf,
}

impl ExportDir {
    fn new(near: &Path) -> Result<Self, CliError> {
        static SEQUENCE: AtomicU32 = AtomicU32::new(0);
        if near.file_name().is_none() {
            return Err(CliError::Usage(format!(
                "输出路径 {} 没有文件名",
                near.display()
            )));
        }
        let parent = match near.parent() {
            Some(parent) if !parent.as_os_str().is_empty() => parent,
            _ => Path::new("."),
        };
        if !parent.is_dir() {
            return Err(failed(format!("输出目录不存在：{}", parent.display())));
        }
        let path = parent.join(format!(
            ".dnx-export-{}-{}",
            std::process::id(),
            SEQUENCE.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir(&path).map_err(|err| failed(format!("建临时目录失败：{err}")))?;
        Ok(Self { path })
    }
}

impl Drop for ExportDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

fn export_docx(args: &[String], out: &mut dyn Write) -> CliResult {
    let mut raw = parse(args, &[])?;
    let project_dir = project_dir(&mut raw)?;
    let commit = raw.required("--commit").map_err(CliError::Usage)?;
    let fonts = PathBuf::from(raw.required("--fonts").map_err(CliError::Usage)?);
    let target = PathBuf::from(raw.required("-o").map_err(CliError::Usage)?);
    let template = raw.optional("--template");
    let template_dir = raw.optional("--template-dir").map(PathBuf::from);
    if template.is_none() && template_dir.is_some() {
        return Err(CliError::Usage(
            "--template-dir 需要同时给 --template".to_string(),
        ));
    }
    raw.finish().map_err(CliError::Usage)?;

    let repository = open(&project_dir)?;
    let commit = parse_id(&commit)?;
    // 受控临时目录：与输出文件同目录，不进 %TEMP%（C-13）；离开作用域必清理。
    let staging = ExportDir::new(&target)?;
    repository
        .export_version(commit, &staging.path)
        .map_err(failed)?;
    let request = Request {
        markdown: staging.path.join("正文.md"),
        project: project_dir.join("project.toml"),
        meta: staging.path.join("属性.toml"),
        fonts,
        template,
        template_dir,
    };
    pipeline::run_export(&request, out, &target)
}

fn purge(args: &[String], out: &mut dyn Write) -> CliResult {
    let mut raw = parse(args, FLAGS_DELETE_WORKSPACE)?;
    let delete_workspace = raw.flag("--delete-workspace");
    let project_dir = project_dir(&mut raw)?;
    let doc_id = doc_id(&mut raw)?;
    raw.finish().map_err(CliError::Usage)?;
    let repository = open(&project_dir)?;
    let report = repository
        .purge(&doc_id, PurgeOptions { delete_workspace })
        .map_err(failed)?;
    writeln!(
        out,
        "已清除 {doc_id} 的历史：ref {}，标签 {} 个",
        if report.removed_ref {
            "已删除"
        } else {
            "原本就没有"
        },
        report.removed_tags
    )?;
    writeln!(
        out,
        "清理对象：提交 {} 个，对象 {} 个，释放 {} 字节",
        report.gc.removed_commits, report.gc.removed_blobs, report.gc.freed_bytes
    )?;
    if report.retained_shared_blobs.is_empty() {
        writeln!(out, "没有因为别的公文还在用而保留的对象")?;
    } else {
        writeln!(
            out,
            "以下 {} 个对象别的公文还在用，已保留：",
            report.retained_shared_blobs.len()
        )?;
        for id in &report.retained_shared_blobs {
            writeln!(out, "  {id}")?;
        }
    }
    writeln!(
        out,
        "工作区公文目录：{}",
        if report.deleted_workspace {
            "已删除"
        } else {
            "未删除"
        }
    )?;
    Ok(())
}

const FLAGS_FORCE: &[&str] = &["--force"];
const FLAGS_DELETE_WORKSPACE: &[&str] = &["--delete-workspace"];

fn gc(args: &[String], out: &mut dyn Write) -> CliResult {
    let mut raw = parse(args, &[])?;
    let project_dir = project_dir(&mut raw)?;
    raw.finish().map_err(CliError::Usage)?;
    let report = open(&project_dir)?.gc().map_err(failed)?;
    writeln!(
        out,
        "已清理：提交 {} 个，对象 {} 个，暂存残留 {} 项，释放 {} 字节",
        report.removed_commits, report.removed_blobs, report.removed_tmp_files, report.freed_bytes
    )
    .map_err(CliError::from)?;
    Ok(())
}

fn fsck(args: &[String], out: &mut dyn Write) -> CliResult {
    let mut raw = parse(args, &[])?;
    let project_dir = project_dir(&mut raw)?;
    raw.finish().map_err(CliError::Usage)?;
    let report = open(&project_dir)?.fsck().map_err(failed)?;
    writeln!(out, "{}", report.summary()).map_err(CliError::from)?;
    for id in &report.unreachable_commits {
        writeln!(out, "  不可达提交 {id}")?;
    }
    for id in &report.unreachable_blobs {
        writeln!(out, "  不可达对象 {id}")?;
    }
    for name in &report.leftover_tmp_files {
        writeln!(out, "  暂存残留 {name}")?;
    }
    if report.is_clean() {
        Ok(())
    } else {
        Err(CliError::Failure(format!(
            "完整性校验发现 {} 处问题；版本库不会被自动修复",
            report.errors.len()
        )))
    }
}

fn unlock(args: &[String], out: &mut dyn Write) -> CliResult {
    let mut raw = parse(args, &[])?;
    let project_dir = project_dir(&mut raw)?;
    raw.finish().map_err(CliError::Usage)?;
    let repository = open(&project_dir)?;
    match repository.inspect_lock().map_err(failed)? {
        None => writeln!(out, "没有遗留的锁").map_err(CliError::from)?,
        Some(info) => {
            writeln!(
                out,
                "移除遗留的锁（进程 {}，起始 Unix 时间 {}）",
                info.pid
                    .map_or_else(|| "未知".to_string(), |p| p.to_string()),
                info.timestamp
                    .map_or_else(|| "未知".to_string(), |t| t.to_string())
            )
            .map_err(CliError::from)?;
            repository.force_remove_lock().map_err(failed)?;
        }
    }
    Ok(())
}
