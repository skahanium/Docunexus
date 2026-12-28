//! OOXML 包组装：部件清单、内容类型、关系与 `document.xml`。
//!
//! 最小部件集（8 个）：`[Content_Types].xml`、`_rels/.rels`、`word/document.xml`、
//! `word/_rels/document.xml.rels`、`word/styles.xml`、`word/settings.xml`、
//! `word/footer1.xml`（奇数页）、`word/footer2.xml`（偶数页）。
//! `docProps/*`、`fontTable.xml`、`theme1.xml` 一律不写——能不能省由 Word 实际打开裁定。

use dnx_core::SectionKind;

use crate::body::Paragraph;
use crate::footer::Footer;
use crate::page::PageSetup;
use crate::settings::settings_xml;
use crate::styles::DocDefaults;
use crate::xml::{escape_attr, CT_NS, DECL, PKG_REL_NS, R_NS, W_NS};
use crate::zip::{write_zip, ZipEntry};

/// 关系 ID：styles。
const RID_STYLES: &str = "rId1";
/// 关系 ID：settings。
const RID_SETTINGS: &str = "rId2";
/// 关系 ID：奇数页页脚。
const RID_FOOTER_ODD: &str = "rId3";
/// 关系 ID：偶数页页脚。
const RID_FOOTER_EVEN: &str = "rId4";

/// 外部关系（超链接）的第一个可用关系 ID 序号。
///
/// `rId1` ~ `rId4` 已被 styles / settings / 两个页脚占用；语义层从这里起按
/// 首次出现顺序分配。
pub const FIRST_EXTERNAL_RID: u32 = 5;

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

/// 一个外部关系（超链接）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExternalLink {
    /// 关系 ID，正文里用 `<w:hyperlink r:id="…">` 引用。
    pub rid: String,
    /// 目标 URL，写进 `Target`（`TargetMode="External"`）。
    pub url: String,
}

/// 一节。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DocxSection {
    /// 该节的段落。**至少一个段落**——非末节的 `sectPr` 挂在该节最后一个段落上，
    /// 空节无处可挂（由语义层保证，机制层只 `debug_assert`）。
    pub paragraphs: Vec<Paragraph>,
    /// 正文节或附件节；附件节写 `w:type="nextPage"`。
    pub kind: SectionKind,
    /// 是否从 1 重新编页（`w:pgNumType w:start="1"`）。
    pub restart_page_numbering: bool,
}

/// 一份 docx 的全部内容（**机制层**，不含语义）。
///
/// 语义层（`Document` + `Meta` + `Spec` + `FontFamilies` → docx）在 S1.8 建立，把 `Document`
/// 翻译成这里的节、段落与页面设置即可。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Docx {
    /// 页面设置。每节都写完整（页面设置**不继承**）。
    pub page: PageSetup,
    /// 文档默认样式。
    pub defaults: DocDefaults,
    /// 节序列。
    pub sections: Vec<DocxSection>,
    /// （奇数页页脚, 偶数页页脚）；`None` 表示不写页脚。
    pub footers: Option<(Footer, Footer)>,
    /// 外部关系（超链接），写进 `word/_rels/document.xml.rels`。
    pub links: Vec<ExternalLink>,
}

impl Docx {
    /// 组装成包。
    pub fn to_package(&self) -> Package {
        let has_footers = self.footers.is_some();
        let mut parts: Vec<(String, Vec<u8>)> = vec![
            ("[Content_Types].xml".to_string(), content_types(has_footers).into_bytes()),
            ("_rels/.rels".to_string(), root_rels().into_bytes()),
            ("word/document.xml".to_string(), self.document_xml().into_bytes()),
            (
                "word/_rels/document.xml.rels".to_string(),
                document_rels(has_footers, &self.links).into_bytes(),
            ),
            ("word/styles.xml".to_string(), self.defaults.to_xml().into_bytes()),
            ("word/settings.xml".to_string(), settings_xml().into_bytes()),
        ];

        if let Some((odd, even)) = &self.footers {
            parts.push(("word/footer1.xml".to_string(), odd.to_xml().into_bytes()));
            parts.push(("word/footer2.xml".to_string(), even.to_xml().into_bytes()));
        }

        Package { parts }
    }

