//! 只读检视外部 docx 的**版式参数**。
//!
//! **不读取正文**：只提取包内条目清单、生成器标识、`w:sectPr`（页面与网格）、
//! `docDefaults`、`Normal` 样式与 `settings` 关键项。这些片段里不含 `w:t` 文本。

use std::fs;
use std::path::Path;

use dnx_docx::zip::{read_zip, ReadEntry};

/// 检视一个 docx，把版式参数打印到标准输出。
pub fn inspect(path: &Path) -> Result<(), String> {
    let bytes =
        fs::read(path).map_err(|err| format!("读取 {} 失败：{err}", path.display()))?;
    let entries = read_zip(&bytes).map_err(|err| format!("解析 ZIP 失败：{err:?}"))?;

    println!("文件：{}", path.display());
    println!("（只提取版式参数，不读取正文）");

    println!("\n== 包内条目（{} 个）==", entries.len());
    for entry in &entries {
        println!("  {}", entry.name);
    }

    if let Some(app) = part(&entries, "docProps/app.xml") {
        println!("\n== 生成器 ==");
        for tag in ["Application", "AppVersion"] {
            match element_text(app, tag) {
                Some(value) => println!("  {tag}: {value}"),
                None => println!("  {tag}: （无）"),
            }
        }
    }

    if let Some(document) = part(&entries, "word/document.xml") {
        println!("\n== w:sectPr（页面与网格）==");
        let fragments = elements(document, "w:sectPr");
        if fragments.is_empty() {
            println!("  （无）");
        }
        for fragment in fragments {
            println!("  {fragment}");
        }

        println!("\n== 正文段落属性（去重，最多 5 种）==");
        let mut seen: Vec<String> = Vec::new();
        for fragment in elements(document, "w:pPr") {
            if seen.contains(&fragment) {
                continue;
            }
            seen.push(fragment.clone());
            println!("  {fragment}");
            if seen.len() >= 5 {
                break;
            }
        }
        if seen.is_empty() {
            println!("  （无）");
        }
    }

    if let Some(styles) = part(&entries, "word/styles.xml") {
        println!("\n== docDefaults ==");
        let fragments = elements(styles, "w:docDefaults");
        if fragments.is_empty() {
            println!("  （无）");
        }
        for fragment in fragments {
            println!("  {fragment}");
        }

        println!("\n== 样式清单（styleId: 名称）==");
        let ids = style_ids(styles);
        if ids.is_empty() {
            println!("  （无）");
        }
        for (id, name) in ids {
            println!("  {id}: {name}");
        }

        println!("\n== Normal 样式 ==");
        match normal_style(styles) {
            Some(fragment) => println!("  {fragment}"),
            None => println!("  （未找到 styleId=\"Normal\"）"),
        }
    }

    if let Some(settings) = part(&entries, "word/settings.xml") {
        println!("\n== settings 关键项 ==");
        let mut found = false;
        for tag in [
            "w:evenAndOddHeaders",
            "w:characterSpacingControl",
            "w:zoom",
            "w:defaultTabStop",
            "w:themeFontLang",
            "w:compat",
        ] {
            for fragment in elements(settings, tag) {
                println!("  {fragment}");
                found = true;
            }
        }
        if !found {
            println!("  （无）");
        }
    }

    Ok(())
}

fn part<'a>(entries: &'a [ReadEntry], name: &str) -> Option<&'a str> {
    let entry = entries.iter().find(|entry| entry.name == name)?;
    std::str::from_utf8(&entry.data).ok()
}

/// 取出所有 `<tag …>` 片段：自闭合的取到 `>`，成对的取到 `</tag>`。
fn elements(xml: &str, tag: &str) -> Vec<String> {
    let open = format!("<{tag}");
    let close = format!("</{tag}>");
    let mut out = Vec::new();
    let mut rest = xml;

    while let Some(pos) = rest.find(&open) {
        let after = &rest[pos + open.len()..];
        // 标签名后必须是空白、> 或 /，否则是更长的标签名（如 w:sectPrChange）
        let boundary = after.chars().next();
        if !matches!(boundary, Some(c) if c.is_whitespace() || c == '>' || c == '/') {
            rest = &rest[pos + open.len()..];
            continue;
        }
        let Some(gt) = after.find('>') else { break };
        if after[..gt].ends_with('/') {
            let end = pos + open.len() + gt + 1;
            out.push(rest[pos..end].to_string());
            rest = &rest[end..];
        } else {
            let Some(close_offset) = after.find(&close) else { break };
            let end = pos + open.len() + close_offset + close.len();
            out.push(rest[pos..end].to_string());
            rest = &rest[end..];
        }
    }
    out
}

