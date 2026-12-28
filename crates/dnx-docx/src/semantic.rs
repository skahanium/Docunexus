//! 语义层：`Document` + `Meta` + `Spec` + `FontFamilies` → 机制层 [`Docx`]。
//!
//! 只做翻译，**不做校验**（C-57：校验只在 `dnx-doc` 做一次），**不感知模板**
//! （ADR-0018：模板是 `Spec` 的另一种来源）。版式参数、字体名、行距规则全部从
//! `Spec` 与 `FontFamilies` 读，这里不写死任何数值。
//!
//! 渲染规则（公文版式规范 §5 / §6 / §7 / §9）：
//!
//! - 公文标题（`Meta.title`）在正文节最前，用 `styles.title`。
//! - 标题块输出 `number` + `text` 单段，**编号与文字之间不插空格**；附件节的**第一个 `#`**
//!   按两段输出（`附件N` 用 `styles.heading1`、标题文字用 `styles.title`）——"第一个 `#`"
//!   的判定与 `dnx-doc::number` / `dnx-doc::validate` 同一口径：节内第一个一级标题，
//!   不要求它排在第 0 个块。
//! - 列表按正文段落输出，**不建 `word/numbering.xml`**：无序前缀 `"● "`、有序前缀 `"{i}. "`。
//! - 行内加粗 / 斜体写进 run 属性；段内 `\n` 输出为 `<w:br/>`；连续同链接的片段合并进
//!   一个 `w:hyperlink`，内部沿用正文样式。
//! - 落款（`Meta.signature` / `Meta.date`）在正文节末、第一个附件节之前：正文最后一个块
//!   之后空两行（两个空正文段落），再输出署名一行、成文日期一行；任一缺失则不输出。
//! - 表格与图片**不输出**：返回 [`DocxError::UnsupportedBlock`]，不静默丢弃。

use dnx_core::units::round_to_i32;
use dnx_core::{
    Align, Block, Document, ElementStyle, FontFamilies, HeadingLevel, Meta, Run as CoreRun,
    Section, SectionKind, Spec,
};

use crate::body::{ParaContent, ParaProps, Paragraph, Run, RunProps};
use crate::error::DocxError;
use crate::footer::{Footer, FooterIndent};
use crate::package::{Docx, DocxSection, ExternalLink, FIRST_EXTERNAL_RID};
use crate::page::PageSetup;
use crate::styles::DocDefaults;

/// 渲染一份文档。
///
/// 成功返回机制层 [`Docx`]，调用方再 `to_package().to_zip()`；写盘与原子写由调用方负责。
///
/// 失败只有两种：文档里有输出后端不支持的块（表格 / 图片），或某一节渲染不出任何段落
/// （空节——非末节的分节符无处可挂）。
pub fn render(
    document: &Document,
    meta: &Meta,
    spec: &Spec,
    fonts: &FontFamilies,
) -> Result<Docx, DocxError> {
    if document.sections.is_empty() {
        // `sections[0]` 恒为正文节（核心管线 §5）；没有节就没有标题与落款，
        // 静默产出一份空白 docx 不如报错。
        return Err(DocxError::EmptySection { index: 0 });
    }

    let mut renderer = Renderer {
        spec,
        fonts,
        links: Vec::new(),
    };

    let mut sections = Vec::with_capacity(document.sections.len());
    for (index, section) in document.sections.iter().enumerate() {
        let paragraphs = renderer.section_paragraphs(section, meta)?;
        if paragraphs.is_empty() {
            return Err(DocxError::EmptySection { index });
        }
        sections.push(DocxSection {
            paragraphs,
            kind: section.kind,
            restart_page_numbering: spec.page_number.restart_per_section,
        });
    }

    Ok(Docx {
        page: PageSetup::from_spec(spec),
        defaults: DocDefaults {
            font: fonts.get(spec.styles.body.font).to_string(),
            size_half_pt: half_pt(spec.styles.body.size_pt),
        },
        sections,
        footers: Some((renderer.footer(true), renderer.footer(false))),
        links: renderer.links,
    })
}

struct Renderer<'a> {
    spec: &'a Spec,
    fonts: &'a FontFamilies,
    /// 已分配的外部关系（按首次出现顺序，URL 去重）。
    links: Vec<ExternalLink>,
}