    fn document_xml(&self) -> String {
        let mut body = String::new();
        let last_index = self.sections.len().saturating_sub(1);
        for (index, section) in self.sections.iter().enumerate() {
            let sect = self.sect_pr_xml(section);
            let count = section.paragraphs.len();
            if index != last_index {
                debug_assert!(
                    count > 0,
                    "非末节至少要有一个段落，否则 sectPr 无处可挂（由语义层保证）"
                );
            }
            for (i, paragraph) in section.paragraphs.iter().enumerate() {
                // 非末节的分节符挂在该节最后一个段落上
                let inject = if index != last_index && i + 1 == count {
                    Some(sect.as_str())
                } else {
                    None
                };
                body.push_str(&paragraph.to_xml_with_sect(inject));
            }
        }
        // 末节的 sectPr 是 w:body 的最后一个子元素
        match self.sections.last() {
            Some(section) => body.push_str(&self.sect_pr_xml(section)),
            None => body.push_str(&self.sect_pr_xml(&DocxSection {
                paragraphs: Vec::new(),
                kind: SectionKind::Body,
                restart_page_numbering: false,
            })),
        }

        format!(
            r#"{DECL}<w:document xmlns:w="{W_NS}" xmlns:r="{R_NS}"><w:body>{body}</w:body></w:document>"#
        )
    }