/// 取出一个成对元素的内部文本。
fn element_text(xml: &str, tag: &str) -> Option<String> {
    let fragment = elements(xml, tag).into_iter().next()?;
    let open_end = fragment.find('>')? + 1;
    let close_start = fragment.rfind("</")?;
    if close_start < open_end {
        return None;
    }
    Some(fragment[open_end..close_start].to_string())
}

/// 取出 `w:styleId="Normal"` 的整个 `<w:style>` 片段。
fn normal_style(xml: &str) -> Option<String> {
    let id_pos = xml.find(r#"w:styleId="Normal""#)?;
    let start = xml[..id_pos].rfind("<w:style ")?;
    let end = xml[id_pos..].find("</w:style>")? + id_pos + "</w:style>".len();
    Some(xml[start..end].to_string())
}

/// 列出所有样式的 `styleId` 与名称。
fn style_ids(xml: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for fragment in elements(xml, "w:style") {
        let Some(id) = attribute(&fragment, "w:styleId") else { continue };
        // 名称在 <w:name w:val="…"/> 里；不能在整个片段里找 w:val，
        // 否则会误取 <w:sz w:val="…"/> 之类
        let name = elements(&fragment, "w:name")
            .first()
            .and_then(|name| attribute(name, "w:val"))
            .unwrap_or_default();
        out.push((id, name));
    }
    out
}

/// 取出一个片段里某个属性的值。
fn attribute(fragment: &str, name: &str) -> Option<String> {
    let pattern = format!("{name}=\"");
    let start = fragment.find(&pattern)? + pattern.len();
    let end = fragment[start..].find('"')? + start;
    Some(fragment[start..end].to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_self_closing_and_paired_elements() {
        let xml = r#"<a><w:docGrid w:type="lines" w:linePitch="579"/><w:pgSz w:w="11906"/></a>"#;
        assert_eq!(
            elements(xml, "w:docGrid"),
            [r#"<w:docGrid w:type="lines" w:linePitch="579"/>"#]
        );
        assert_eq!(elements(xml, "w:pgSz"), [r#"<w:pgSz w:w="11906"/>"#]);
    }

    #[test]
    fn does_not_match_longer_tag_names() {
        let xml = r#"<w:sectPrChange w:id="1"><w:sectPr/></w:sectPrChange>"#;
        assert_eq!(elements(xml, "w:sectPr"), ["<w:sectPr/>"]);
    }

    #[test]
    fn extracts_paired_element_text() {
        let xml = "<Properties><Application>Microsoft Office Word</Application></Properties>";
        assert_eq!(
            element_text(xml, "Application").as_deref(),
            Some("Microsoft Office Word")
        );
    }

    #[test]
    fn extracts_the_normal_style_block() {
        let xml = r#"<w:styles><w:style w:type="paragraph" w:styleId="Normal"><w:name w:val="Normal"/></w:style></w:styles>"#;
        let fragment = normal_style(xml).expect("应找到 Normal");
        assert!(fragment.starts_with("<w:style "));
        assert!(fragment.ends_with("</w:style>"));
        assert!(fragment.contains(r#"w:styleId="Normal""#));
    }

    #[test]
    fn lists_style_ids_with_names() {
        let xml = r#"<w:styles><w:style w:type="paragraph" w:styleId="a"><w:name w:val="正文"/></w:style></w:styles>"#;
        assert_eq!(style_ids(xml), [("a".to_string(), "正文".to_string())]);
    }

    #[test]
    fn reads_attribute_values() {
        assert_eq!(
            attribute(r#"<w:pgSz w:w="11906" w:h="16838"/>"#, "w:w").as_deref(),
            Some("11906")
        );
        assert_eq!(attribute("<w:pgSz/>", "w:w"), None);
    }
}
