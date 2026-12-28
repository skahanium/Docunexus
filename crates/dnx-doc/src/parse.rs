//! markdown 正文 → 契约层的 [`Document`]。
//!
//! 规格出处：`docs/长期/核心管线.md` §4.2（解析规则）与 §5.3（契约字段）；约束见
//! `docs/长期/需求与约束总册.md` C-22 ~ C-27、C-75。
//!
//! **一次报一个**：[`parse`] 返回 `Result`，遇到第一个不支持的构造就停——结构性问题
//! 无法表示成 `Document`，只能让作者改 markdown。"结构完整但内容有错"（标题跳级、
//! 手写编号、缺字）由 S1.4 的 `Vec<Diagnostic>` 负责，那一类能一次报全。
//!
//! **事件流与源文本要对着看**：分节符（`---`）、setext 标题、ATX 标题这三种东西在
//! 事件里长得一样（`Event::Rule` 与 `Tag::Heading`），只能回源串里看那一段字节才能
//! 分开。所以 [`Builder`] 手里握着整份源串。

use std::ops::Range;

use dnx_core::{Block, Document, HeadingLevel, Run, Section, SectionKind, Span};
use pulldown_cmark::{Event, HeadingLevel as MdHeadingLevel, Options, Parser, Tag, TagEnd};

use crate::error::DocError;

/// 只开表格。**其余一律不开**——尤其 `ENABLE_SMART_PUNCTUATION`，它会把 `---` 换成
/// `—`、`...` 换成 `…`、`"x"` 换成 `“x”`，直接改写公文标点。
const OPTIONS: Options = Options::ENABLE_TABLES;

/// 字节序标记（BOM），UTF-8 下占三个字节。
const BOM: char = '\u{FEFF}';

/// 把 markdown 正文解析成 [`Document`]。公文标题取自 `Meta`，不在这里。
///
/// 标题的 `number` 一律是空串——自动编号是 S1.4 的事。
pub fn parse(markdown: &str) -> Result<Document, DocError> {
    if markdown.starts_with(BOM) {
        // BOM 不算空白：带 BOM 的 `# 标题` 会被 pulldown-cmark 当成普通段落，第一个
        // 标题静默消失，导出后还多三个看不见的字节。悄悄剥掉又会让字节跨度与文件
        // 对不上（编辑器色带偏三个字节），所以直接报错，让作者另存一次。
        return Err(unsupported(
            Span {
                start: 0,
                end: BOM.len_utf8(),
            },
            "文件开头的 BOM",
            "另存为不带 BOM 的 UTF-8；带 BOM 时第一个标题会被吃成普通段落",
        ));
    }
    let mut builder = Builder::new(markdown);
    for (event, range) in Parser::new_ext(markdown, OPTIONS).into_offset_iter() {
        builder.on_event(event, range)?;
    }
    builder.finish()
}

/// 行内样式栈里的一项。行内标签可以嵌套（`***粗斜***`、链接里加粗），所以用栈。
#[derive(Debug)]
enum Style {
    /// `**`。
    Bold,
    /// `*`。
    Italic,
    /// `[文字](链接)` 的目标。
    Link(String),
}

/// 落在片段上的样式，由样式栈折叠得出。
#[derive(Debug, Default, Clone)]
struct InlineStyle {
    /// 加粗。
    bold: bool,
    /// 斜体。
    italic: bool,
    /// 最内层链接的目标。
    link: Option<String>,
}

/// 当前所在的块级容器。栈顶决定行内内容往哪儿落、哪些构造算"不支持"。
#[derive(Debug)]
enum Ctx {
    /// 标题：只收纯文本。
    Heading {
        /// 层级。
        level: HeadingLevel,
        /// 标题文本（不含编号）。
        text: String,
    },
    /// 顶层段落：收片段；图片必须独占一段，所以要记住有没有别的内容。
    Paragraph {
        /// 行内片段。
        runs: Vec<Run>,
        /// 段落里的图片（`src`）。
        images: Vec<String>,
        /// 段落里除图片外还有文字或行内格式。
        other: bool,
    },
    /// 列表。
    List {
        /// 有序列表为 `true`。
        ordered: bool,
        /// 每个列表项的片段。
        items: Vec<Vec<Run>>,
    },
    /// 列表项。紧列表的项里直接是行内内容（`pulldown-cmark` 对紧列表不给段落事件），
    /// 松列表的项里是段落——两种都要接。
    Item {
        /// 行内片段。
        runs: Vec<Run>,
        /// 项里已经出现过几个段落。
        paragraphs: usize,
    },
    /// 松列表项里的段落。
    ItemParagraph {
        /// 行内片段。
        runs: Vec<Run>,
    },
    /// 表格。
    Table {
        /// 行列文本，`rows[0]` 是表头行。
        rows: Vec<Vec<String>>,
        /// 表头（分隔行）定的列数。行里比它多的单元格会被解析器悄悄丢掉，所以要自己数一遍。
        columns: usize,
    },
    /// 表头行或表体行。
    TableRow {
        /// 本行的单元格。
        cells: Vec<String>,
    },
    /// 单元格：只收纯文本。
    Cell {
        /// 单元格文本。
        text: String,
    },
    /// 图片：alt 文本丢弃，契约无处安放。
    Image,
}

/// 事件流 → 文档模型的消费方。
struct Builder<'a> {
    /// 整份源串。
    source: &'a str,
    /// 已经收尾的节。
    sections: Vec<Section>,
    /// 当前节正在收集的块。
    blocks: Vec<Block>,
    /// 当前节的种类；第一个分节符之后恒为附件节。
    kind: SectionKind,
    /// 开启当前节的那个分节符，附件节缺标题时错误消息要用。
    break_span: Option<Span>,
    /// 块级上下文栈。
    stack: Vec<Ctx>,
    /// 行内样式栈。
    styles: Vec<Style>,
}

impl<'a> Builder<'a> {
    fn new(source: &'a str) -> Self {
        Builder {
            source,
            sections: Vec::new(),
            blocks: Vec::new(),
            kind: SectionKind::Body,
            break_span: None,
            stack: Vec::new(),
            styles: Vec::new(),
        }
    }

