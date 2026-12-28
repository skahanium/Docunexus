//! 诊断与模板错误的打印。
//!
//! `Diagnostic` 只有级别、span 与可读消息（核心管线 §5.6 明确不加 `code` / `kind`），
//! 所以这里只做两件事：把字节偏移换算成人能读的行列、把两类错误分开呈现——模板错误
//! （`TemplateError`）没有正文 span，混进正文诊断会让两类消息缠在一起。

use std::io::{self, Write};

use dnx_core::{Diagnostic, Level};
use dnx_doc::TemplateError;

/// 字节偏移 →（行号, 列号），都从 1 起。
///
/// 偏移不在字符边界上也不 panic：按字符数到 `offset` 为止。
pub fn line_col(source: &str, offset: usize) -> (usize, usize) {
    let mut line = 1;
    let mut line_start = 0;
    for (index, ch) in source.char_indices() {
        if index >= offset {
            break;
        }
        if ch == '\n' {
            line += 1;
            line_start = index + ch.len_utf8();
        }
    }
    let column = source[line_start..]
        .char_indices()
        .take_while(|(index, _)| line_start + index < offset)
        .count()
        + 1;
    (line, column)
}

fn level_label(level: Level) -> &'static str {
    match level {
        Level::Error => "错误",
        Level::Warning => "警告",
    }
}

/// 逐条写诊断，末尾给一条汇总。
pub fn write_diagnostics(
    out: &mut dyn Write,
    source: &str,
    diagnostics: &[Diagnostic],
) -> io::Result<()> {
    for diagnostic in diagnostics {
        let label = level_label(diagnostic.level);
        match diagnostic.span {
            Some(span) => {
                let (line, column) = line_col(source, span.start);
                writeln!(out, "{label} 第 {line} 行第 {column} 列：{}", diagnostic.message)?;
            }
            None => writeln!(out, "{label}：{}", diagnostic.message)?,
        }
    }
    if !diagnostics.is_empty() {
        let errors = diagnostics
            .iter()
            .filter(|diagnostic| diagnostic.level == Level::Error)
            .count();
        let warnings = diagnostics.len() - errors;
        writeln!(
            out,
            "共 {} 条诊断（{errors} 个错误，{warnings} 个警告）",
            diagnostics.len()
        )?;
    }
    Ok(())
}

/// 模板错误单独一段（它们不是 `Diagnostic`）。
pub fn write_template_errors(out: &mut dyn Write, errors: &[TemplateError]) -> io::Result<()> {
    if errors.is_empty() {
        return Ok(());
    }
    writeln!(out, "模板校验未通过（{} 条）：", errors.len())?;
    for error in errors {
        writeln!(out, "  {error}")?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use dnx_core::Span;

    fn text(source: &str, diagnostics: &[Diagnostic]) -> String {
        let mut buffer = Vec::new();
        write_diagnostics(&mut buffer, source, diagnostics).unwrap();
        String::from_utf8(buffer).unwrap()
    }

    #[test]
    fn offsets_become_line_and_column() {
        // 每行三个全角字 + 换行：第 1 行字节 0..8、换行 9；第 2 行 10..18、换行 19
        let source = "第一行\n第二行\n第三行";
        assert_eq!(line_col(source, 0), (1, 1));
        assert_eq!(line_col(source, 3), (1, 2), "第 2 个字的起点");
        assert_eq!(line_col(source, 9), (1, 4), "第 1 行末尾");
        assert_eq!(line_col(source, 10), (2, 1));
        assert_eq!(line_col(source, 13), (2, 2));
        assert_eq!(line_col(source, source.len()), (3, 4));
        // 不在字符边界上的偏移与越界偏移都不 panic，按"起点在它之前的字数"算
        assert_eq!(line_col(source, 4), (1, 3));
        assert_eq!(line_col(source, 999), (3, 4));
    }

    #[test]
    fn diagnostics_carry_level_position_and_a_summary() {
        let source = "第一行\n第二行";
        let diagnostics = vec![
            Diagnostic {
                level: Level::Error,
                span: Some(Span { start: 10, end: 13 }),
                message: "标题跳级".to_string(),
            },
            Diagnostic {
                level: Level::Warning,
                span: None,
                message: "未填署名".to_string(),
            },
        ];
        let printed = text(source, &diagnostics);
        assert!(printed.contains("错误 第 2 行第 1 列：标题跳级"), "{printed}");
        assert!(printed.contains("警告：未填署名"), "{printed}");
        assert!(printed.contains("共 2 条诊断（1 个错误，1 个警告）"), "{printed}");
    }

    #[test]
    fn no_diagnostics_prints_nothing() {
        assert_eq!(text("正文", &[]), "");
    }

    #[test]
    fn template_errors_are_listed_separately() {
        let mut buffer = Vec::new();
        write_template_errors(&mut buffer, &[]).unwrap();
        assert!(buffer.is_empty(), "没有模板错误时不输出");

        let mut buffer = Vec::new();
        write_template_errors(
            &mut buffer,
            &[TemplateError::Unreadable {
                path: "内部稿.toml".into(),
                reason: "不存在".to_string(),
            }],
        )
        .unwrap();
        let printed = String::from_utf8(buffer).unwrap();
        assert!(printed.contains("模板校验未通过（1 条）"), "{printed}");
        assert!(printed.contains("内部稿.toml"), "{printed}");
    }
}
