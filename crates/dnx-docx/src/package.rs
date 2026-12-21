//! OOXML 包组装：部件清单、内容类型、关系与 `document.xml`。
//!
//! 最小部件集（8 个）：`[Content_Types].xml`、`_rels/.rels`、`word/document.xml`、
//! `word/_rels/document.xml.rels`、`word/styles.xml`、`word/settings.xml`、
//! `word/footer1.xml`（奇数页）、`word/footer2.xml`（偶数页）。
//! `docProps/*`、`fontTable.xml`、`theme1.xml` 一律不写——能不能省由 Word 实际打开裁定。

use crate::body::Paragraph;
use crate::footer::Footer;
use crate::page::PageSetup;
use crate::settings::settings_xml;
use crate::styles::DocDefaults;
use crate::xml::{CT_NS, DECL, PKG_REL_NS, R_NS, W_NS};
use crate::zip::{write_zip, ZipEntry};

/// 关系 ID：styles。
const RID_STYLES: &str = "rId1";
/// 关系 ID：settings。
const RID_SETTINGS: &str = "rId2";
/// 关系 ID：奇数页页脚。
const RID_FOOTER_ODD: &str = "rId3";
/// 关系 ID：偶数页页脚。
const RID_FOOTER_EVEN: &str = "rId4";

/// 一个待写出的包：部件路径 → 内容。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Package {
    /// 部件列表，顺序即写入顺序（`[Content_Types].xml` 在最前）。
    pub parts: Vec<(String, Vec<u8>)>,
}

impl Package {
    /// 写成 ZIP 字节流。
    pub fn to_zip(&self) -> Vec<u8> {
        let entries: Vec<ZipEntry<'_>> = self
            .parts
            .iter()
            .map(|(name, data)| ZipEntry { name, data })
            .collect();
        write_zip(&entries)
    }

    /// 按路径取部件内容。
    pub fn part(&self, name: &str) -> Option<&[u8]> {
        self.parts
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, data)| data.as_slice())
    }
}

/// 一份 docx 的全部内容（**机制层**，不含语义）。
///
/// 语义层（`Document` + `Spec` + 字体 → docx）在 S1.7 起建立，届时把 `Document`
/// 翻译成这里的段落与页面设置即可。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Docx {
    /// 页面设置。
    pub page: PageSetup,
    /// 文档默认样式。
    pub defaults: DocDefaults,
    /// 正文段落。
    pub paragraphs: Vec<Paragraph>,
    /// （奇数页页脚, 偶数页页脚）；`None` 表示不写页脚。
    pub footers: Option<(Footer, Footer)>,
}

impl Docx {
    /// 组装成包。
    pub fn to_package(&self) -> Package {
        let has_footers = self.footers.is_some();
        let mut parts: Vec<(String, Vec<u8>)> = Vec::new();

        parts.push(("[Content_Types].xml".to_string(), content_types(has_footers).into_bytes()));
        parts.push(("_rels/.rels".to_string(), root_rels().into_bytes()));
        parts.push(("word/document.xml".to_string(), self.document_xml().into_bytes()));
        parts.push((
            "word/_rels/document.xml.rels".to_string(),
            document_rels(has_footers).into_bytes(),
        ));
        parts.push(("word/styles.xml".to_string(), self.defaults.to_xml().into_bytes()));
        parts.push(("word/settings.xml".to_string(), settings_xml().into_bytes()));

        if let Some((odd, even)) = &self.footers {
            parts.push(("word/footer1.xml".to_string(), odd.to_xml().into_bytes()));
            parts.push(("word/footer2.xml".to_string(), even.to_xml().into_bytes()));
        }

        Package { parts }
    }