    fn on_event(&mut self, event: Event<'_>, range: Range<usize>) -> Result<(), DocError> {
        match event {
            Event::Start(tag) => self.on_start(tag, range),
            Event::End(tag_end) => self.on_end(tag_end, range),
            Event::Text(text) => {
                self.push_text(&text);
                Ok(())
            }
            Event::SoftBreak | Event::HardBreak => self.push_break(span_of(&range)),
            Event::Rule => self.on_rule(range),
            Event::Code(_) => Err(unsupported(
                span_of(&range),
                "行内代码",
                "公文正文不使用行内代码；要强调请用加粗",
            )),
            Event::Html(_) | Event::InlineHtml(_) => Err(unsupported(
                span_of(&range),
                "HTML",
                "公文正文不使用 HTML，写成纯文本",
            )),
            // 下面四种要开对应选项才会出现，我们一个选项都没开。
            Event::TaskListMarker(_)
            | Event::FootnoteReference(_)
            | Event::InlineMath(_)
            | Event::DisplayMath(_) => Err(unsupported(
                span_of(&range),
                "任务列表、脚注或数学公式",
                "解析器没有开启这些语法",
            )),
        }
    }

    fn on_start(&mut self, tag: Tag<'_>, range: Range<usize>) -> Result<(), DocError> {
        let span = span_of(&range);
        match tag {
            Tag::Paragraph => self.start_paragraph(span),
            Tag::Heading { level, .. } => self.start_heading(level, range),
            Tag::List(start) => self.start_list(start.is_some(), span),
            Tag::Item => self.start_item(span),
            Tag::Table(alignments) => self.start_table(alignments.len(), span),
            Tag::TableHead | Tag::TableRow => self.start_table_row(span),
            Tag::TableCell => self.start_cell(span),
            Tag::Emphasis => self.start_inline(Style::Italic, span),
            Tag::Strong => self.start_inline(Style::Bold, span),
            Tag::Link { dest_url, .. } => {
                self.start_inline(Style::Link(dest_url.to_string()), span)
            }
            Tag::Image { dest_url, .. } => self.start_image(dest_url.to_string(), span),
            Tag::BlockQuote(_) => Err(unsupported(
                span,
                "引用块",
                "公文正文不使用引用块，去掉 `>` 写成普通段落",
            )),
            Tag::CodeBlock(_) => Err(unsupported(
                span,
                "代码块",
                "公文正文不使用代码块，写成普通段落",
            )),
            Tag::HtmlBlock => Err(unsupported(span, "HTML 块", "公文正文不使用 HTML")),
            // 下面这些要开对应选项才会出现，我们一个选项都没开。
            Tag::Strikethrough | Tag::Superscript | Tag::Subscript => Err(unsupported(
                span,
                "删除线、上标或下标",
                "解析器没有开启这些语法",
            )),
            Tag::FootnoteDefinition(_)
            | Tag::DefinitionList
            | Tag::DefinitionListTitle
            | Tag::DefinitionListDefinition
            | Tag::MetadataBlock(_) => Err(unsupported(
                span,
                "脚注、定义列表或元数据块",
                "解析器没有开启这些语法",
            )),
        }
    }

    fn on_end(&mut self, tag_end: TagEnd, range: Range<usize>) -> Result<(), DocError> {
        let span = span_of(&range);
        match tag_end {
            TagEnd::Paragraph => match self.pop() {
                Ctx::Paragraph { runs, images, other } => {
                    self.emit_paragraph(runs, images, other, span)?;
                }
                Ctx::ItemParagraph { runs } => match self.stack.last_mut() {
                    Some(Ctx::Item { runs: item, .. }) => item.extend(runs),
                    _ => unreachable!("列表项段落的外层不是列表项"),
                },
                other => unreachable!("段落结束事件对应的不是段落上下文：{other:?}"),
            },
            TagEnd::Heading(_) => match self.pop() {
                Ctx::Heading { level, text } => {
                    if text.trim().is_empty() {
                        // 编号后只剩一个光秃秃的编号，输出层无从补救；附件节里它还会冒充
                        // 节标题、骗过"附件节必须有 `#`"那条。
                        return Err(unsupported(
                            span,
                            "空标题",
                            "标题必须有文字；编号后只剩一个编号，附件节里它还会冒充节标题",
                        ));
                    }
                    self.blocks.push(Block::Heading {
                        level,
                        number: String::new(),
                        text,
                        span,
                    });
                }
                other => unreachable!("标题结束事件对应的不是标题上下文：{other:?}"),
            },
            TagEnd::List(_) => match self.pop() {
                Ctx::List { ordered, items } => self.blocks.push(Block::List {
                    ordered,
                    items,
                    span,
                }),
                other => unreachable!("列表结束事件对应的不是列表上下文：{other:?}"),
            },
            TagEnd::Item => match self.pop() {
                Ctx::Item { runs, .. } => match self.stack.last_mut() {
                    Some(Ctx::List { items, .. }) => items.push(runs),
                    _ => unreachable!("列表项的外层不是列表"),
                },
                other => unreachable!("列表项结束事件对应的不是列表项上下文：{other:?}"),
            },
            TagEnd::Table => match self.pop() {
                Ctx::Table { rows, .. } => self.blocks.push(Block::Table { rows, span }),
                other => unreachable!("表格结束事件对应的不是表格上下文：{other:?}"),
            },
            // 表头不用查：解析器要求表头单元格数与分隔行一致，不一致就根本不成表
            // （作者会看到一段文字，而不是少了一列的表）。只有表体行会被悄悄截断。
            TagEnd::TableHead => match self.pop() {
                Ctx::TableRow { cells } => match self.stack.last_mut() {
                    Some(Ctx::Table { rows, .. }) => rows.push(cells),
                    _ => unreachable!("表格行的外层不是表格"),
                },
                other => unreachable!("表格行结束事件对应的不是表格行上下文：{other:?}"),
            },
            TagEnd::TableRow => {
                self.check_row_width(&range)?;
                match self.pop() {
                    Ctx::TableRow { cells } => match self.stack.last_mut() {
                        Some(Ctx::Table { rows, .. }) => rows.push(cells),
                        _ => unreachable!("表格行的外层不是表格"),
                    },
                    other => unreachable!("表格行结束事件对应的不是表格行上下文：{other:?}"),
                }
            }
            TagEnd::TableCell => match self.pop() {
                Ctx::Cell { text } => match self.stack.last_mut() {
                    Some(Ctx::TableRow { cells }) => cells.push(text),
                    _ => unreachable!("单元格的外层不是表格行"),
                },
                other => unreachable!("单元格结束事件对应的不是单元格上下文：{other:?}"),
            },
            TagEnd::Image => match self.pop() {
                Ctx::Image => {}
                other => unreachable!("图片结束事件对应的不是图片上下文：{other:?}"),
            },
            TagEnd::Emphasis | TagEnd::Strong | TagEnd::Link => {
                self.styles.pop().expect("行内结束事件到达时样式栈已空");
            }
            // 这些构造在开始事件时已经报错，结束事件到不了这里。
            TagEnd::Strikethrough
            | TagEnd::Superscript
            | TagEnd::Subscript
            | TagEnd::BlockQuote(_)
            | TagEnd::CodeBlock
            | TagEnd::HtmlBlock
            | TagEnd::FootnoteDefinition
            | TagEnd::DefinitionList
            | TagEnd::DefinitionListTitle
            | TagEnd::DefinitionListDefinition
            | TagEnd::MetadataBlock(_) => {
                unreachable!("不支持的构造在开始事件时已经报错，结束事件不应到达：{tag_end:?}")
            }
        }
        Ok(())
    }

