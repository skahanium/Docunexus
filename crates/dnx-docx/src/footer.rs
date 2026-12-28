//! 页脚：奇偶两套，各含一个 PAGE 复杂域。
//!
//! 域结构按 OOXML 调研 §10：`begin` → `instrText(" PAGE ")` → `separate` → 缓存结果 → `end`，
//! **必须闭合**，否则整个域被忽略。

use dnx_core::Align;

use crate::body::{rpr_xml, RunProps};
use crate::xml::{text_element, DECL, W_NS};

/// 页脚与版心边缘的空距方向。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FooterIndent {
    /// 不缩进（页码居中对齐时使用，避免 `inset_chars` 把居中页码推偏）。
    None,
    /// 右侧缩进（奇数页居右时"空一字"）。单位是 **1/100 字符**（`w:rightChars`），
    /// 由语义层从 `PageNumber::inset_chars`（字符数）换算。
    Right(u32),
    /// 左侧缩进（偶数页居左时"空一字"）。单位同上（`w:leftChars`）。
    Left(u32),
}

/// 一个页脚。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Footer {
    /// 对齐。
    pub align: Align,
    /// 空距方向与字符数。
    pub indent: FooterIndent,
    /// 页码字体 family name。
    pub font: String,
    /// 字号（半磅）。
    pub size_half_pt: i32,
    /// 格式模板，`{n}` 替换为页码数字；其余部分作为文本 run。
    pub format: String,
}

impl Footer {
    /// `word/footerN.xml` 的完整内容。
    pub fn to_xml(&self) -> String {
        let props = RunProps::new(self.font.clone(), self.size_half_pt);
        let rpr = rpr_xml(&props);

        let mut body = String::new();
        // pPr 顺序：ind → jc
        body.push_str("<w:pPr>");
        match self.indent {
            FooterIndent::None => {}
            FooterIndent::Right(chars) => {
                body.push_str(&format!(r#"<w:ind w:rightChars="{chars}"/>"#))
            }
            FooterIndent::Left(chars) => {
                body.push_str(&format!(r#"<w:ind w:leftChars="{chars}"/>"#))
            }
        }
        body.push_str(&jc(self.align));
        body.push_str("</w:pPr>");

        let (prefix, suffix) = split_format(&self.format);
        if !prefix.is_empty() {
            body.push_str(&format!("<w:r><w:rPr>{rpr}</w:rPr>{}</w:r>", text_element("w:t", prefix)));
        }
        body.push_str(&format!("<w:r><w:rPr>{rpr}</w:rPr><w:fldChar w:fldCharType=\"begin\"/></w:r>"));
        body.push_str(&format!(
            "<w:r><w:rPr>{rpr}</w:rPr><w:instrText xml:space=\"preserve\"> PAGE </w:instrText></w:r>"
        ));
        body.push_str(&format!("<w:r><w:rPr>{rpr}</w:rPr><w:fldChar w:fldCharType=\"separate\"/></w:r>"));
        // 缓存结果：Word 打开后会重算
        body.push_str(&format!("<w:r><w:rPr>{rpr}</w:rPr><w:t>1</w:t></w:r>"));
        body.push_str(&format!("<w:r><w:rPr>{rpr}</w:rPr><w:fldChar w:fldCharType=\"end\"/></w:r>"));
        if !suffix.is_empty() {
            body.push_str(&format!("<w:r><w:rPr>{rpr}</w:rPr>{}</w:r>", text_element("w:t", suffix)));
        }

        format!("{DECL}<w:ftr xmlns:w=\"{W_NS}\"><w:p>{body}</w:p></w:ftr>")
    }
}

/// 把模板按 `{n}` 切成前后两段文本。
fn split_format(format: &str) -> (&str, &str) {
    match format.split_once("{n}") {
        Some((prefix, suffix)) => (prefix, suffix),
        None => (format, ""),
    }
}

fn jc(align: Align) -> String {
    let value = match align {
        Align::Left => "left",
        Align::Center => "center",
        Align::Right => "right",
        Align::Justify => "both",
    };
    format!(r#"<w:jc w:val="{value}"/>"#)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::xml::check_well_formed;

    fn footer(align: Align, indent: FooterIndent) -> Footer {
        Footer {
            align,
            indent,
            font: "宋体".to_string(),
            size_half_pt: 28,
            format: "— {n} —".to_string(),
        }
    }

    #[test]
    fn page_field_is_closed_and_ordered() {
        let xml = footer(Align::Right, FooterIndent::Right(100)).to_xml();
        let begin = xml.find(r#"w:fldCharType="begin""#).expect("应有 begin");
        let instr = xml.find("<w:instrText").expect("应有 instrText");
        let separate = xml.find(r#"w:fldCharType="separate""#).expect("应有 separate");
        let end = xml.find(r#"w:fldCharType="end""#).expect("应有 end");
        assert!(begin < instr && instr < separate && separate < end);
        assert!(xml.contains(r#"<w:instrText xml:space="preserve"> PAGE </w:instrText>"#));
    }

    #[test]
    fn odd_and_even_footers_differ_in_indent_and_alignment() {
        let odd = footer(Align::Right, FooterIndent::Right(100)).to_xml();
        let even = footer(Align::Left, FooterIndent::Left(100)).to_xml();
        assert!(odd.contains(r#"<w:ind w:rightChars="100"/>"#));
        assert!(odd.contains(r#"<w:jc w:val="right"/>"#));
        assert!(even.contains(r#"<w:ind w:leftChars="100"/>"#));
        assert!(even.contains(r#"<w:jc w:val="left"/>"#));
    }

    #[test]
    fn ind_precedes_jc_in_ppr() {
        let xml = footer(Align::Right, FooterIndent::Right(100)).to_xml();
        assert!(xml.find("<w:ind").unwrap() < xml.find("<w:jc").unwrap());
    }

    #[test]
    fn format_template_splits_around_the_page_number() {
        let xml = footer(Align::Right, FooterIndent::Right(100)).to_xml();
        assert!(xml.contains(r#"<w:t xml:space="preserve">— </w:t>"#));
        assert!(xml.contains(r#"<w:t xml:space="preserve"> —</w:t>"#));
    }

    #[test]
    fn footer_is_well_formed() {
        assert!(check_well_formed(&footer(Align::Right, FooterIndent::Right(100)).to_xml()).is_ok());
    }

    #[test]
    fn centered_footer_omits_indent() {
        let xml = footer(Align::Center, FooterIndent::None).to_xml();
        assert!(!xml.contains("<w:ind"), "{xml}");
        assert!(xml.contains(r#"<w:jc w:val="center"/>"#), "{xml}");
        assert!(check_well_formed(&xml).is_ok());
    }
}
