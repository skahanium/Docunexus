//! 阶段 1~3 的临时验证入口，**不是产品**；阶段 4 被 `dnx-app` 替代后删除。
//!
//! 当前只有 `probe-grid`：
//!
//! - `--out <目录>`：生成 S1.1 的 7 个探针变体
//! - `--inspect <docx>`：只读检视外部 docx 的**版式参数**（不读取正文）

#![forbid(unsafe_code)]

mod inspect;
mod probe;

use std::path::PathBuf;
use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("probe-grid") => run_probe_grid(&args[1..]),
        _ => {
            eprintln!(
                "用法：\n  dnx-cli probe-grid --out <目录>\n  dnx-cli probe-grid --inspect <docx>"
            );
            ExitCode::from(2)
        }
    }
}

fn run_probe_grid(args: &[String]) -> ExitCode {
    let mut out: Option<PathBuf> = None;
    let mut inspect: Option<PathBuf> = None;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--out" => {
                let Some(value) = args.get(i + 1) else {
                    eprintln!("--out 需要一个目录参数");
                    return ExitCode::from(2);
                };
                out = Some(PathBuf::from(value));
                i += 2;
            }
            "--inspect" => {
                let Some(value) = args.get(i + 1) else {
                    eprintln!("--inspect 需要一个文件参数");
                    return ExitCode::from(2);
                };
                inspect = Some(PathBuf::from(value));
                i += 2;
            }
            other => {
                eprintln!("未知参数：{other}");
                return ExitCode::from(2);
            }
        }
    }

    match (out, inspect) {
        (Some(dir), None) => match probe::write_all(&dir) {
            Ok(()) => ExitCode::SUCCESS,
            Err(err) => {
                eprintln!("生成探针失败：{err}");
                ExitCode::FAILURE
            }
        },
        (None, Some(path)) => match inspect::inspect(&path) {
            Ok(()) => ExitCode::SUCCESS,
            Err(err) => {
                eprintln!("检视失败：{err}");
                ExitCode::FAILURE
            }
        },
        _ => {
            eprintln!("--out 与 --inspect 二选一");
            ExitCode::from(2)
        }
    }
}