    /// 分节符：`---` 独占一行才分节，其余的 thematic break 都是手写分隔线。
    fn on_rule(&mut self, range: Range<usize>) -> Result<(), DocError> {
        let span = span_of(&range);
        if !self.stack.is_empty() {
            return Err(block_in_container(span));
        }
        if self.source[range].trim() != "---" {
            return Err(unsupported(
                span,
                "手写分隔线",
                "正文不使用手写分隔线；分节符是独占一行的 `---`（C-24）",
            ));
        }
        self.close_section(Some(span))?;
        self.kind = SectionKind::Attachment;
        self.break_span = Some(span);
        Ok(())
    }

    fn start_paragraph(&mut self, span: Span) -> Result<(), DocError> {
        let paragraphs = match self.stack.last_mut() {
            None => {
                self.stack.push(Ctx::Paragraph {
                    runs: Vec::new(),
                    images: Vec::new(),
                    other: false,
                });
                return Ok(());
            }
            Some(Ctx::Item { paragraphs, .. }) => {
                *paragraphs += 1;
                *paragraphs
            }
            Some(_) => return Err(block_in_container(span)),
        };
        if paragraphs > 1 {
            return Err(unsupported(
                span,
                "列表项里的多个段落",
                "一个列表项只放一段文字",
            ));
        }
        self.stack.push(Ctx::ItemParagraph { runs: Vec::new() });
        Ok(())
    }

    fn start_heading(&mut self, level: MdHeadingLevel, range: Range<usize>) -> Result<(), DocError> {
        let span = span_of(&range);
        if !self.stack.is_empty() {
            return Err(block_in_container(span));
        }
        // 事件里分不出 ATX 标题与 setext 标题，回源串看这一段开头是不是 `#`。
        let source = &self.source[range];
        if !source.trim_start().starts_with('#') {
            return Err(setext_error(source, span));
        }
        let level = match level {
            MdHeadingLevel::H1 => HeadingLevel::H1,
            MdHeadingLevel::H2 => HeadingLevel::H2,
            MdHeadingLevel::H3 => HeadingLevel::H3,
            MdHeadingLevel::H4 => HeadingLevel::H4,
            MdHeadingLevel::H5 | MdHeadingLevel::H6 => {
                return Err(unsupported(
                    span,
                    "五级或六级标题",
                    "公文正文只有四级标题（C-22）",
                ));
            }
        };
        self.stack.push(Ctx::Heading {
            level,
            text: String::new(),
        });
        Ok(())
    }

    fn start_list(&mut self, ordered: bool, span: Span) -> Result<(), DocError> {
        if !self.stack.is_empty() {
            return Err(match self.stack.last() {
                Some(Ctx::Item { .. }) | Some(Ctx::ItemParagraph { .. }) => unsupported(
                    span,
                    "嵌套列表",
                    "列表只支持单层，嵌套的项改成平级的几条（C-75）",
                ),
                _ => block_in_container(span),
            });
        }
        self.stack.push(Ctx::List {
            ordered,
            items: Vec::new(),
        });
        Ok(())
    }

    fn start_item(&mut self, span: Span) -> Result<(), DocError> {
        if !matches!(self.stack.last(), Some(Ctx::List { .. })) {
            return Err(block_in_container(span));
        }
        self.stack.push(Ctx::Item {
            runs: Vec::new(),
            paragraphs: 0,
        });
        Ok(())
    }

    fn start_table(&mut self, columns: usize, span: Span) -> Result<(), DocError> {
        if !self.stack.is_empty() {
            return Err(block_in_container(span));
        }
        self.stack.push(Ctx::Table {
            rows: Vec::new(),
            columns,
        });
        Ok(())
    }

    /// 行里单元格比表头多 → 报错。
    ///
    /// `pulldown-cmark` 按表头列数切行，多出来的单元格它自己就丢了，事件流里看不到。
    /// 所以回源文本数一遍未转义的 `|`，数出来比列数多就说明这一行有内容会被悄悄丢掉。
    fn check_row_width(&self, range: &Range<usize>) -> Result<(), DocError> {
        let Some(columns) = self.stack.iter().rev().find_map(|ctx| match ctx {
            Ctx::Table { columns, .. } => Some(*columns),
            _ => None,
        }) else {
            unreachable!("表格行的外层不是表格");
        };
        let cells = count_row_cells(&self.source[range.clone()]);
        if cells > columns {
            return Err(DocError::TooManyCells {
                span: span_of(range),
                cells,
                columns,
            });
        }
        Ok(())
    }

    fn start_table_row(&mut self, span: Span) -> Result<(), DocError> {
        if !matches!(self.stack.last(), Some(Ctx::Table { .. })) {
            return Err(block_in_container(span));
        }
        self.stack.push(Ctx::TableRow { cells: Vec::new() });
        Ok(())
    }

    fn start_cell(&mut self, span: Span) -> Result<(), DocError> {
        if !matches!(self.stack.last(), Some(Ctx::TableRow { .. })) {
            return Err(block_in_container(span));
        }
        self.stack.push(Ctx::Cell {
            text: String::new(),
        });
        Ok(())
    }

