//! 段落与 run。
//!
//! 子元素顺序严格按 OOXML 调研 §8.5（`w:pPr`）与 §8.6（`w:rPr`）：
//! `w:pPr` 里 `spacing` → `ind` → `jc`（`sectPr` 由包层注入，排在最后）；
//! `w:rPr` 里 `rFonts` → `b` → `i` → `sz` → `szCs`。顺序写错 Word 会报文件损坏。

use dnx_core::Align;

pub use dnx_core::LineRule;

use crate::xml::{escape_attr, text_element};

/// 段落属性。
///
/// 默认是"什么都不覆盖"：行距、缩进与对齐都交给样式默认值。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ParaProps {
    /// 行距（twips）与规则。
    pub line: Option<(i32, LineRule)>,
    /// 首行缩进，单位是 1/100 字符（`w:ind w:firstLineChars`）。
    ///
    /// 字符单位按**文档默认字号**解析（S1.1 实测 `w:rightChars="100"` = 16 磅），
    /// 不是本段落 run 的字号。
    pub first_line_chars: Option<u32>,
    /// 对齐。
    pub align: Option<Align>,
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
    /// 是否斜体。
    pub italic: bool,
}

impl RunProps {
    /// 不加粗、不斜体的 run 属性。
    pub fn new(font: impl Into<String>, size_half_pt: i32) -> Self {
        RunProps {
            font: font.into(),
            size_half_pt,
            bold: false,
            italic: false,
        }
    }
}

/// 一个 run。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Run {
    /// 属性。
    pub props: RunProps,
    /// 文本。段内软/硬换行保留为 `\n`，输出为 `<w:br/>`。
    pub text: String,
}

/// 段落内容：普通 run，或一组包在 `w:hyperlink` 里的 run。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ParaContent {
    /// 一个 run。
    Run(Run),
    /// 一个超链接（`w:hyperlink r:id`）。内部 run 沿用段落样式，不加蓝字与下划线。
    Hyperlink {
        /// 关系 ID，对应 `word/_rels/document.xml.rels` 里的 `Id`。
        rid: String,
        /// 链接文字的 run 序列。
        runs: Vec<Run>,
    },
}

/// 一个段落。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Paragraph {
    /// 段落属性。
    pub props: ParaProps,
    /// 段落内容。
    pub content: Vec<ParaContent>,
}

impl Paragraph {
    /// 一个只含单 run 的段落。
    pub fn simple(text: &str, props: RunProps, para: ParaProps) -> Self {
        Paragraph {
            props: para,
            content: vec![ParaContent::Run(Run {
                props,
                text: text.to_string(),
            })],
        }
    }

    /// `<w:p>` 的 XML。
    pub fn to_xml(&self) -> String {
        self.to_xml_with_sect(None)
    }

