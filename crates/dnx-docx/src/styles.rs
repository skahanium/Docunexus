//! 最小 `styles.xml`：`docDefaults`（含 `rPrDefault` 与 `pPrDefault`）与 `Normal` 样式。

use crate::xml::{escape_attr, DECL, W_NS};

/// 文档默认样式。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DocDefaults {
    /// 正文字体 family name。
    pub font: String,
    /// 正文字号（半磅）。
    pub size_half_pt: i32,
}

impl DocDefaults {
    /// `word/styles.xml` 的完整内容。
    ///
    /// `w:sz` 既是正文字号，也是 `charSpace` 之类网格参数的基准（虽然本项目不写网格），
    /// 所以必须与正文 run 的字号一致。
    ///
    /// `pPrDefault` 必须写：Word 的内置 Normal 默认段后 8 磅（`w:after="160"`）、
    /// 行距 1.08（`w:line="259" w:lineRule="auto"`），`docDefaults` 里不声明就会套到
    /// 每个段落上——S1.1 实测它把 28.8 磅固定行距的每页行数从 22 压到 17。
    pub fn to_xml(&self) -> String {
        let font = escape_attr(&self.font);
        let size = self.size_half_pt;
        format!(
            "{DECL}<w:styles xmlns:w=\"{W_NS}\">\
             <w:docDefaults><w:rPrDefault><w:rPr>\
             <w:rFonts w:ascii=\"{font}\" w:hAnsi=\"{font}\" w:eastAsia=\"{font}\" w:cs=\"{font}\" w:hint=\"eastAsia\"/>\
             <w:sz w:val=\"{size}\"/><w:szCs w:val=\"{size}\"/>\
             <w:lang w:val=\"en-US\" w:eastAsia=\"zh-CN\" w:bidi=\"ar-SA\"/>\
             </w:rPr></w:rPrDefault>\
             <w:pPrDefault><w:pPr>\
             <w:spacing w:after=\"0\" w:line=\"240\" w:lineRule=\"auto\"/>\
             </w:pPr></w:pPrDefault></w:docDefaults>\
             <w:style w:type=\"paragraph\" w:default=\"1\" w:styleId=\"Normal\">\
             <w:name w:val=\"Normal\"/>\
             <w:rPr>\
             <w:rFonts w:ascii=\"{font}\" w:hAnsi=\"{font}\" w:eastAsia=\"{font}\" w:cs=\"{font}\" w:hint=\"eastAsia\"/>\
             <w:sz w:val=\"{size}\"/><w:szCs w:val=\"{size}\"/>\
             </w:rPr></w:style></w:styles>"
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::xml::check_well_formed;

    fn defaults() -> DocDefaults {
        DocDefaults { font: "仿宋".to_string(), size_half_pt: 32 }
    }

    #[test]
    fn styles_are_well_formed_and_carry_the_body_size() {
        let xml = defaults().to_xml();
        assert!(check_well_formed(&xml).is_ok());
        assert!(xml.contains(r#"<w:sz w:val="32"/>"#));
        assert!(xml.contains(r#"w:styleId="Normal""#));
        assert!(xml.contains(r#"w:eastAsia="仿宋""#));
    }

    #[test]
    fn rpr_order_is_rfonts_sz_szcs_lang() {
        let xml = defaults().to_xml();
        let rfonts = xml.find("<w:rFonts").unwrap();
        let sz = xml.find("<w:sz ").unwrap();
        let szcs = xml.find("<w:szCs").unwrap();
        let lang = xml.find("<w:lang").unwrap();
        assert!(rfonts < sz && sz < szcs && szcs < lang);
    }

    #[test]
    fn doc_defaults_pin_paragraph_spacing_to_zero() {
        // 回归测试：缺 pPrDefault 时 Word 套用内置"段后 8 磅"，每页少 5 行。
        let xml = defaults().to_xml();
        assert!(xml.contains(
            r#"<w:pPrDefault><w:pPr><w:spacing w:after="0" w:line="240" w:lineRule="auto"/></w:pPr></w:pPrDefault>"#
        ));
        // CT_DocDefaults 的顺序是 rPrDefault → pPrDefault
        assert!(xml.find("<w:rPrDefault>").unwrap() < xml.find("<w:pPrDefault>").unwrap());
    }
}