    fn start_inline(&mut self, style: Style, span: Span) -> Result<(), DocError> {
        match self.stack.last_mut() {
            Some(Ctx::Heading { .. }) => {
                return Err(unsupported(
                    span,
                    "标题里的行内格式",
                    "公文标题不加粗，标题只放纯文本（C-75）",
                ));
            }
            Some(Ctx::Cell { .. }) => {
                return Err(unsupported(
                    span,
                    "表格单元格里的行内格式",
                    "单元格只放纯文本（C-75）",
                ));
            }
            Some(Ctx::Paragraph { other, .. }) => *other = true,
            Some(Ctx::Item { .. }) | Some(Ctx::ItemParagraph { .. }) | Some(Ctx::Image) => {}
            _ => unreachable!("行内标签出现在没有行内宿主的上下文里"),
        }
        self.styles.push(style);
        Ok(())
    }

    fn start_image(&mut self, src: String, span: Span) -> Result<(), DocError> {
        match self.stack.last_mut() {
            Some(Ctx::Paragraph { images, .. }) => images.push(src),
            Some(Ctx::Item { .. }) | Some(Ctx::ItemParagraph { .. }) => {
                return Err(unsupported(
                    span,
                    "列表项里的图片",
                    "图片要独占一段，不能放进列表项",
                ));
            }
            Some(Ctx::Heading { .. }) => {
                return Err(unsupported(span, "标题里的图片", "标题只放纯文本"));
            }
            Some(Ctx::Cell { .. }) => {
                return Err(unsupported(span, "表格单元格里的图片", "单元格只放纯文本"));
            }
            Some(Ctx::Image) => {
                return Err(unsupported(
                    span,
                    "图片说明里的嵌套图片",
                    "图片必须独占一段，不能嵌套在另一张图片的说明文字里",
                ));
            }
            _ => unreachable!("图片出现在没有行内宿主的上下文里"),
        }
        self.stack.push(Ctx::Image);
        Ok(())
    }

    /// 段内软换行与硬换行保留为 `\n`，不丢信息，下游决定怎么落。
    fn push_break(&mut self, span: Span) -> Result<(), DocError> {
        match self.stack.last() {
            Some(Ctx::Heading { .. }) => {
                return Err(unsupported(span, "标题里的换行", "标题只能是单行纯文本"));
            }
            Some(Ctx::Cell { .. }) => {
                return Err(unsupported(
                    span,
                    "表格单元格里的换行",
                    "单元格只能是单行纯文本",
                ));
            }
            Some(Ctx::Image) => return Ok(()),
            Some(Ctx::Paragraph { .. }) | Some(Ctx::Item { .. }) | Some(Ctx::ItemParagraph { .. }) => {}
            _ => unreachable!("换行出现在没有行内宿主的上下文里"),
        }
        if let Some(Ctx::Paragraph { other, .. }) = self.stack.last_mut() {
            *other = true;
        }
        self.push_text("\n");
        Ok(())
    }

    fn push_text(&mut self, text: &str) {
        let style = self.style();
        match self.stack.last_mut() {
            Some(Ctx::Heading { text: buffer, .. }) | Some(Ctx::Cell { text: buffer }) => {
                buffer.push_str(text);
            }
            Some(Ctx::Paragraph { runs, other, .. }) => {
                *other = true;
                push_run(runs, &style, text);
            }
            Some(Ctx::Item { runs, .. }) | Some(Ctx::ItemParagraph { runs }) => {
                push_run(runs, &style, text);
            }
            // alt 文本丢弃：契约的 `Block::Image` 只有 `src`。
            Some(Ctx::Image) => {}
            _ => unreachable!("行内文本出现在没有行内宿主的上下文里"),
        }
    }

    fn emit_paragraph(
        &mut self,
        runs: Vec<Run>,
        images: Vec<String>,
        other: bool,
        span: Span,
    ) -> Result<(), DocError> {
        // 只有"有图片"的段落才谈独占：没有图片的段落不管有多少文字都是普通段落。
        if !images.is_empty() && (other || images.len() > 1) {
            return Err(unsupported(
                span,
                "图片没有独占一段",
                "图片要独占一段：同一段里不能再有文字、行内格式或其他图片",
            ));
        }
        match images.into_iter().next() {
            Some(src) => self.blocks.push(Block::Image { src, span }),
            None => self.blocks.push(Block::Paragraph { runs, span }),
        }
        Ok(())
    }

    /// 收尾当前节：空节报错；附件节没有 `#` 标题也报错——没有标题就无从编号成"附件N"。
    fn close_section(&mut self, span: Option<Span>) -> Result<(), DocError> {
        if self.blocks.is_empty() {
            return Err(DocError::EmptySection {
                span,
                index: self.sections.len(),
            });
        }
        if self.kind == SectionKind::Attachment
            && !self.blocks.iter().any(|block| {
                matches!(
                    block,
                    Block::Heading {
                        level: HeadingLevel::H1,
                        ..
                    }
                )
            })
        {
            return Err(DocError::AttachmentWithoutTitle {
                span: self
                    .break_span
                    .expect("附件节一定由分节符开启，分节符的位置一定记着"),
            });
        }
        self.sections.push(Section {
            kind: self.kind,
            blocks: std::mem::take(&mut self.blocks),
        });
        Ok(())
    }

    fn finish(mut self) -> Result<Document, DocError> {
        self.close_section(None)?;
        Ok(Document {
            sections: self.sections,
        })
    }

    /// 弹出栈顶上下文。栈空说明事件流与状态机脱节——内部不变量被破坏，按
    /// 开发与解耦原则 §3.2 直接 panic，不靠运行时防御掩盖。
    fn pop(&mut self) -> Ctx {
        self.stack.pop().expect("事件流给出了结束事件，但上下文栈已空")
    }

    fn style(&self) -> InlineStyle {
        let mut style = InlineStyle::default();
        for item in &self.styles {
            match item {
                Style::Bold => style.bold = true,
                Style::Italic => style.italic = true,
                Style::Link(url) => style.link = Some(url.clone()),
            }
        }
        style
    }
}

fn span_of(range: &Range<usize>) -> Span {
    Span {
        start: range.start,
        end: range.end,
    }
}

fn unsupported(span: Span, what: &'static str, hint: &'static str) -> DocError {
    DocError::Unsupported { span, what, hint }
}

/// 块级构造出现在列表项里。别的容器（标题、单元格）装不下块级构造，事件流里不会有。
fn block_in_container(span: Span) -> DocError {
    unsupported(
        span,
        "列表项里的块级构造",
        "列表项里只放行内内容（文字、加粗、斜体、链接）",
    )
}

