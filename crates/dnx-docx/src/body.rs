//! 段落与 run。
//!
//! 子元素顺序严格按 OOXML 调研 §8.5（`w:pPr`）与 §8.6（`w:rPr`）：
//! `w:pPr` 里 `spacing` → `ind` → `jc`；`w:rPr` 里 `rFonts` → `b` → `sz` → `szCs`。
//! 顺序写错 Word 会报文件损坏。

use dnx_core::Align;

use crate::xml::{escape_attr, text_element};

/// 行距规则。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineRule {
    /// 单倍行距（由字形决定）。
    Auto,
    /// 固定值：行框恰好是给定高度，字形超出则被裁切。
    Exact,
    /// 最小值：至少给定高度，字形更高则撑开。
    AtLeast,
}

impl LineRule {
    /// `w:lineRule` 的属性值。
    pub fn as_str(self) -> &'static str {
        match self {
            LineRule::Auto => "auto",
            LineRule::Exact => "exact",
            LineRule::AtLeast => "atLeast",
        }
    }
}

/// 段落属性。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParaProps {
    /// 行距（twips）与规则。
    pub line: Option<(i32, LineRule)>,
    /// 对齐。
    pub align: Option<Align>,
}

impl Default for ParaProps {
    fn default() -> Self {
        ParaProps { line: None, align: None }
    }
}

/// run 属性。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunProps {
    /// 字体 family name（写进 `w:rFonts` 的四个属性）。
    pub font: String,
    /// 字号（半磅）。
    pub size_half_pt: i32,
    /// 是否加粗。
    pub bold: bool,
}

/// 一个 run。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Run {
    /// 属性。
    pub props: RunProps,
    /// 文本。
    pub text: String,
}

/// 一个段落。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Paragraph {
    /// 段落属性。
    pub props: ParaProps,
    /// run 序列。
    pub runs: Vec<Run>,
}

impl Paragraph {
    /// 一个只含单 run 的段落。
    pub fn simple(text: &str, props: RunProps, para: ParaProps) -> Self {
        Paragraph {
            props: para,
            runs: vec![Run { props, text: text.to_string() }],
        }
    }

    /// `<w:p>` 的 XML。
    pub fn to_xml(&self) -> String {
        let mut out = String::from("<w:p>");
        let ppr = self.ppr_xml();
        if !ppr.is_empty() {
            out.push_str(&ppr);
        }
        for run in &self.runs {
            out.push_str(&run_xml(run));
        }
        out.push_str("</w:p>");
        out
    }

    fn ppr_xml(&self) -> String {
        let mut parts: Vec<String> = Vec::new();
        // 顺序：spacing → jc
        if let Some((line, rule)) = self.props.line {
            parts.push(format!(
                r#"<w:spacing w:line="{}" w:lineRule="{}"/>"#,
                line,
                rule.as_str()
            ));
        }
        if let Some(align) = self.props.align {
            parts.push(format!(r#"<w:jc w:val="{}"/>"#, jc_value(align)));
        }
        if parts.is_empty() {
            String::new()
        } else {
            format!("<w:pPr>{}</w:pPr>", parts.concat())
        }
    }
}

/// `<w:r>` 的 XML。run 内容只有 `w:t`。
pub fn run_xml(run: &Run) -> String {
    format!(
        "<w:r><w:rPr>{}</w:rPr>{}</w:r>",
        rpr_xml(&run.props),
        text_element("w:t", &run.text)
    )
}

/// `<w:rPr>` 的 XML。顺序：`rFonts` → `b` → `sz` → `szCs`。
pub fn rpr_xml(props: &RunProps) -> String {
    let font = escape_attr(&props.font);
    let mut out = format!(
        r#"<w:rFonts w:ascii="{font}" w:hAnsi="{font}" w:eastAsia="{font}" w:cs="{font}" w:hint="eastAsia"/>"#
    );
    if props.bold {
        out.push_str("<w:b/>");
    }
    out.push_str(&format!(
        r#"<w:sz w:val="{}"/><w:szCs w:val="{}"/>"#,
        props.size_half_pt, props.size_half_pt
    ));
    out
}

/// `w:jc` 的属性值。ECMA-376 第一版枚举里没有 `start` / `end`。
fn jc_value(align: Align) -> &'static str {
    match align {
        Align::Left => "left",
        Align::Center => "center",
        Align::Right => "right",
        Align::Justify => "both",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run_props() -> RunProps {
        RunProps { font: "仿宋".to_string(), size_half_pt: 32, bold: false }
    }

    #[test]
    fn ppr_children_are_in_schema_order() {
        let p = Paragraph::simple(
            "正文",
            run_props(),
            ParaProps { line: Some((576, LineRule::Exact)), align: Some(Align::Justify) },
        );
        let xml = p.to_xml();
        let spacing = xml.find("<w:spacing").expect("应有 spacing");
        let jc = xml.find("<w:jc").expect("应有 jc");
        assert!(spacing < jc, "w:spacing 必须在 w:jc 之前");
        assert!(xml.contains(r#"w:line="576" w:lineRule="exact""#));
        assert!(xml.contains(r#"w:jc w:val="both""#));
    }

    #[test]
    fn rpr_children_are_in_schema_order() {
        let xml = rpr_xml(&RunProps { font: "黑体".to_string(), size_half_pt: 32, bold: true });
        let rfonts = xml.find("<w:rFonts").unwrap();
        let bold = xml.find("<w:b/>").unwrap();
        let sz = xml.find("<w:sz ").unwrap();
        let sz_cs = xml.find("<w:szCs").unwrap();
        assert!(rfonts < bold && bold < sz && sz < sz_cs);
    }

    #[test]
    fn ppr_is_omitted_when_empty() {
        let p = Paragraph::simple("正文", run_props(), ParaProps::default());
        assert!(!p.to_xml().contains("<w:pPr>"));
    }

    #[test]
    fn paragraph_text_is_escaped() {
        let p = Paragraph::simple("a & b < c", run_props(), ParaProps::default());
        assert!(p.to_xml().contains("a &amp; b &lt; c"));
    }
}
