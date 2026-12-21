//! 页面设置：`w:pgSz` 与 `w:pgMar`。
//!
//! 数值全部来自 [`dnx_core::Spec`]，不在这里另写一份。

use dnx_core::{Spec, TwipsMargins};

/// 页面设置（单位 twips）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PageSetup {
    /// 页宽。
    pub page_w: i32,
    /// 页高。
    pub page_h: i32,
    /// 四边页边距。
    pub margin: TwipsMargins,
    /// 页眉距页边的距离。
    pub header: i32,
    /// 页脚距页边的距离。
    pub footer: i32,
    /// 装订线。
    pub gutter: i32,
}

impl PageSetup {
    /// 从版式参数表构造。全部数值来自 [`dnx_core::Spec`]，这里不写死任何参数。
    pub fn from_spec(spec: &Spec) -> Self {
        let (page_w, page_h) = spec.docx_page_twips();
        PageSetup {
            page_w,
            page_h,
            margin: spec.docx_margin_twips(),
            header: spec.docx_header_twips(),
            footer: spec.docx_footer_twips(),
            gutter: spec.docx_gutter_twips(),
        }
    }

    /// `<w:pgSz/>` 与 `<w:pgMar/>`。`CT_SectPr` 里 `pgSz` 在 `pgMar` 之前。
    pub fn to_xml(&self) -> String {
        format!(
            "<w:pgSz w:w=\"{}\" w:h=\"{}\"/>\
             <w:pgMar w:top=\"{}\" w:right=\"{}\" w:bottom=\"{}\" w:left=\"{}\" \
             w:header=\"{}\" w:footer=\"{}\" w:gutter=\"{}\"/>",
            self.page_w,
            self.page_h,
            self.margin.top,
            self.margin.right,
            self.margin.bottom,
            self.margin.left,
            self.header,
            self.footer,
            self.gutter,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn page_setup_comes_from_spec() {
        let spec = Spec::standard();
        let page = PageSetup::from_spec(&spec);
        assert_eq!((page.page_w, page.page_h), (11906, 16838));
        assert_eq!(
            (page.margin.top, page.margin.right, page.margin.bottom, page.margin.left),
            (2098, 1474, 1984, 1587)
        );
        assert_eq!((page.header, page.footer, page.gutter), (850, 1361, 0));
    }

    #[test]
    fn pg_sz_precedes_pg_mar() {
        let xml = PageSetup::from_spec(&Spec::standard()).to_xml();
        let pg_sz = xml.find("<w:pgSz").expect("应有 pgSz");
        let pg_mar = xml.find("<w:pgMar").expect("应有 pgMar");
        assert!(pg_sz < pg_mar);
        assert!(xml.contains(r#"w:w="11906" w:h="16838""#));
    }
}