impl Renderer<'_> {
    /// 一节的全部段落。正文节额外带公文标题（最前）与落款（最后）。
    fn section_paragraphs(
        &mut self,
        section: &Section,
        meta: &Meta,
    ) -> Result<Vec<Paragraph>, DocxError> {
        let is_body = section.kind == SectionKind::Body;
        let mut paragraphs = Vec::new();
        if is_body {
            let title = self.spec.styles.title;
            paragraphs.push(self.text_paragraph(&meta.title, &title));
        }

        // 附件节的**第一个 `#`** 是节标题；与 dnx-doc::number 同一口径。
        let mut attachment_title_pending = section.kind == SectionKind::Attachment;
        for block in &section.blocks {
            paragraphs.extend(self.block_paragraphs(block, &mut attachment_title_pending)?);
        }

        if is_body {
            paragraphs.extend(self.signature_paragraphs(meta));
        }
        Ok(paragraphs)
    }

    fn block_paragraphs(
        &mut self,
        block: &Block,
        attachment_title_pending: &mut bool,
    ) -> Result<Vec<Paragraph>, DocxError> {
        match block {
            Block::Heading {
                level,
                number,
                text,
                ..
            } => {
                // 附件节标题：两段（`附件N` + 标题文字）
                if *attachment_title_pending && *level == HeadingLevel::H1 {
                    *attachment_title_pending = false;
                    let label = self.spec.styles.heading1;
                    let title = self.spec.styles.title;
                    return Ok(vec![
                        self.text_paragraph(number, &label),
                        self.text_paragraph(text, &title),
                    ]);
                }
                let style = heading_style(self.spec, *level);
                let mut text_with_number = String::with_capacity(number.len() + text.len());
                text_with_number.push_str(number);
                text_with_number.push_str(text);
                Ok(vec![self.text_paragraph(&text_with_number, &style)])
            }
            Block::Paragraph { runs, .. } => {
                let style = self.spec.styles.body;
                Ok(vec![Paragraph {
                    props: self.para_props(&style),
                    content: self.runs_to_content(&style, runs),
                }])
            }
            Block::List {
                ordered, items, ..
            } => {
                let style = self.spec.styles.body;
                let mut paragraphs = Vec::with_capacity(items.len());
                for (i, item) in items.iter().enumerate() {
                    let prefix = if *ordered {
                        format!("{}. ", i + 1)
                    } else {
                        "● ".to_string()
                    };
                    let mut content = vec![ParaContent::Run(Run {
                        props: self.run_props(&style, false, false),
                        text: prefix,
                    })];
                    content.extend(self.runs_to_content(&style, item));
                    paragraphs.push(Paragraph {
                        props: self.para_props(&style),
                        content,
                    });
                }
                Ok(paragraphs)
            }
            Block::Table { .. } => Err(DocxError::UnsupportedBlock { kind: "表格" }),
            Block::Image { .. } => Err(DocxError::UnsupportedBlock { kind: "图片" }),
        }
    }

    /// 落款：正文最后一个块之后空两行，再输出署名与成文日期各一行。
    ///
    /// `signature` / `date` 任一缺失则不输出（校验期已给 Warning）。
    fn signature_paragraphs(&mut self, meta: &Meta) -> Vec<Paragraph> {
        let (Some(signature), Some(date)) = (&meta.signature, &meta.date) else {
            return Vec::new();
        };
        let body = self.spec.styles.body;
        let blank = Paragraph {
            props: ParaProps {
                line: Some((self.spec.docx_line_twips(), body.line_rule)),
                first_line_chars: None,
                align: None,
            },
            content: Vec::new(),
        };
        let signature_style = self.spec.styles.signature;
        let date_style = self.spec.styles.date;
        vec![
            blank.clone(),
            blank,
            self.text_paragraph(signature, &signature_style),
            self.text_paragraph(date, &date_style),
        ]
    }

    /// 一个只含单 run 的段落。
    fn text_paragraph(&self, text: &str, style: &ElementStyle) -> Paragraph {
        Paragraph {
            props: self.para_props(style),
            content: vec![ParaContent::Run(Run {
                props: self.run_props(style, false, false),
                text: text.to_string(),
            })],
        }
    }

    /// 行内片段 → 段落内容；连续同链接的片段合并进一个 `w:hyperlink`。
    fn runs_to_content(&mut self, style: &ElementStyle, runs: &[CoreRun]) -> Vec<ParaContent> {
        let mut content = Vec::new();
        let mut i = 0;
        while i < runs.len() {
            match &runs[i].link {
                None => {
                    content.push(ParaContent::Run(self.core_run(style, &runs[i])));
                    i += 1;
                }
                Some(url) => {
                    let rid = self.link_rid(url);
                    let mut group = Vec::new();
                    while i < runs.len() && runs[i].link.as_deref() == Some(url.as_str()) {
                        group.push(self.core_run(style, &runs[i]));
                        i += 1;
                    }
                    content.push(ParaContent::Hyperlink { rid, runs: group });
                }
            }
        }
        content
    }

    fn core_run(&self, style: &ElementStyle, run: &CoreRun) -> Run {
        Run {
            props: self.run_props(style, run.bold, run.italic),
            text: run.text.clone(),
        }
    }

    /// 取（或分配）某个 URL 的关系 ID。同 URL 复用同一个关系。
    fn link_rid(&mut self, url: &str) -> String {
        if let Some(link) = self.links.iter().find(|link| link.url == url) {
            return link.rid.clone();
        }
        let rid = format!("rId{}", FIRST_EXTERNAL_RID + self.links.len() as u32);
        self.links.push(ExternalLink {
            rid: rid.clone(),
            url: url.to_string(),
        });
        rid
    }

    fn para_props(&self, style: &ElementStyle) -> ParaProps {
        ParaProps {
            line: Some((self.spec.docx_line_twips(), style.line_rule)),
            first_line_chars: indent_chars(style),
            align: Some(style.align),
        }
    }

    fn run_props(&self, style: &ElementStyle, bold: bool, italic: bool) -> RunProps {
        RunProps {
            font: self.fonts.get(style.font).to_string(),
            size_half_pt: half_pt(style.size_pt),
            bold: style.bold || bold,
            italic,
        }
    }

    /// 奇偶页脚。居中时不施加缩进（否则居中页码会被推偏）。
    fn footer(&self, odd: bool) -> Footer {
        let page_number = &self.spec.page_number;
        let align = if odd {
            page_number.odd_align
        } else {
            page_number.even_align
        };
        let inset = round_to_i32(page_number.inset_chars * 100.0).max(0) as u32;
        let indent = match align {
            Align::Right => FooterIndent::Right(inset),
            Align::Left => FooterIndent::Left(inset),
            _ => FooterIndent::None,
        };
        let style = self.spec.styles.page_number;
        Footer {
            align,
            indent,
            font: self.fonts.get(style.font).to_string(),
            size_half_pt: half_pt(style.size_pt),
            format: page_number.format.clone(),
        }
    }
}