    /// 一节的 `w:sectPr`。顺序按 `CT_SectPr`：
    /// `footerReference*` → `type` → `pgSz` → `pgMar` → `pgNumType`。
    fn sect_pr_xml(&self, section: &DocxSection) -> String {
        let mut out = String::from("<w:sectPr>");
        if self.footers.is_some() {
            out.push_str(&format!(
                r#"<w:footerReference w:type="default" r:id="{RID_FOOTER_ODD}"/>"#
            ));
            out.push_str(&format!(
                r#"<w:footerReference w:type="even" r:id="{RID_FOOTER_EVEN}"/>"#
            ));
        }
        if section.kind == SectionKind::Attachment {
            out.push_str(r#"<w:type w:val="nextPage"/>"#);
        }
        out.push_str(&self.page.to_xml());
        if section.restart_page_numbering {
            out.push_str(r#"<w:pgNumType w:start="1"/>"#);
        }
        out.push_str("</w:sectPr>");
        out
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

fn document_rels(has_footers: bool, links: &[ExternalLink]) -> String {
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
    for link in links {
        debug_assert!(
            !matches!(
                link.rid.as_str(),
                RID_STYLES | RID_SETTINGS | RID_FOOTER_ODD | RID_FOOTER_EVEN
            ),
            "外部关系 ID 不得与固定关系冲突：{}",
            link.rid
        );
        out.push_str(&format!(
            r#"<Relationship Id="{}" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/hyperlink" Target="{}" TargetMode="External"/>"#,
            escape_attr(&link.rid),
            escape_attr(&link.url)
        ));
    }
    out.push_str("</Relationships>");
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::body::{LineRule, ParaProps, RunProps};
    use crate::footer::FooterIndent;
    use crate::xml::check_well_formed;
    use crate::zip::read_zip;
    use dnx_core::{Align, Spec};

    fn paragraph(spec: &Spec, text: &str) -> Paragraph {
        Paragraph::simple(
            text,
            RunProps::new("仿宋", 32),
            ParaProps {
                line: Some((spec.docx_line_twips(), LineRule::Exact)),
                first_line_chars: Some(200),
                align: Some(Align::Justify),
            },
        )
    }

    fn section(spec: &Spec, kind: SectionKind, restart: bool, texts: &[&str]) -> DocxSection {
        DocxSection {
            paragraphs: texts.iter().map(|t| paragraph(spec, t)).collect(),
            kind,
            restart_page_numbering: restart,
        }
    }

    fn docx(with_footers: bool) -> Docx {
        let spec = Spec::standard();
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
            sections: vec![section(&spec, SectionKind::Body, false, &["一二三四五六七八九十"])],
            footers,
            links: Vec::new(),
        }
    }

    fn document_xml(docx: &Docx) -> String {
        String::from_utf8(docx.to_package().part("word/document.xml").unwrap().to_vec()).unwrap()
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
        let xml = document_xml(&docx(true));
        let footer_ref = xml.find("<w:footerReference").expect("应有 footerReference");
        let pg_sz = xml.find("<w:pgSz").expect("应有 pgSz");
        let pg_mar = xml.find("<w:pgMar").expect("应有 pgMar");
        assert!(footer_ref < pg_sz && pg_sz < pg_mar);
        // sectPr 必须是 w:body 的最后一个子元素
        assert!(xml.find("</w:sectPr>").unwrap() < xml.find("</w:body>").unwrap());
    }

    #[test]
    fn non_final_section_sect_pr_lives_in_its_last_paragraph() {
        let spec = Spec::standard();
        let docx = Docx {
            page: PageSetup::from_spec(&spec),
            defaults: DocDefaults { font: "仿宋".to_string(), size_half_pt: 32 },
            sections: vec![
                section(&spec, SectionKind::Body, false, &["正文一", "正文二"]),
                section(&spec, SectionKind::Attachment, false, &["附件正文"]),
            ],
            footers: None,
            links: Vec::new(),
        };
        let xml = document_xml(&docx);
        // 第一节的 sectPr 在该节最后一个段落（第二个 <w:p>）的 pPr 里
        let first_sect = xml.find("<w:sectPr>").expect("应有第一节 sectPr");
        let second_para = xml.find("正文二").expect("应有第二节段落");
        assert!(first_sect < second_para, "非末节 sectPr 必须挂在该节末段");
        // 末节 sectPr 在 body 末尾
        assert!(xml.rfind("<w:sectPr>").unwrap() > xml.find("附件正文").unwrap());
        assert!(xml.find("</w:sectPr>").unwrap() < xml.find("</w:body>").unwrap());
        assert_eq!(xml.matches("<w:sectPr>").count(), 2);
    }

    #[test]
    fn attachment_section_breaks_to_next_page_and_body_does_not() {
        let spec = Spec::standard();
        let docx = Docx {
            page: PageSetup::from_spec(&spec),
            defaults: DocDefaults { font: "仿宋".to_string(), size_half_pt: 32 },
            sections: vec![
                section(&spec, SectionKind::Body, false, &["正文"]),
                section(&spec, SectionKind::Attachment, false, &["附件"]),
            ],
            footers: None,
            links: Vec::new(),
        };
        let xml = document_xml(&docx);
        assert_eq!(xml.matches(r#"<w:type w:val="nextPage"/>"#).count(), 1);
        let body_sect = xml.find("<w:sectPr>").unwrap();
        let attachment_sect = xml.rfind("<w:sectPr>").unwrap();
        let next_page = xml.find(r#"<w:type w:val="nextPage"/>"#).unwrap();
        // nextPage 属于附件节（末节）的 sectPr
        assert!(next_page > attachment_sect, "附件节的 type 必须在它的 sectPr 里");
        // 正文节不写 type
        assert!(!xml[body_sect..attachment_sect].contains("<w:type"));
    }

    #[test]
    fn every_section_carries_complete_page_setup() {
        let spec = Spec::standard();
        let docx = Docx {
            page: PageSetup::from_spec(&spec),
            defaults: DocDefaults { font: "仿宋".to_string(), size_half_pt: 32 },
            sections: vec![
                section(&spec, SectionKind::Body, false, &["正文"]),
                section(&spec, SectionKind::Attachment, false, &["附件"]),
            ],
            footers: None,
            links: Vec::new(),
        };
        let xml = document_xml(&docx);
        // 页面设置不继承：两节各写一份 pgSz / pgMar
        assert_eq!(xml.matches("<w:pgSz").count(), 2);
        assert_eq!(xml.matches("<w:pgMar").count(), 2);
    }

    #[test]
    fn restart_page_numbering_writes_pg_num_type_per_section() {
        let spec = Spec::standard();
        let mut docx = Docx {
            page: PageSetup::from_spec(&spec),
            defaults: DocDefaults { font: "仿宋".to_string(), size_half_pt: 32 },
            sections: vec![
                section(&spec, SectionKind::Body, true, &["正文"]),
                section(&spec, SectionKind::Attachment, true, &["附件"]),
            ],
            footers: None,
            links: Vec::new(),
        };
        let xml = document_xml(&docx);
        assert_eq!(xml.matches(r#"<w:pgNumType w:start="1"/>"#).count(), 2);
        // pgNumType 在 pgMar 之后
        assert!(xml.find("<w:pgMar").unwrap() < xml.find("<w:pgNumType").unwrap());

        docx.sections[0].restart_page_numbering = false;
        docx.sections[1].restart_page_numbering = false;
        assert!(!document_xml(&docx).contains("<w:pgNumType"));
    }

    #[test]
    fn hyperlink_relationships_are_external_and_escape_urls() {
        let spec = Spec::standard();
        let docx = Docx {
            page: PageSetup::from_spec(&spec),
            defaults: DocDefaults { font: "仿宋".to_string(), size_half_pt: 32 },
            sections: vec![section(&spec, SectionKind::Body, false, &["正文"])],
            footers: None,
            links: vec![ExternalLink {
                rid: "rId5".to_string(),
                url: "https://example.com/a?x=1&y=2".to_string(),
            }],
        };
        let pkg = docx.to_package();
        let rels = String::from_utf8(pkg.part("word/_rels/document.xml.rels").unwrap().to_vec())
            .unwrap();
        assert!(rels.contains(r#"Id="rId5""#));
        assert!(rels.contains(r#"TargetMode="External""#));
        assert!(rels.contains("https://example.com/a?x=1&amp;y=2"), "URL 要转义");
        assert!(check_well_formed(&rels).is_ok());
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
        let xml = document_xml(&docx(true));
        let spec = Spec::standard();
        let (w, h) = spec.docx_page_twips();
        assert!(xml.contains(&format!(r#"<w:pgSz w:w="{w}" w:h="{h}"/>"#)));
        let line = spec.docx_line_twips();
        assert!(xml.contains(&format!(r#"w:line="{line}" w:lineRule="exact""#)));
    }
}