/// 往片段序列里追加文本：相邻且样式相同的片段合并成一个。
///
/// `pulldown-cmark` 会因转义把一段文字拆成多个 `Text` 事件（`a\*b` 给两个事件），
/// 不合并下游会拿到碎片。空文本不产出片段。
fn push_run(runs: &mut Vec<Run>, style: &InlineStyle, text: &str) {
    if text.is_empty() {
        return;
    }
    if let Some(last) = runs.last_mut() {
        if last.bold == style.bold && last.italic == style.italic && last.link == style.link {
            last.text.push_str(text);
            return;
        }
    }
    runs.push(Run {
        text: text.to_string(),
        bold: style.bold,
        italic: style.italic,
        link: style.link.clone(),
    });
}

/// 按源文本数一行的单元格个数，切分规则与 `pulldown-cmark` 一致。
///
/// 两条规则：**紧跟在反斜杠后面的 `|` 不算分隔**（解析器只看前一个字节是不是反斜杠，
/// 不数反斜杠的个数——`\\|` 在它那里同样是转义）；行首与行尾的 `|` 只是行的定界、
/// 不算分隔。其余每个 `|` 分出一个单元格，链接目标与代码段里的 `|` 也算分隔
/// （解析器不看上下文）。
///
/// 解析器按表头列数切行、多出来的单元格它自己丢掉，这个函数就是用来发现"这一行会
/// 被丢掉东西"的。`the_cell_counter_agrees_with_the_parser_on_tricky_rows` 用一批
/// 刁钻的行把它和解析器的实际切分对了一遍。
fn count_row_cells(row: &str) -> usize {
    let trimmed = row.trim();
    let bytes = trimmed.as_bytes();
    let mut separators: Vec<usize> = Vec::new();
    for (index, &byte) in bytes.iter().enumerate() {
        if byte != b'|' {
            continue;
        }
        if index > 0 && bytes[index - 1] == b'\\' {
            continue;
        }
        separators.push(index);
    }
    let leading = separators.first() == Some(&0);
    let trailing = trimmed
        .len()
        .checked_sub(1)
        .is_some_and(|last| separators.last() == Some(&last));
    separators.len() + 1 - usize::from(leading) - usize::from(trailing)
}

