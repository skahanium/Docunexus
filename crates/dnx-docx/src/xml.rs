//! 极简 XML 拼装、转义与良构性检查。不引 XML 库。

/// XML 声明。
pub const DECL: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>"#;

/// WordprocessingML 主命名空间。
pub const W_NS: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";

/// 关系命名空间（`r:id` 用）。
pub const R_NS: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";

/// 包关系命名空间。
pub const PKG_REL_NS: &str = "http://schemas.openxmlformats.org/package/2006/relationships";

/// 内容类型命名空间。
pub const CT_NS: &str = "http://schemas.openxmlformats.org/package/2006/content-types";

/// 转义文本节点内容；XML 1.0 非法控制字符（除 `\t`/`\n`/`\r` 外的 `< 0x20`）绝不应到达
/// 输出层（已在 `dnx-doc` 校验拦截），若仍出现按内部不变量违例处理，不静默产出损坏的 XML。
pub fn escape_text(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        assert!(
            !is_illegal_xml_control(ch),
            "XML 1.0 非法控制字符 U+{:04X} 不得进入输出层（应已在 dnx-doc 校验期拦截）",
            ch as u32
        );
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            _ => out.push(ch),
        }
    }
    out
}

/// 转义属性值；同样禁止 XML 1.0 非法控制字符进入输出层。
pub fn escape_attr(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        assert!(
            !is_illegal_xml_control(ch),
            "XML 1.0 非法控制字符 U+{:04X} 不得进入输出层（应已在 dnx-doc 校验期拦截）",
            ch as u32
        );
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(ch),
        }
    }
    out
}

/// XML 1.0 禁止出现的控制字符（0x00..=0x1F 中除 TAB/LF/CR 之外的全部）。
fn is_illegal_xml_control(ch: char) -> bool {
    let code = ch as u32;
    code < 0x20 && !matches!(ch, '\t' | '\n' | '\r')
}

/// 文本元素。内容有前后空白时加 `xml:space="preserve"`，否则空白会被 Word 吃掉。
pub fn text_element(tag: &str, text: &str) -> String {
    let needs_preserve =
        text.starts_with(char::is_whitespace) || text.ends_with(char::is_whitespace);
    let escaped = escape_text(text);
    if needs_preserve {
        format!("<{tag} xml:space=\"preserve\">{escaped}</{tag}>")
    } else {
        format!("<{tag}>{escaped}</{tag}>")
    }
}

/// 极简良构性检查：标签配对。
///
/// 只兜"标签没闭合 / 闭合错位"这类错误，不做 schema 校验。
/// 属性值里的 `>` 由转义保证不会出现，所以按 `>` 切标签是安全的。
pub fn check_well_formed(xml: &str) -> Result<(), String> {
    let mut stack: Vec<&str> = Vec::new();
    let mut rest = xml;

    while let Some(open) = rest.find('<') {
        let after = &rest[open + 1..];
        let (tag, consumed) = if let Some(stripped) = after.strip_prefix("!--") {
            // 注释：找到 -->
            let end = stripped
                .find("-->")
                .ok_or_else(|| "注释没有闭合".to_string())?;
            (&stripped[..end], open + 1 + 3 + end + 3)
        } else {
            let end = after
                .find('>')
                .ok_or_else(|| format!("第 {} 字节处的 < 没有闭合", xml.len() - rest.len() + open))?;
            (&after[..end], open + 1 + end + 1)
        };
        rest = &rest[consumed..];

        if tag.starts_with('?') || tag.starts_with('!') {
            continue;
        }
        if let Some(name) = tag.strip_prefix('/') {
            let name = name.trim();
            match stack.pop() {
                Some(open_name) if open_name == name => {}
                Some(open_name) => return Err(format!("</{name}> 与 <{open_name}> 不匹配")),
                None => return Err(format!("多余的 </{name}>")),
            }
        } else {
            let self_closing = tag.ends_with('/');
            let name = tag.trim_end_matches('/').split_whitespace().next().unwrap_or("");
            if name.is_empty() {
                return Err("空标签名".to_string());
            }
            if !self_closing {
                stack.push(name);
            }
        }
    }

    match stack.pop() {
        Some(name) => Err(format!("<{name}> 未闭合")),
        None => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escapes_text_and_attributes() {
        assert_eq!(escape_text("a & b < c > d"), "a &amp; b &lt; c &gt; d");
        assert_eq!(
            escape_attr(r#"a & b < c > d " e ' f"#),
            "a &amp; b &lt; c &gt; d &quot; e &apos; f"
        );
    }

    #[test]
    fn preserves_surrounding_whitespace_only_when_needed() {
        assert_eq!(text_element("w:t", "正文"), "<w:t>正文</w:t>");
        assert_eq!(
            text_element("w:t", " PAGE "),
            "<w:t xml:space=\"preserve\"> PAGE </w:t>"
        );
    }

    #[test]
    fn well_formed_check_accepts_valid_xml() {
        assert!(check_well_formed(r#"<?xml version="1.0"?><a><b x="1"/><c>text</c></a>"#).is_ok());
        assert!(check_well_formed("<a></a>").is_ok());
    }

    #[test]
    fn well_formed_check_rejects_unbalanced_tags() {
        assert!(check_well_formed("<a><b></a>").is_err());
        assert!(check_well_formed("<a>").is_err());
        assert!(check_well_formed("</a>").is_err());
        assert!(check_well_formed("<a").is_err());
    }
}