/// 字号（磅）→ `w:sz`（半磅）。
fn half_pt(size_pt: f64) -> i32 {
    round_to_i32(size_pt * 2.0)
}

/// 首行缩进（字符数）→ `w:firstLineChars`（1/100 字符）。0 表示不缩进、不写 `w:ind`。
fn indent_chars(style: &ElementStyle) -> Option<u32> {
    if style.first_line_indent_chars <= 0.0 {
        return None;
    }
    Some(round_to_i32(style.first_line_indent_chars * 100.0).max(0) as u32)
}

/// 四级标题各取自己的样式（按值返回：`ElementStyle` 是 `Copy`）。
fn heading_style(spec: &Spec, level: HeadingLevel) -> ElementStyle {
    match level {
        HeadingLevel::H1 => spec.styles.heading1,
        HeadingLevel::H2 => spec.styles.heading2,
        HeadingLevel::H3 => spec.styles.heading3,
        HeadingLevel::H4 => spec.styles.heading4,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::xml::check_well_formed;
    use crate::zip::read_zip;
    use dnx_core::{LineRule, Span};

    fn fonts() -> FontFamilies {
        FontFamilies {
            xiao_biao_song: "小标宋假名".to_string(),
            fang_song: "仿宋假名".to_string(),
            hei_ti: "黑体假名".to_string(),
            kai_ti: "楷体假名".to_string(),
            song_ti: "宋体假名".to_string(),
        }
    }

    fn meta() -> Meta {
        Meta {
            doc_id: "notice-001".to_string(),
            title: "关于开展年度工作总结的通知".to_string(),
            signature: Some("某某单位".to_string()),
            date: Some("2026年12月25日".to_string()),
        }
    }

    fn span() -> Span {
        Span { start: 0, end: 0 }
    }

    fn heading(level: HeadingLevel, number: &str, text: &str) -> Block {
        Block::Heading {
            level,
            number: number.to_string(),
            text: text.to_string(),
            span: span(),
        }
    }

    fn run(text: &str) -> CoreRun {
        CoreRun {
            text: text.to_string(),
            bold: false,
            italic: false,
            link: None,
        }
    }

    fn link(text: &str, url: &str) -> CoreRun {
        CoreRun {
            text: text.to_string(),
            bold: false,
            italic: false,
            link: Some(url.to_string()),
        }
    }

    fn paragraph(runs: Vec<CoreRun>) -> Block {
        Block::Paragraph { runs, span: span() }
    }

    fn body(blocks: Vec<Block>) -> Section {
        Section {
            kind: SectionKind::Body,
            blocks,
        }
    }

    fn attachment(blocks: Vec<Block>) -> Section {
        Section {
            kind: SectionKind::Attachment,
            blocks,
        }
    }

    fn render_ok(document: &Document, meta: &Meta, spec: &Spec) -> Docx {
        render(document, meta, spec, &fonts()).expect("应能渲染")
    }

    fn document_xml(docx: &Docx) -> String {
        part_xml(docx, "word/document.xml")
    }

    fn part_xml(docx: &Docx, name: &str) -> String {
        String::from_utf8(docx.to_package().part(name).unwrap().to_vec()).unwrap()
    }

    /// 每段落的纯文本（模型层：run 文本直接拼接——XML 里相邻 run 之间隔着标签）。
    fn paragraph_texts(docx: &Docx) -> Vec<String> {
        docx.sections
            .iter()
            .flat_map(|section| section.paragraphs.iter())
            .map(|paragraph| {
                paragraph
                    .content
                    .iter()
                    .map(|item| match item {
                        ParaContent::Run(run) => run.text.clone(),
                        ParaContent::Hyperlink { runs, .. } => {
                            runs.iter().map(|run| run.text.clone()).collect::<String>()
                        }
                    })
                    .collect::<String>()
            })
            .collect()
    }

    #[test]
    fn title_is_the_first_paragraph_and_uses_the_title_style() {
        let document = Document {
            sections: vec![body(vec![paragraph(vec![run("正文")])])],
        };
        let docx = render_ok(&document, &meta(), &Spec::standard());
        let xml = document_xml(&docx);
        let title = xml.find("关于开展年度工作总结的通知").expect("应有标题");
        let body_text = xml.find("正文").expect("应有正文");
        assert!(title < body_text, "公文标题在正文之前");
        // 二号小标宋居中，标题段用 Spec 里的 atLeast
        assert!(xml.contains(r#"w:eastAsia="小标宋假名""#));
        assert!(xml.contains(r#"<w:jc w:val="center"/>"#));
        assert!(xml.contains(r#"<w:sz w:val="44"/>"#));
        assert!(xml.contains(r#"w:lineRule="atLeast""#));
    }

    #[test]
    fn attachment_sections_do_not_repeat_the_document_title() {
        let document = Document {
            sections: vec![
                body(vec![paragraph(vec![run("正文")])]),
                attachment(vec![heading(HeadingLevel::H1, "附件1", "提纲")]),
            ],
        };
        let xml = document_xml(&render_ok(&document, &meta(), &Spec::standard()));
        assert_eq!(xml.matches("关于开展年度工作总结的通知").count(), 1);
    }

    #[test]
    fn headings_concatenate_number_and_text_without_a_space() {
        let document = Document {
            sections: vec![body(vec![heading(HeadingLevel::H1, "一、", "总体要求")])],
        };
        let xml = document_xml(&render_ok(&document, &meta(), &Spec::standard()));
        assert!(xml.contains("一、总体要求"), "编号与文字之间不插空格");
        assert!(!xml.contains("一、 总体要求"));
    }

    #[test]
    fn heading_levels_use_their_own_styles() {
        let document = Document {
            sections: vec![body(vec![
                heading(HeadingLevel::H1, "一、", "一级"),
                heading(HeadingLevel::H2, "（一）", "二级"),
                heading(HeadingLevel::H3, "1.", "三级"),
                heading(HeadingLevel::H4, "（1）", "四级"),
            ])],
        };
        let xml = document_xml(&render_ok(&document, &meta(), &Spec::standard()));
        assert!(xml.contains(r#"w:eastAsia="黑体假名""#), "一级标题用黑体");
        assert!(xml.contains(r#"w:eastAsia="楷体假名""#), "二级标题用楷体");
        assert!(xml.contains("<w:b/>"), "三级标题加粗");
    }

    #[test]
    fn attachment_first_heading_becomes_two_paragraphs() {
        let document = Document {
            sections: vec![
                body(vec![paragraph(vec![run("正文")])]),
                attachment(vec![
                    heading(HeadingLevel::H1, "附件1", "年度工作总结提纲"),
                    paragraph(vec![run("附件正文")]),
                ]),
            ],
        };
        let docx = render_ok(&document, &meta(), &Spec::standard());
        let xml = document_xml(&docx);
        let label = xml.find("附件1").expect("应有附件N");
        let title = xml.find("年度工作总结提纲").expect("应有附件标题");
        assert!(label < title, "先输出附件N，再输出标题文字");
        // 附件N 用一级标题样式（三号黑体），标题文字用标题样式（二号小标宋）
        let label_para = &xml[xml[..label].rfind("<w:p>").unwrap()..label];
        assert!(label_para.contains(r#"w:eastAsia="黑体假名""#));
        assert!(label_para.contains(r#"<w:sz w:val="32"/>"#));
        let title_para = &xml[xml[..title].rfind("<w:p>").unwrap()..title];
        assert!(title_para.contains(r#"w:eastAsia="小标宋假名""#));
        assert!(title_para.contains(r#"<w:sz w:val="44"/>"#));
    }

    #[test]
    fn attachment_title_is_the_first_h1_even_when_it_is_not_the_first_block() {
        // 与 dnx-doc::number / validate 同一口径：节内第一个 `#`，不要求排在第 0 个块。
        let document = Document {
            sections: vec![
                body(vec![paragraph(vec![run("正文")])]),
                attachment(vec![
                    paragraph(vec![run("附件说明")]),
                    heading(HeadingLevel::H1, "附件1", "提纲"),
                ]),
            ],
        };
        let texts = paragraph_texts(&render_ok(&document, &meta(), &Spec::standard()));
        assert!(texts.contains(&"附件1".to_string()), "{texts:?}");
        assert!(texts.contains(&"提纲".to_string()), "{texts:?}");
        assert!(!texts.iter().any(|text| text == "附件1提纲"), "{texts:?}");
    }

    #[test]
    fn attachment_second_h1_is_a_single_paragraph() {
        let document = Document {
            sections: vec![
                body(vec![paragraph(vec![run("正文")])]),
                attachment(vec![
                    heading(HeadingLevel::H1, "附件1", "提纲"),
                    heading(HeadingLevel::H1, "一、", "补充说明"),
                ]),
            ],
        };
        let texts = paragraph_texts(&render_ok(&document, &meta(), &Spec::standard()));
        assert!(texts.contains(&"一、补充说明".to_string()), "{texts:?}");
    }

    #[test]
    fn body_paragraphs_carry_indent_alignment_and_line_rule_from_spec() {
        let document = Document {
            sections: vec![body(vec![paragraph(vec![run("正文一段")])])],
        };
        let xml = document_xml(&render_ok(&document, &meta(), &Spec::standard()));
        assert!(xml.contains(r#"<w:ind w:firstLineChars="200"/>"#));
        assert!(xml.contains(r#"<w:jc w:val="both"/>"#));
        assert!(xml.contains(r#"w:line="576" w:lineRule="exact""#));
        assert!(xml.contains(r#"w:eastAsia="仿宋假名""#));
    }

    #[test]
    fn inline_bold_italic_and_line_breaks_are_rendered() {
        let document = Document {
            sections: vec![body(vec![paragraph(vec![
                run("普通"),
                CoreRun {
                    text: "加粗".to_string(),
                    bold: true,
                    italic: false,
                    link: None,
                },
                CoreRun {
                    text: "斜体".to_string(),
                    bold: false,
                    italic: true,
                    link: None,
                },
                run("换行前\n换行后"),
            ])])],
        };
        let xml = document_xml(&render_ok(&document, &meta(), &Spec::standard()));
        assert!(xml.contains("<w:b/>"));
        assert!(xml.contains("<w:i/>"));
        assert!(xml.contains("<w:br/>"));
    }

    #[test]
    fn hyperlinks_get_external_relationships_and_reuse_rid_per_url() {
        let document = Document {
            sections: vec![body(vec![paragraph(vec![
                link("要点", "https://example.com/guide"),
                run("与"),
                link("同一链接", "https://example.com/guide"),
                link("另一链接", "https://example.com/other"),
            ])])],
        };
        let docx = render_ok(&document, &meta(), &Spec::standard());
        let xml = document_xml(&docx);
        let rels = part_xml(&docx, "word/_rels/document.xml.rels");
        // 同 URL 复用同一个关系；被普通文字隔开的两段各是一个 w:hyperlink
        assert_eq!(xml.matches("<w:hyperlink").count(), 3);
        assert_eq!(xml.matches(r#"r:id="rId5""#).count(), 2);
        assert_eq!(docx.links.len(), 2);
        assert_eq!(docx.links[0].rid, "rId5");
        assert_eq!(docx.links[1].rid, "rId6");
        assert!(rels.contains(r#"TargetMode="External""#));
        assert!(rels.contains(r#"Target="https://example.com/guide""#));
        // 内部文字沿用正文样式：不加蓝字与下划线
        assert!(!xml.contains("<w:color"));
        assert!(!xml.contains("<w:u "));
    }

    #[test]
    fn consecutive_runs_with_the_same_link_share_one_hyperlink() {
        let document = Document {
            sections: vec![body(vec![paragraph(vec![
                link("前半", "https://example.com/guide"),
                link("后半", "https://example.com/guide"),
            ])])],
        };
        let docx = render_ok(&document, &meta(), &Spec::standard());
        let xml = document_xml(&docx);
        assert_eq!(xml.matches("<w:hyperlink").count(), 1);
        assert_eq!(docx.links.len(), 1);
        assert_eq!(paragraph_texts(&docx)[1], "前半后半");
    }

    #[test]
    fn unordered_list_items_get_bullet_prefix_and_no_numbering_part() {
        let document = Document {
            sections: vec![body(vec![Block::List {
                ordered: false,
                items: vec![vec![run("第一项")], vec![run("第二项")]],
                span: span(),
            }])],
        };
        let docx = render_ok(&document, &meta(), &Spec::standard());
        let texts = paragraph_texts(&docx);
        assert!(texts.contains(&"● 第一项".to_string()), "{texts:?}");
        assert!(texts.contains(&"● 第二项".to_string()), "{texts:?}");
        assert!(
            docx.to_package().part("word/numbering.xml").is_none(),
            "不建 numbering.xml"
        );
    }

    #[test]
    fn ordered_list_items_are_numbered_from_one() {
        let document = Document {
            sections: vec![body(vec![Block::List {
                ordered: true,
                items: vec![vec![run("甲")], vec![run("乙")], vec![run("丙")]],
                span: span(),
            }])],
        };
        let texts = paragraph_texts(&render_ok(&document, &meta(), &Spec::standard()));
        assert!(texts.contains(&"1. 甲".to_string()), "{texts:?}");
        assert!(texts.contains(&"2. 乙".to_string()), "{texts:?}");
        assert!(texts.contains(&"3. 丙".to_string()), "{texts:?}");
    }

    #[test]
    fn list_items_keep_inline_formatting_and_links() {
        let document = Document {
            sections: vec![body(vec![Block::List {
                ordered: false,
                items: vec![vec![
                    CoreRun {
                        text: "加粗".to_string(),
                        bold: true,
                        italic: false,
                        link: None,
                    },
                    link("链接", "https://example.com/guide"),
                ]],
                span: span(),
            }])],
        };
        let docx = render_ok(&document, &meta(), &Spec::standard());
        let xml = document_xml(&docx);
        assert!(xml.contains("<w:b/>"));
        assert!(xml.contains("<w:hyperlink"));
        assert_eq!(paragraph_texts(&docx)[1], "● 加粗链接");
    }

    #[test]
    fn signature_block_has_two_blank_lines_then_signature_and_date() {
        let document = Document {
            sections: vec![body(vec![paragraph(vec![run("正文")])])],
        };
        let xml = document_xml(&render_ok(&document, &meta(), &Spec::standard()));
        let body_text = xml.find("正文").unwrap();
        let signature = xml.find("某某单位").expect("应有署名");
        let date = xml.find("2026年12月25日").expect("应有成文日期");
        assert!(body_text < signature && signature < date);
        // 两个空段落占 2 × 行距：带 spacing、无 run 的空 <w:p>
        let signature_para_start = xml[..signature].rfind("<w:p>").unwrap();
        let between = &xml[body_text..signature_para_start];
        assert_eq!(between.matches("<w:p>").count(), 2, "落款前空两行");
        assert_eq!(between.matches("<w:r>").count(), 0, "空段落不带 run");
        assert!(between.contains(r#"w:line="576" w:lineRule="exact""#));
        // 落款右对齐、无首行缩进
        let signature_para = &xml[signature_para_start..signature];
        assert!(signature_para.contains(r#"<w:jc w:val="right"/>"#));
        assert!(!signature_para.contains("<w:ind"));
    }

    #[test]
    fn signature_is_omitted_when_either_field_is_missing() {
        let document = Document {
            sections: vec![body(vec![paragraph(vec![run("正文")])])],
        };
        for meta in [
            Meta {
                signature: None,
                ..meta()
            },
            Meta {
                date: None,
                ..meta()
            },
        ] {
            let xml = document_xml(&render_ok(&document, &meta, &Spec::standard()));
            assert!(!xml.contains("某某单位"));
            assert!(!xml.contains("2026年12月25日"));
        }
    }

    #[test]
    fn signature_sits_before_the_first_attachment_section() {
        let document = Document {
            sections: vec![
                body(vec![paragraph(vec![run("正文")])]),
                attachment(vec![heading(HeadingLevel::H1, "附件1", "提纲")]),
            ],
        };
        let xml = document_xml(&render_ok(&document, &meta(), &Spec::standard()));
        let signature = xml.find("某某单位").unwrap();
        let attachment = xml.find("附件1").unwrap();
        assert!(signature < attachment, "落款在正文节末、附件节之前");
    }

    #[test]
    fn attachment_section_breaks_to_next_page() {
        let document = Document {
            sections: vec![
                body(vec![paragraph(vec![run("正文")])]),
                attachment(vec![heading(HeadingLevel::H1, "附件1", "提纲")]),
            ],
        };
        let xml = document_xml(&render_ok(&document, &meta(), &Spec::standard()));
        assert_eq!(xml.matches(r#"<w:type w:val="nextPage"/>"#).count(), 1);
        assert_eq!(xml.matches("<w:sectPr>").count(), 2);
    }

    #[test]
    fn restart_per_section_is_read_from_spec() {
        let document = Document {
            sections: vec![
                body(vec![paragraph(vec![run("正文")])]),
                attachment(vec![heading(HeadingLevel::H1, "附件1", "提纲")]),
            ],
        };
        let mut spec = Spec::standard();
        assert!(!document_xml(&render_ok(&document, &meta(), &spec)).contains("<w:pgNumType"));
        spec.page_number.restart_per_section = true;
        let xml = document_xml(&render_ok(&document, &meta(), &spec));
        assert_eq!(xml.matches(r#"<w:pgNumType w:start="1"/>"#).count(), 2);
    }

    #[test]
    fn footers_use_page_number_style_and_inset_from_spec() {
        let document = Document {
            sections: vec![body(vec![paragraph(vec![run("正文")])])],
        };
        let docx = render_ok(&document, &meta(), &Spec::standard());
        let odd = part_xml(&docx, "word/footer1.xml");
        let even = part_xml(&docx, "word/footer2.xml");
        assert!(odd.contains(r#"<w:jc w:val="right"/>"#));
        assert!(odd.contains(r#"<w:ind w:rightChars="100"/>"#));
        assert!(even.contains(r#"<w:jc w:val="left"/>"#));
        assert!(even.contains(r#"<w:ind w:leftChars="100"/>"#));
        assert!(odd.contains(r#"w:eastAsia="宋体假名""#));
        assert!(odd.contains(r#"<w:sz w:val="28"/>"#));
        assert!(odd.contains(" PAGE "));
    }

    #[test]
    fn centered_page_number_drops_the_indent() {
        let document = Document {
            sections: vec![body(vec![paragraph(vec![run("正文")])])],
        };
        let mut spec = Spec::standard();
        spec.page_number.odd_align = Align::Center;
        spec.page_number.even_align = Align::Center;
        let docx = render_ok(&document, &meta(), &spec);
        let odd = part_xml(&docx, "word/footer1.xml");
        assert!(odd.contains(r#"<w:jc w:val="center"/>"#));
        assert!(!odd.contains("<w:ind"));
    }

    #[test]
    fn line_rule_comes_from_spec_not_hardcoded() {
        let document = Document {
            sections: vec![body(vec![paragraph(vec![run("正文")])])],
        };
        let mut spec = Spec::standard();
        spec.styles.title.line_rule = LineRule::Exact;
        let xml = document_xml(&render_ok(&document, &meta(), &spec));
        // 标题段跟着 Spec 变；正文段仍是 exact
        let title = xml.find("关于开展年度工作总结的通知").unwrap();
        let title_para = &xml[xml[..title].rfind("<w:p>").unwrap()..title];
        assert!(title_para.contains(r#"w:lineRule="exact""#));
        assert!(!title_para.contains(r#"w:lineRule="atLeast""#));
    }

    #[test]
    fn indent_and_line_value_come_from_spec_not_hardcoded() {
        let document = Document {
            sections: vec![body(vec![paragraph(vec![run("正文一段")])])],
        };
        let mut spec = Spec::standard();
        spec.styles.body.first_line_indent_chars = 0.0;
        spec.line_pt = 30.0;
        let xml = document_xml(&render_ok(&document, &meta(), &spec));
        let body_text = xml.find("正文一段").unwrap();
        let body_para = &xml[xml[..body_text].rfind("<w:p>").unwrap()..body_text];
        assert!(!body_para.contains("<w:ind"), "0 字符缩进不写 w:ind");
        assert!(body_para.contains(r#"w:line="600""#), "行距值跟着 Spec 走");
    }

    #[test]
    fn fonts_come_from_font_families_not_hardcoded() {
        let document = Document {
            sections: vec![body(vec![paragraph(vec![run("正文")])])],
        };
        let mut custom = fonts();
        custom.fang_song = "另一个仿宋名".to_string();
        let docx = render(&document, &meta(), &Spec::standard(), &custom).unwrap();
        let xml = document_xml(&docx);
        assert!(xml.contains(r#"w:eastAsia="另一个仿宋名""#));
        let styles = part_xml(&docx, "word/styles.xml");
        assert!(
            styles.contains(r#"w:eastAsia="另一个仿宋名""#),
            "docDefaults 用正文字体"
        );
    }

    #[test]
    fn tables_and_images_are_rejected() {
        let table = Document {
            sections: vec![body(vec![Block::Table {
                rows: vec![vec!["表头".to_string()]],
                span: span(),
            }])],
        };
        assert_eq!(
            render(&table, &meta(), &Spec::standard(), &fonts()),
            Err(DocxError::UnsupportedBlock { kind: "表格" })
        );

        let image = Document {
            sections: vec![body(vec![Block::Image {
                src: "资源/图1.png".to_string(),
                span: span(),
            }])],
        };
        assert_eq!(
            render(&image, &meta(), &Spec::standard(), &fonts()),
            Err(DocxError::UnsupportedBlock { kind: "图片" })
        );
    }

    #[test]
    fn empty_section_is_rejected() {
        let document = Document {
            sections: vec![body(vec![paragraph(vec![run("正文")])]), attachment(vec![])],
        };
        assert_eq!(
            render(&document, &meta(), &Spec::standard(), &fonts()),
            Err(DocxError::EmptySection { index: 1 })
        );
    }

    #[test]
    fn document_without_sections_is_rejected() {
        let document = Document {
            sections: Vec::new(),
        };
        assert_eq!(
            render(&document, &meta(), &Spec::standard(), &fonts()),
            Err(DocxError::EmptySection { index: 0 })
        );
    }

    #[test]
    fn errors_are_readable() {
        let text = DocxError::UnsupportedBlock { kind: "表格" }.to_string();
        assert!(text.contains("表格"));
        let text = DocxError::EmptySection { index: 2 }.to_string();
        assert!(text.contains('2'));
    }

    #[test]
    fn every_part_is_well_formed_and_bytes_are_reproducible() {
        let document = Document {
            sections: vec![
                body(vec![
                    heading(HeadingLevel::H1, "一、", "总体要求"),
                    paragraph(vec![run("正文一段"), run("换行\n第二行")]),
                    Block::List {
                        ordered: false,
                        items: vec![vec![run("列表项")]],
                        span: span(),
                    },
                ]),
                attachment(vec![heading(HeadingLevel::H1, "附件1", "提纲")]),
            ],
        };
        let docx = render_ok(&document, &meta(), &Spec::standard());
        let pkg = docx.to_package();
        for (name, data) in &pkg.parts {
            let xml = String::from_utf8(data.clone()).unwrap();
            check_well_formed(&xml).unwrap_or_else(|e| panic!("{name} 不是良构 XML：{e}"));
        }
        let first = pkg.to_zip();
        let second = render_ok(&document, &meta(), &Spec::standard())
            .to_package()
            .to_zip();
        assert_eq!(first, second, "同一输入生成字节相同");
        let read = read_zip(&first).expect("应能读回");
        assert_eq!(read.len(), pkg.parts.len());
    }
}