    /// `<w:p>` 的 XML；`sect_pr` 非空时把这段 `<w:sectPr>` 追加进 `w:pPr` 末尾。
    ///
    /// 非末节的分节符挂在**该节最后一个段落**上（OOXML 调研 §7.1），`sectPr` 在
    /// `CT_PPr` 里排在 `rPr` 之后、`pPrChange` 之前——本模块只发 `spacing`/`ind`/`jc`，
    /// 所以追加在末尾即合规。
    pub fn to_xml_with_sect(&self, sect_pr: Option<&str>) -> String {
        let mut out = String::from("<w:p>");
        let ppr = self.ppr_xml(sect_pr);
        if !ppr.is_empty() {
            out.push_str(&ppr);
        }
        for item in &self.content {
            match item {
                ParaContent::Run(run) => out.push_str(&run_xml(run)),
                ParaContent::Hyperlink { rid, runs } => {
                    out.push_str(&format!(r#"<w:hyperlink r:id="{}">"#, escape_attr(rid)));
                    for run in runs {
                        out.push_str(&run_xml(run));
                    }
                    out.push_str("</w:hyperlink>");
                }
            }
        }
        out.push_str("</w:p>");
        out
    }

    fn ppr_xml(&self, sect_pr: Option<&str>) -> String {
        let mut parts: Vec<String> = Vec::new();
        // 顺序：spacing → ind → jc → sectPr
        if let Some((line, rule)) = self.props.line {
            parts.push(format!(
                r#"<w:spacing w:line="{}" w:lineRule="{}"/>"#,
                line,
                rule.as_str()
            ));
        }
        if let Some(chars) = self.props.first_line_chars {
            parts.push(format!(r#"<w:ind w:firstLineChars="{chars}"/>"#));
        }
        if let Some(align) = self.props.align {
            parts.push(format!(r#"<w:jc w:val="{}"/>"#, jc_value(align)));
        }
        if let Some(sect) = sect_pr {
            parts.push(sect.to_string());
        }
        if parts.is_empty() {
            String::new()
        } else {
            format!("<w:pPr>{}</w:pPr>", parts.concat())
        }
    }
}

/// `<w:r>` 的 XML。run 内容是 `w:t` 与 `w:br/` 的交替（按 `\n` 切分）。
pub fn run_xml(run: &Run) -> String {
    let mut content = String::new();
    for (i, part) in run.text.split('\n').enumerate() {
        if i > 0 {
            content.push_str("<w:br/>");
        }
        if !part.is_empty() {
            content.push_str(&text_element("w:t", part));
        }
    }
    format!(
        "<w:r><w:rPr>{}</w:rPr>{}</w:r>",
        rpr_xml(&run.props),
        content
    )
}

/// `<w:rPr>` 的 XML。顺序：`rFonts` → `b` → `i` → `sz` → `szCs`。
pub fn rpr_xml(props: &RunProps) -> String {
    let font = escape_attr(&props.font);
    let mut out = format!(
        r#"<w:rFonts w:ascii="{font}" w:hAnsi="{font}" w:eastAsia="{font}" w:cs="{font}" w:hint="eastAsia"/>"#
    );
    if props.bold {
        out.push_str("<w:b/>");
    }
    if props.italic {
        out.push_str("<w:i/>");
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
    use crate::xml::check_well_formed;

    fn run_props() -> RunProps {
        RunProps::new("仿宋", 32)
    }

    #[test]
    fn ppr_children_are_in_schema_order() {
        let p = Paragraph::simple(
            "正文",
            run_props(),
            ParaProps {
                line: Some((576, LineRule::Exact)),
                first_line_chars: Some(200),
                align: Some(Align::Justify),
            },
        );
        let xml = p.to_xml();
        let spacing = xml.find("<w:spacing").expect("应有 spacing");
        let ind = xml.find("<w:ind").expect("应有 ind");
        let jc = xml.find("<w:jc").expect("应有 jc");
        assert!(spacing < ind && ind < jc, "顺序必须是 spacing → ind → jc");
        assert!(xml.contains(r#"w:line="576" w:lineRule="exact""#));
        assert!(xml.contains(r#"<w:ind w:firstLineChars="200"/>"#));
        assert!(xml.contains(r#"w:jc w:val="both""#));
    }

    #[test]
    fn sect_pr_is_the_last_child_of_ppr() {
        let p = Paragraph::simple(
            "正文",
            run_props(),
            ParaProps {
                line: Some((576, LineRule::Exact)),
                first_line_chars: None,
                align: Some(Align::Justify),
            },
        );
        let xml = p.to_xml_with_sect(Some(r#"<w:sectPr><w:pgSz w:w="11906" w:h="16838"/></w:sectPr>"#));
        let jc = xml.find("<w:jc").unwrap();
        let sect = xml.find("<w:sectPr").unwrap();
        let ppr_end = xml.find("</w:pPr>").unwrap();
        assert!(jc < sect && sect < ppr_end, "sectPr 必须在 pPr 末尾");
        assert!(check_well_formed(&xml).is_ok());
    }

    #[test]
    fn rpr_children_are_in_schema_order() {
        let props = RunProps {
            font: "黑体".to_string(),
            size_half_pt: 32,
            bold: true,
            italic: true,
        };
        let xml = rpr_xml(&props);
        let rfonts = xml.find("<w:rFonts").unwrap();
        let bold = xml.find("<w:b/>").unwrap();
        let italic = xml.find("<w:i/>").unwrap();
        let sz = xml.find("<w:sz ").unwrap();
        let sz_cs = xml.find("<w:szCs").unwrap();
        assert!(rfonts < bold && bold < italic && italic < sz && sz < sz_cs);
    }

    #[test]
    fn italic_and_bold_are_omitted_when_off() {
        let xml = rpr_xml(&run_props());
        assert!(!xml.contains("<w:b/>"));
        assert!(!xml.contains("<w:i/>"));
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

    #[test]
    fn newlines_become_line_breaks_inside_one_run() {
        let p = Paragraph::simple("第一行\n第二行", run_props(), ParaProps::default());
        let xml = p.to_xml();
        assert_eq!(xml.matches("<w:r>").count(), 1, "换行不拆 run");
        let first = xml.find("<w:t>第一行</w:t>").expect("第一段文本");
        let br = xml.find("<w:br/>").expect("应有 w:br");
        let second = xml.find("<w:t>第二行</w:t>").expect("第二段文本");
        assert!(first < br && br < second);
        assert!(check_well_formed(&xml).is_ok());
    }

    #[test]
    fn hyperlink_wraps_its_runs_and_keeps_run_props() {
        let run = Run {
            props: RunProps {
                font: "仿宋".to_string(),
                size_half_pt: 32,
                bold: false,
                italic: false,
            },
            text: "工作要点".to_string(),
        };
        let p = Paragraph {
            props: ParaProps::default(),
            content: vec![ParaContent::Hyperlink {
                rid: "rId5".to_string(),
                runs: vec![run],
            }],
        };
        let xml = p.to_xml();
        assert!(xml.contains(r#"<w:hyperlink r:id="rId5">"#));
        assert!(xml.contains("</w:hyperlink>"));
        // 内部 run 沿用段落样式：没有蓝字与下划线
        assert!(!xml.contains("<w:color"));
        assert!(!xml.contains("<w:u "));
        assert!(check_well_formed(&xml).is_ok());
    }

    #[test]
    fn empty_paragraph_has_no_runs_but_keeps_its_ppr() {
        let p = Paragraph {
            props: ParaProps {
                line: Some((576, LineRule::Exact)),
                first_line_chars: None,
                align: None,
            },
            content: Vec::new(),
        };
        let xml = p.to_xml();
        assert!(xml.contains(r#"<w:spacing w:line="576" w:lineRule="exact"/>"#));
        assert!(!xml.contains("<w:r>"));
        assert!(check_well_formed(&xml).is_ok());
    }
}