    fn document_xml(&self) -> String {
        let mut body = String::new();
        for paragraph in &self.paragraphs {
            body.push_str(&paragraph.to_xml());
        }
        // 最后一节的 sectPr 是 w:body 的最后一个子元素；顺序：footerReference* → pgSz → pgMar
        body.push_str("<w:sectPr>");
        if self.footers.is_some() {
            body.push_str(&format!(
                r#"<w:footerReference w:type="default" r:id="{RID_FOOTER_ODD}"/>"#
            ));
            body.push_str(&format!(
                r#"<w:footerReference w:type="even" r:id="{RID_FOOTER_EVEN}"/>"#
            ));
        }
        body.push_str(&self.page.to_xml());
        body.push_str("</w:sectPr>");

        format!(
            r#"{DECL}<w:document xmlns:w="{W_NS}" xmlns:r="{R_NS}"><w:body>{body}</w:body></w:document>"#
        )
    }
}

// 下面三个函数拼的部件**必须整段单行**：元素之间不能有任何字符（包括空白）。
// 原始字符串 r#"…"# 里的 `\` 是字面反斜杠、不是续行符，所以这里逐元素 push_str，
// 不用多行原始字符串。回归测试见 `structural_parts_have_no_stray_characters`。

fn content_types(has_footers: bool) -> String {
    let mut out = format!(r#"{DECL}<Types xmlns="{CT_NS}">"#);
    out.push_str(
        r#"<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>"#,
    );
    out.push_str(r#"<Default Extension="xml" ContentType="application/xml"/>"#);
    out.push_str(
        r#"<Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/>"#,
    );
    out.push_str(
        r#"<Override PartName="/word/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.styles+xml"/>"#,
    );
    out.push_str(
        r#"<Override PartName="/word/settings.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.settings+xml"/>"#,
    );
    if has_footers {
        for part in ["/word/footer1.xml", "/word/footer2.xml"] {
            out.push_str(&format!(
                r#"<Override PartName="{part}" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.footer+xml"/>"#
            ));
        }
    }
    out.push_str("</Types>");
    out
}

fn root_rels() -> String {
    let mut out = format!(r#"{DECL}<Relationships xmlns="{PKG_REL_NS}">"#);
    out.push_str(
        r#"<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/>"#,
    );
    out.push_str("</Relationships>");
    out
}

fn document_rels(has_footers: bool) -> String {
    let mut out = format!(r#"{DECL}<Relationships xmlns="{PKG_REL_NS}">"#);
    out.push_str(&format!(
        r#"<Relationship Id="{RID_STYLES}" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles" Target="styles.xml"/>"#
    ));
    out.push_str(&format!(
        r#"<Relationship Id="{RID_SETTINGS}" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/settings" Target="settings.xml"/>"#
    ));
    if has_footers {
        out.push_str(&format!(
            r#"<Relationship Id="{RID_FOOTER_ODD}" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/footer" Target="footer1.xml"/>"#
        ));
        out.push_str(&format!(
            r#"<Relationship Id="{RID_FOOTER_EVEN}" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/footer" Target="footer2.xml"/>"#
        ));
    }
    out.push_str("</Relationships>");
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::body::{ParaProps, RunProps};
    use crate::footer::FooterIndent;
    use crate::xml::check_well_formed;
    use crate::zip::read_zip;
    use dnx_core::{Align, Spec};

    fn docx(with_footers: bool) -> Docx {
        let spec = Spec::standard();
        let run = RunProps { font: "仿宋".to_string(), size_half_pt: 32, bold: false };
        let para = ParaProps {
            line: Some((spec.docx_line_twips(), crate::body::LineRule::Exact)),
            align: Some(Align::Justify),
        };
        let footers = with_footers.then(|| {
            let make = |align: Align, indent: FooterIndent| Footer {
                align,
                indent,
                font: "宋体".to_string(),
                size_half_pt: 28,
                format: spec.page_number.format.clone(),
            };
            (
                make(Align::Right, FooterIndent::Right(100)),
                make(Align::Left, FooterIndent::Left(100)),
            )
        });
        Docx {
            page: PageSetup::from_spec(&spec),
            defaults: DocDefaults { font: "仿宋".to_string(), size_half_pt: 32 },
            paragraphs: vec![Paragraph::simple("一二三四五六七八九十", run, para)],
            footers,
        }
    }

    #[test]
    fn package_has_the_minimal_part_set() {
        let pkg = docx(true).to_package();
        let names: Vec<&str> = pkg.parts.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(
            names,
            [
                "[Content_Types].xml",
                "_rels/.rels",
                "word/document.xml",
                "word/_rels/document.xml.rels",
                "word/styles.xml",
                "word/settings.xml",
                "word/footer1.xml",
                "word/footer2.xml",
            ]
        );
    }

    #[test]
    fn package_without_footers_drops_footer_parts() {
        let pkg = docx(false).to_package();
        assert_eq!(pkg.parts.len(), 6);
        assert!(pkg.part("word/footer1.xml").is_none());
    }

    #[test]
    fn structural_parts_have_no_stray_characters() {
        // 回归测试：曾因在原始字符串里用 `\` 续行，把字面反斜杠与换行写进了
        // [Content_Types].xml 与两个 .rels，Word 报"文件可能已经损坏"。
        // 这类多余文本仍是良构 XML，良构性检查抓不到，只能按部件直接断言。
        let pkg = docx(true).to_package();
        for name in [
            "[Content_Types].xml",
            "_rels/.rels",
            "word/_rels/document.xml.rels",
            "word/styles.xml",
            "word/settings.xml",
        ] {
            let xml = String::from_utf8(pkg.part(name).unwrap().to_vec()).unwrap();
            assert!(!xml.contains('\\'), "{name} 含字面反斜杠");
            assert!(!xml.contains('\n'), "{name} 含换行");
            assert!(!xml.contains('\r'), "{name} 含回车");
            assert!(!xml.contains("  "), "{name} 含连续空格");
        }
    }

    #[test]
    fn every_part_is_well_formed_xml() {
        let pkg = docx(true).to_package();
        for (name, data) in &pkg.parts {
            let xml = String::from_utf8(data.clone()).expect("部件应是 UTF-8");
            check_well_formed(&xml).unwrap_or_else(|e| panic!("{name} 不是良构 XML：{e}"));
        }
    }

    #[test]
    fn sect_pr_children_are_in_schema_order() {
        let pkg = docx(true).to_package();
        let xml = String::from_utf8(pkg.part("word/document.xml").unwrap().to_vec()).unwrap();
        let footer_ref = xml.find("<w:footerReference").expect("应有 footerReference");
        let pg_sz = xml.find("<w:pgSz").expect("应有 pgSz");
        let pg_mar = xml.find("<w:pgMar").expect("应有 pgMar");
        assert!(footer_ref < pg_sz && pg_sz < pg_mar);
        // sectPr 必须是 w:body 的最后一个子元素
        assert!(xml.find("</w:sectPr>").unwrap() < xml.find("</w:body>").unwrap());
    }

    #[test]
    fn zip_round_trip_preserves_all_parts() {
        let pkg = docx(true).to_package();
        let bytes = pkg.to_zip();
        let read = read_zip(&bytes).expect("应能读回");
        assert_eq!(read.len(), pkg.parts.len());
        for (i, (name, data)) in pkg.parts.iter().enumerate() {
            assert_eq!(&read[i].name, name);
            assert_eq!(&read[i].data, data);
        }
    }

    #[test]
    fn same_input_gives_identical_bytes() {
        assert_eq!(docx(true).to_package().to_zip(), docx(true).to_package().to_zip());
    }

    #[test]
    fn page_parameters_come_from_spec_not_hardcoded() {
        let pkg = docx(true).to_package();
        let xml = String::from_utf8(pkg.part("word/document.xml").unwrap().to_vec()).unwrap();
        let spec = Spec::standard();
        let (w, h) = spec.docx_page_twips();
        assert!(xml.contains(&format!(r#"<w:pgSz w:w="{w}" w:h="{h}"/>"#)));
        let line = spec.docx_line_twips();
        assert!(xml.contains(&format!(r#"w:line="{line}" w:lineRule="exact""#)));
    }
}