/// setext 标题：事件里与 ATX 标题长得一样，回源串才分得开。
///
/// 下划线是 `---` 的那种最要紧——它是"分节符前缺空行"被 setext 抢走造成的，
/// 提示要直接说出怎么改。
fn setext_error(source: &str, span: Span) -> DocError {
    let marker = source
        .lines()
        .rev()
        .find(|line| !line.trim().is_empty())
        .unwrap_or_default()
        .trim();
    if !marker.is_empty() && marker.chars().all(|ch| ch == '-') {
        unsupported(
            span,
            "紧跟段落文字的 `---`（被当成了 setext 二级标题）",
            "分节符前需要空行",
        )
    } else {
        unsupported(
            span,
            "setext 标题（`===`）",
            "标题用 `#` ~ `####`，不要用下划线式标题",
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    /// 仓库里的样例正文（解析 / 校验用的完整版：含表格、图片、列表、附件节）。
    ///
    /// 统一成 LF：仓库开了 `core.autocrlf=true`，Windows 上全新检出会把 `.md` 转成 CRLF，
    /// 而下面的跨度断言写的是 `\n`；不归一化的话，干净克隆里这条测试会红。
    fn sample() -> String {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../samples/notice-full.md");
        std::fs::read_to_string(&path)
            .unwrap_or_else(|err| panic!("读不到样例 {}：{err}", path.display()))
            .replace("\r\n", "\n")
    }

    fn parse_ok(markdown: &str) -> Document {
        parse(markdown).unwrap_or_else(|err| panic!("{markdown:?} 应能解析，却报错：{err}"))
    }

    fn error(markdown: &str) -> DocError {
        parse(markdown).expect_err("这份正文应当报错")
    }

    /// 报错必须是不支持的构造，返回（是什么，怎么改）。
    fn unsupported_what(markdown: &str) -> (&'static str, &'static str) {
        match error(markdown) {
            DocError::Unsupported { what, hint, .. } => (what, hint),
            other => panic!("{markdown:?} 应报不支持的构造，却报：{other}"),
        }
    }

    /// 只有正文节时的块序列。
    fn body(markdown: &str) -> Vec<Block> {
        let doc = parse_ok(markdown);
        assert_eq!(doc.sections.len(), 1, "{markdown:?} 不该有附件节");
        doc.sections.into_iter().next().expect("刚确认有一节").blocks
    }

    fn paragraph_runs(blocks: &[Block], index: usize) -> &[Run] {
        match &blocks[index] {
            Block::Paragraph { runs, .. } => runs,
            other => panic!("第 {index} 个块不是段落：{other:?}"),
        }
    }

    fn block_span(block: &Block) -> Span {
        match block {
            Block::Heading { span, .. }
            | Block::Paragraph { span, .. }
            | Block::List { span, .. }
            | Block::Table { span, .. }
            | Block::Image { span, .. } => *span,
        }
    }

    fn plain(text: &str) -> Run {
        Run {
            text: text.to_string(),
            bold: false,
            italic: false,
            link: None,
        }
    }

    #[test]
    fn sample_parses_into_a_body_and_one_attachment() {
        let doc = parse_ok(&sample());
        assert_eq!(doc.sections.len(), 2, "样例应有一个正文节和一个附件节");
        assert_eq!(doc.sections[0].kind, SectionKind::Body);
        assert_eq!(doc.sections[1].kind, SectionKind::Attachment);
    }

    #[test]
    fn sample_headings_are_four_levels_and_carry_no_number_yet() {
        let doc = parse_ok(&sample());
        let headings: Vec<(HeadingLevel, &str, &str)> = doc.sections[0]
            .blocks
            .iter()
            .filter_map(|block| match block {
                Block::Heading {
                    level,
                    number,
                    text,
                    ..
                } => Some((*level, number.as_str(), text.as_str())),
                _ => None,
            })
            .collect();
        assert_eq!(
            headings,
            vec![
                (HeadingLevel::H1, "", "总体要求"),
                (HeadingLevel::H2, "", "提高思想认识"),
                (HeadingLevel::H3, "", "强化组织领导"),
                (HeadingLevel::H4, "", "严格审核把关"),
            ]
        );
    }

    #[test]
    fn sample_lists_table_and_image_are_kept() {
        let doc = parse_ok(&sample());
        let blocks = &doc.sections[0].blocks;

        let lists: Vec<(bool, usize)> = blocks
            .iter()
            .filter_map(|block| match block {
                Block::List { ordered, items, .. } => Some((*ordered, items.len())),
                _ => None,
            })
            .collect();
        assert_eq!(lists, vec![(false, 3), (true, 2)]);

        let tables: Vec<&Vec<Vec<String>>> = blocks
            .iter()
            .filter_map(|block| match block {
                Block::Table { rows, .. } => Some(rows),
                _ => None,
            })
            .collect();
        assert_eq!(tables.len(), 1, "样例应有一张表");
        assert_eq!(tables[0].len(), 3, "一行表头两行表体");
        assert_eq!(tables[0][0], vec!["序号", "事项", "责任单位"]);

        let images: Vec<&str> = blocks
            .iter()
            .filter_map(|block| match block {
                Block::Image { src, .. } => Some(src.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(images, vec!["资源/图1.png"]);
    }

    #[test]
    fn attachment_title_is_the_first_level_one_heading_of_its_section() {
        let doc = parse_ok(&sample());
        let first = &doc.sections[1].blocks[0];
        assert!(
            matches!(
                first,
                Block::Heading { level: HeadingLevel::H1, number, text, .. }
                    if number.is_empty() && text == "年度工作总结提纲"
            ),
            "{first:?}"
        );
    }

    #[test]
    fn a_level_one_heading_in_the_body_is_an_ordinary_heading() {
        // 正文节之前没有分节符，它的 `#` 不是节标题（C-26：公文标题取自属性）。
        let blocks = body("# 一级标题\n\n正文\n");
        assert!(
            matches!(&blocks[0], Block::Heading { level: HeadingLevel::H1, text, .. } if text == "一级标题"),
            "{:?}",
            blocks[0]
        );
    }

    #[test]
    fn spans_cover_the_whole_block_and_land_on_character_boundaries() {
        let source = sample();
        let doc = parse_ok(&source);
        for section in &doc.sections {
            for block in &section.blocks {
                let span = block_span(block);
                assert!(span.start < span.end, "跨度不该是空的：{block:?}");
                assert!(
                    source.is_char_boundary(span.start) && source.is_char_boundary(span.end),
                    "跨度没落在字符边界上：{span:?}"
                );
            }
        }

        // 标题的跨度含 `#`，也含块尾换行（pulldown-cmark 的块级 range 就是这样）。
        let heading = block_span(&doc.sections[0].blocks[0]);
        assert_eq!(&source[heading.start..heading.end], "# 总体要求\n");

        // 图片块的跨度取它所在的那一段。
        let image = doc.sections[0]
            .blocks
            .iter()
            .find(|block| matches!(block, Block::Image { .. }))
            .map(block_span)
            .expect("样例里有图片");
        assert_eq!(
            &source[image.start..image.end],
            "![年度工作总结流程图](资源/图1.png)\n"
        );
    }

    #[test]
    fn a_section_break_splits_and_marks_the_attachment() {
        let doc = parse_ok("正文\n\n---\n\n# 附件标题\n\n附件正文\n");
        assert_eq!(doc.sections.len(), 2);
        assert_eq!(doc.sections[0].kind, SectionKind::Body);
        assert_eq!(doc.sections[1].kind, SectionKind::Attachment);
        assert_eq!(doc.sections[1].blocks.len(), 2);
    }

    #[test]
    fn an_attachment_without_a_title_is_rejected() {
        let err = error("正文\n\n---\n\n附件正文没有标题\n");
        assert!(matches!(err, DocError::AttachmentWithoutTitle { .. }), "{err}");
    }

    #[test]
    fn empty_sections_are_rejected() {
        for source in [
            "",
            "---\n\n正文\n",
            "正文\n\n---\n\n---\n\n# 附件\n",
            "正文\n\n---\n",
        ] {
            let err = error(source);
            assert!(
                matches!(err, DocError::EmptySection { .. }),
                "{source:?} → {err}"
            );
        }
    }

    #[test]
    fn a_break_right_after_a_paragraph_is_rejected_with_the_blank_line_hint() {
        // pulldown-cmark 在段落上下文里先试 setext 标题，`---` 会被抢走（C-24）。
        let (what, hint) = unsupported_what("段落文字\n---\n\n下一节\n");
        assert!(what.contains("setext"), "{what}");
        assert!(hint.contains("分节符前需要空行"), "{hint}");
    }

    #[test]
    fn a_setext_equals_heading_is_rejected() {
        let (what, _) = unsupported_what("段落文字\n===\n");
        assert!(what.contains("setext"), "{what}");
    }

    #[test]
    fn hand_written_rules_are_rejected() {
        for source in ["***\n", "___\n", "----\n", "- - -\n"] {
            let (what, _) = unsupported_what(source);
            assert!(what.contains("分隔线"), "{source:?} → {what}");
        }
    }

    #[test]
    fn unsupported_constructs_are_rejected() {
        let cases = [
            ("`行内代码`\n", "行内代码"),
            ("```\n代码块\n```\n", "代码块"),
            ("> 引用\n", "引用块"),
            ("<div>块</div>\n", "HTML 块"),
            ("正文 <br> 继续\n", "HTML"),
            ("- 外层\n  - 内层\n", "嵌套列表"),
            ("##### 五级\n", "五级或六级标题"),
            ("###### 六级\n", "五级或六级标题"),
        ];
        for (source, expected) in cases {
            let (what, _) = unsupported_what(source);
            assert_eq!(what, expected, "{source:?}");
        }
    }

    #[test]
    fn inline_format_in_a_heading_is_rejected() {
        let (what, _) = unsupported_what("# 标题 **加粗**\n");
        assert_eq!(what, "标题里的行内格式");
    }

    #[test]
    fn inline_format_in_a_table_cell_is_rejected() {
        let (what, _) = unsupported_what("| a |\n|---|\n| **粗** |\n");
        assert_eq!(what, "表格单元格里的行内格式");
    }

    #[test]
    fn block_constructs_inside_a_list_item_are_rejected() {
        for source in [
            "- 第一段\n\n  第二段\n",
            "- 项\n\n  # 标题\n",
            "- 项\n\n  | a |\n  |---|\n  | 1 |\n",
            "- 项一\n\n  ---\n\n- 项二\n",
        ] {
            let (what, _) = unsupported_what(source);
            assert!(what.contains("列表项"), "{source:?} → {what}");
        }
    }

    #[test]
    fn an_image_must_own_its_paragraph() {
        for source in [
            "文字 ![图](资源/图1.png) 文字\n",
            "![甲](资源/甲.png)![乙](资源/乙.png)\n",
            "[![图](资源/图1.png)](https://example.com)\n",
        ] {
            let (what, _) = unsupported_what(source);
            assert_eq!(what, "图片没有独占一段", "{source:?}");
        }
    }

    #[test]
    fn an_image_inside_a_list_item_is_rejected() {
        let (what, _) = unsupported_what("- 项 ![图](资源/图1.png)\n");
        assert_eq!(what, "列表项里的图片");
    }

    #[test]
    fn an_image_alone_in_a_paragraph_becomes_an_image_block() {
        let blocks = body("![图](资源/图1.png)\n");
        assert!(
            matches!(&blocks[0], Block::Image { src, .. } if src == "资源/图1.png"),
            "{:?}",
            blocks[0]
        );
    }

    #[test]
    fn runs_carry_bold_italic_and_link() {
        let blocks = body("文字 **粗** *斜* [链接](https://example.com) 结尾\n");
        assert_eq!(
            paragraph_runs(&blocks, 0),
            vec![
                plain("文字 "),
                Run {
                    text: "粗".to_string(),
                    bold: true,
                    italic: false,
                    link: None,
                },
                plain(" "),
                Run {
                    text: "斜".to_string(),
                    bold: false,
                    italic: true,
                    link: None,
                },
                plain(" "),
                Run {
                    text: "链接".to_string(),
                    bold: false,
                    italic: false,
                    link: Some("https://example.com".to_string()),
                },
                plain(" 结尾"),
            ]
        );
    }

    #[test]
    fn adjacent_text_with_the_same_style_is_merged_into_one_run() {
        // `a\*b` 会被拆成两个 Text 事件（反斜杠那一段不产生事件），不合并下游会拿到碎片。
        let blocks = body("a\\*b 与 **粗** 紧跟\n");
        let runs = paragraph_runs(&blocks, 0);
        assert_eq!(runs.len(), 3, "{runs:?}");
        assert_eq!(runs[0], plain("a*b 与 "));
        assert_eq!(
            runs[1],
            Run {
                text: "粗".to_string(),
                bold: true,
                italic: false,
                link: None,
            }
        );
        assert_eq!(runs[2], plain(" 紧跟"));
    }

    #[test]
    fn soft_and_hard_breaks_are_kept_as_newlines() {
        let blocks = body("第一行\n第二行  \n第三行\n");
        assert_eq!(
            paragraph_runs(&blocks, 0),
            vec![plain("第一行\n第二行\n第三行")]
        );
    }

    #[test]
    fn an_ordered_list_drops_its_start_number() {
        let blocks = body("3. 甲\n4. 乙\n");
        assert!(
            matches!(&blocks[0], Block::List { ordered: true, items, .. } if items.len() == 2),
            "{:?}",
            blocks[0]
        );
    }

    #[test]
    fn table_rows_are_padded_to_the_header_width() {
        let blocks = body("| a | b |\n|---|---|\n| 1 |\n");
        match &blocks[0] {
            Block::Table { rows, .. } => {
                assert_eq!(rows.len(), 2);
                assert_eq!(rows[0], vec!["a", "b"]);
                assert_eq!(rows[1], vec!["1", ""]);
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_row_with_more_cells_than_the_header_is_rejected() {
        // 解析器会把多出来的单元格悄悄丢掉，导出后作者不会知道少了内容。
        let source = "| a | b |\n|---|---|\n| 1 | 2 | 3 |\n";
        match error(source) {
            DocError::TooManyCells {
                cells,
                columns,
                span,
            } => {
                assert_eq!((cells, columns), (3, 2), "三个单元格对两列");
                assert_eq!(&source[span.start..span.end], "| 1 | 2 | 3 |\n");
            }
            other => panic!("{other}"),
        }
    }

    #[test]
    fn a_header_whose_width_differs_from_the_delimiter_is_not_a_table() {
        // 表头不用查宽度：解析器要求表头与分隔行列数一致，不一致就根本不成表——
        // 作者看到的是一段文字，不是少了一列的表。
        let blocks = body("| a | b | c |\n|---|---|\n| 1 | 2 |\n");
        assert!(
            matches!(&blocks[0], Block::Paragraph { .. }),
            "{:?}",
            blocks[0]
        );
    }

    #[test]
    fn the_cell_counter_agrees_with_the_parser_on_tricky_rows() {
        // 数单元格是为了发现"多出来的会被丢掉"，数错就会误拦正常表格。
        // 每行配一个列数与期望相同的表头：两边对不上（补空或截断）这个用例就红。
        let cases: &[(&str, &[&str])] = &[
            ("| a | b |", &["a", "b"]),
            ("a | b", &["a", "b"]),
            ("| a | b", &["a", "b"]),
            ("a | b |", &["a", "b"]),
            ("|a|", &["a"]),
            ("| a | b ||", &["a", "b", ""]),
            ("| a |  |", &["a", ""]),
            ("|  | a |", &["", "a"]),
            // 紧跟反斜杠的竖线不算分隔——解析器只看前一个字节，不数反斜杠个数。
            (r"| a \| b |", &["a | b"]),
            (r"| a \\| b |", &["a | b"]),
            // 链接目标里的竖线照样分单元格：解析器不看上下文。
            ("| [x](a|b) |", &["[x](a", "b)"]),
        ];
        for &(row, expected) in cases {
            assert_eq!(count_row_cells(row), expected.len(), "数错了：{row:?}");
            let header = format!(
                "|{}|\n|{}|\n",
                vec![" h "; expected.len()].join("|"),
                vec!["---"; expected.len()].join("|")
            );
            let blocks = body(&format!("{header}{row}\n"));
            match &blocks[0] {
                Block::Table { rows, .. } => assert_eq!(rows[1], *expected, "{row:?}"),
                other => panic!("{row:?} → {other:?}"),
            }
        }
    }

    #[test]
    fn an_empty_list_item_stays_as_an_empty_item() {
        let blocks = body("- \n- 有内容\n");
        match &blocks[0] {
            Block::List { items, .. } => {
                assert_eq!(items.len(), 2);
                assert!(items[0].is_empty());
                assert_eq!(items[1], vec![plain("有内容")]);
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn syntax_needing_disabled_options_stays_literal() {
        let blocks = body("~~删除~~ 与 [^1] 与 $x$ 与 [[wiki]]\n");
        assert_eq!(
            paragraph_runs(&blocks, 0),
            vec![plain("~~删除~~ 与 [^1] 与 $x$ 与 [[wiki]]")]
        );
    }

    #[test]
    fn disabled_task_list_syntax_stays_literal_inside_a_list_item() {
        let blocks = body("- [ ] 待办事项\n");
        match &blocks[0] {
            Block::List { items, .. } => {
                assert_eq!(items[0], vec![plain("[ ] 待办事项")]);
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn heading_attributes_stay_literal_in_the_heading_text() {
        // `ENABLE_HEADING_ATTRIBUTES` 没开，`{#id}` 就是标题文本的一部分。
        let blocks = body("# 标题 {#id .cls}\n");
        assert!(
            matches!(&blocks[0], Block::Heading { text, .. } if text == "标题 {#id .cls}"),
            "{:?}",
            blocks[0]
        );
    }

    #[test]
    fn seven_hashes_stay_literal_text() {
        let blocks = body("####### 七级\n");
        assert_eq!(paragraph_runs(&blocks, 0), vec![plain("####### 七级")]);
    }

    #[test]
    fn the_cell_counter_handles_crlf_rows() {
        // 行尾的 `\r\n` 不算内容：数出来的单元格数不能因为它多一个。
        assert_eq!(count_row_cells("| a | b |\r\n"), 2);
        assert_eq!(count_row_cells("| a \\| b |\r\n"), 1);
    }

    #[test]
    fn an_empty_heading_is_rejected() {
        for source in ["#\n\n正文\n", "#   \n\n正文\n", "## \n"] {
            let (what, _) = unsupported_what(source);
            assert_eq!(what, "空标题", "{source:?}");
        }
    }

    #[test]
    fn parsing_stops_at_the_first_problem() {
        let source = "`行内代码`\n\n> 引用\n";
        match error(source) {
            DocError::Unsupported { span, what, .. } => {
                assert_eq!(what, "行内代码");
                assert_eq!(&source[span.start..span.end], "`行内代码`");
            }
            other => panic!("{other}"),
        }
    }

    #[test]
    fn a_leading_byte_order_mark_is_rejected() {
        // 不拦的话第一个标题会被静默吃成一个带隐形字符的段落。
        match error("\u{FEFF}# 标题\n\n正文\n") {
            DocError::Unsupported { span, what, .. } => {
                assert_eq!(what, "文件开头的 BOM");
                assert_eq!((span.start, span.end), (0, 3), "BOM 占三个字节");
            }
            other => panic!("{other}"),
        }
    }

    #[test]
    fn crlf_line_endings_parse_like_lf() {
        // Windows 上的文件多半是 CRLF：标题文本里不能混进 `\r`，分节符也要认。
        let doc = parse_ok("# 标题\r\n\r\n正文第一行\r\n正文第二行\r\n\r\n---\r\n\r\n# 附件\r\n\r\n附件正文\r\n");
        assert_eq!(doc.sections.len(), 2);
        assert!(
            matches!(&doc.sections[0].blocks[0], Block::Heading { text, .. } if text == "标题"),
            "{:?}",
            doc.sections[0].blocks[0]
        );
        assert_eq!(
            paragraph_runs(&doc.sections[0].blocks, 1),
            vec![plain("正文第一行\n正文第二行")]
        );
        assert!(
            matches!(&doc.sections[1].blocks[0], Block::Heading { text, .. } if text == "附件"),
            "{:?}",
            doc.sections[1].blocks[0]
        );
    }

    #[test]
    fn a_break_after_a_heading_list_or_table_still_splits_the_section() {
        // setext 只抢"段落后面"的下划线；标题、列表、表格后面的 `---` 仍是分节符。
        for source in [
            "# 标题\n---\n\n# 附件\n",
            "- 项一\n- 项二\n\n---\n\n# 附件\n",
            "| a |\n|---|\n| 1 |\n\n---\n\n# 附件\n",
        ] {
            let doc = parse_ok(source);
            assert_eq!(doc.sections.len(), 2, "{source:?}");
            assert_eq!(doc.sections[1].kind, SectionKind::Attachment, "{source:?}");
        }
    }

    #[test]
    fn nested_emphasis_and_a_link_inside_strong_land_on_one_run() {
        let blocks = body("***粗斜*** 与 **[链接](https://example.com)**\n");
        assert_eq!(
            paragraph_runs(&blocks, 0),
            vec![
                Run {
                    text: "粗斜".to_string(),
                    bold: true,
                    italic: true,
                    link: None,
                },
                plain(" 与 "),
                Run {
                    text: "链接".to_string(),
                    bold: true,
                    italic: false,
                    link: Some("https://example.com".to_string()),
                },
            ]
        );
    }

    #[test]
    fn table_alignment_markers_are_dropped() {
        let blocks = body("| a | b |\n|:---|---:|\n| 1 | 2 |\n");
        match &blocks[0] {
            Block::Table { rows, .. } => {
                assert_eq!(rows.len(), 2);
                assert_eq!(rows[0], vec!["a", "b"]);
                assert_eq!(rows[1], vec!["1", "2"]);
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn an_attachment_title_may_come_after_other_blocks() {
        // C-25 说的是"分节符之后的 `#`"，没要求它是该节的第一个块。
        let doc = parse_ok("正文\n\n---\n\n说明性文字\n\n# 附件标题\n\n附件正文\n");
        assert_eq!(doc.sections.len(), 2);
        assert!(
            matches!(
                &doc.sections[1].blocks[1],
                Block::Heading { level: HeadingLevel::H1, text, .. } if text == "附件标题"
            ),
            "{:?}",
            doc.sections[1].blocks[1]
        );
    }

    #[test]
    fn nested_image_inside_image_alt_is_rejected_without_panic() {
        let err = parse("![![内层](资源/b.png)](资源/a.png)\n").unwrap_err();
        assert!(err.to_string().contains("嵌套图片"), "{err}");
    }
}
