//! 校验（唯一一次，C-57）：**一次报全**，任何 error 级诊断都阻止导出（C-36）。
//!
//! 规格出处：`docs/长期/核心管线.md` §4.3（逐项的级别、位置与判定）与 §5.6（诊断）；
//! 约束见 `docs/长期/需求与约束总册.md` C-19 ~ C-21、C-35、C-36、C-57、C-62。
//!
//! **与解析期的分工**：解析期（[`crate::parse`]）拦的是"表示不成 `Document`"的结构性
//! 问题，一次报一个；这里管"结构完整但内容有错"，能一次报全。解析期已经拦下的
//! （空标题、空节、附件节缺 `#`、表格行多于表头、图片不独占一段、BOM、不支持的构造、
//! 属性 TOML 错误）不在这里重复。

use std::path::{Component, Path};

use dnx_core::{
    Block, Diagnostic, Document, FontRole, HeadingLevel, Level, Meta, OutputCaps, Run, SectionKind,
    Span, Spec,
};
use dnx_font::{FontConfig, FontSet, is_installed};

use crate::number::{level_index, number};

/// 按配置加载字体；每个坏掉的文件一条诊断（消息带路径）。
///
/// 失败时没有 `FontSet`——缺字判定要五个角色齐全才有意义，少一个角色就没法判断
/// "这个字有没有字体能出"。调用方把 `None` 传给 [`validate`]，其余校验照常进行。
pub fn load_fonts(config: &FontConfig) -> Result<FontSet, Vec<Diagnostic>> {
    FontSet::load(config).map_err(|errors| {
        errors
            .into_iter()
            .map(|err| error(None, format!("字体加载失败：{err}")))
            .collect()
    })
}

/// 校验（唯一一次，C-57）。
///
/// `spec` 是当前生效的版式参数（内置默认或选中的导出模板转换结果），用来确定页码格式等
/// 渲染文本。`fonts` 传 `None` 表示字体没加载成功（失败已由 [`load_fonts`] 报过），此时跳过
/// **缺字**与**已安装检测**这两项依赖字体的检查，其余项照常报全；若模板覆盖了字体，调用方应先
/// 通过 `FontSet::with_family_overrides(&families)` 拿到有效字体集再传入，使模板字体同样
/// 走 C-20 缺字校验。
///
/// `doc_dir` 是公文目录：图片 `src` 相对它解析（C-59）。`caps` 声明输出后端支持哪些
/// 块——`dnx-doc` 不知道 `dnx-docx` 支持什么，由调用方告诉它。
///
/// 诊断按 span 起点升序、属性与页码类（`span: None`）排最后、同一 span 内 Error 先于
/// Warning；同一块的同类诊断合并成一条（缺字把字符列在一条消息里）。
pub fn validate(
    document: &Document,
    meta: &Meta,
    spec: &Spec,
    fonts: Option<&FontSet>,
    doc_dir: &Path,
    caps: OutputCaps,
) -> Vec<Diagnostic> {
    let mut out = Vec::new();
    let roles = Roles::from_spec(spec);

    // 编号字符串也参与缺字检查（引擎生成的字也要能显示）。克隆一份跑真实的编号逻辑，
    // 不在这里另写一份计数规则——两处各写一份，迟早对不上。
    let mut numbered = document.clone();
    number(&mut numbered);

    for (section, numbered_section) in document.sections.iter().zip(&numbered.sections) {
        let mut previous: Option<HeadingLevel> = None;
        let mut first_heading = true;
        let mut attachment_title_pending = section.kind == SectionKind::Attachment;

        for (block, numbered_block) in section.blocks.iter().zip(&numbered_section.blocks) {
            match block {
                Block::Heading {
                    level,
                    text,
                    span,
                    ..
                } => {
                    check_heading_level(*level, first_heading, previous, *span, &mut out);
                    first_heading = false;
                    previous = Some(*level);

                    if let Some(prefix) = handwritten_number(text) {
                        out.push(error(
                            Some(*span),
                            format!("标题写了编号「{prefix}」：引擎会自动编号，会变成双重编号"),
                        ));
                    }

                    let is_attachment_title =
                        attachment_title_pending && *level == HeadingLevel::H1;
                    if is_attachment_title {
                        attachment_title_pending = false;
                    }

                    if let Some(fonts) = fonts {
                        if is_attachment_title {
                            // 附件节标题按两段输出（公文版式规范 §9）：
                            // 首段 `附件N` 用 heading1（黑体），次段标题文字用 title（小标宋）。
                            check_missing(
                                fonts,
                                roles.title,
                                text,
                                Some(*span),
                                "附件标题",
                                &mut out,
                            );
                            if let Block::Heading { number, .. } = numbered_block {
                                check_missing(
                                    fonts,
                                    roles.heading[0],
                                    number,
                                    Some(*span),
                                    "编号",
                                    &mut out,
                                );
                            }
                        } else {
                            let role = roles.heading[level_index(*level)];
                            let label = heading_label(*level);
                            check_missing(fonts, role, text, Some(*span), label, &mut out);
                            if let Block::Heading { number, .. } = numbered_block {
                                check_missing(fonts, role, number, Some(*span), "编号", &mut out);
                            }
                        }
                    }
                }
                Block::Paragraph { runs, span } => {
                    if let Some(fonts) = fonts {
                        check_missing(
                            fonts,
                            roles.body,
                            &runs_text(runs),
                            Some(*span),
                            "正文",
                            &mut out,
                        );
                    }
                }
                Block::List {
                    ordered,
                    items,
                    span,
                } => {
                    if let Some(fonts) = fonts {
                        let mut text = String::new();
                        if *ordered {
                            for i in 1..=items.len() {
                                text.push_str(&format!("{i}. "));
                            }
                        } else if !items.is_empty() {
                            // 无序列表段首渲染 "● "（U+25CF，GB2312 A1F1；实测仿宋/楷体/黑体均无 U+2022），
                            // 同样纳入缺字校验。
                            text.push_str("● ");
                        }
                        for item in items {
                            text.push_str(&runs_text(item));
                        }
                        check_missing(fonts, roles.body, &text, Some(*span), "列表", &mut out);
                    }
                }
                Block::Table { rows, span } => {
                    if !caps.tables {
                        out.push(error(
                            Some(*span),
                            "表格尚未支持输出（OutputCaps.tables 为 false）：现在导出会静默丢掉它"
                                .to_string(),
                        ));
                    }
                    if let Some(fonts) = fonts {
                        let text: String = rows.iter().flatten().map(String::as_str).collect();
                        check_missing(fonts, roles.body, &text, Some(*span), "表格", &mut out);
                    }
                }
                Block::Image { src, span } => {
                    if !caps.images {
                        out.push(error(
                            Some(*span),
                            "图片尚未支持输出（OutputCaps.images 为 false）：现在导出会静默丢掉它"
                                .to_string(),
                        ));
                    }
                    if let Some(diagnostic) = check_resource(src, doc_dir, *span) {
                        out.push(diagnostic);
                    }
                }
            }
        }
    }

    if let Some(fonts) = fonts {
        // 属性与页码渲染文本没有 markdown 跨度，诊断的 span 是 `None`，消息带字段名。
        check_missing(fonts, roles.title, &meta.title, None, "标题", &mut out);
        if let Some(signature) = &meta.signature {
            check_missing(fonts, roles.signature, signature, None, "署名", &mut out);
        }
        if let Some(date) = &meta.date {
            check_missing(fonts, roles.date, date, None, "成文日期", &mut out);
        }
        let page_num_sample = spec.page_number.format.replace("{n}", "0123456789");
        check_missing(
            fonts,
            roles.page_number,
            &page_num_sample,
            None,
            "页码",
            &mut out,
        );

        // 已安装检测：写进 docx 的名字 Word 找不到就会静默替换（C-62）。查的名字必须是
        // `families()` 挑出来的那一条——它才是真正会写进 `w:rFonts` 的；判据是**注册显示名**
        // （Word 字体表口径），不是 GDI 映射器——后者认 name ID 1 的任意语言记录，会放过
        // Word 不认的名字（D-02 实测）。
        let families = fonts.families();
        for role in FontRole::ALL {
            let family = families.get(role);
            match is_installed(family) {
                Ok(true) => {}
                Ok(false) => out.push(error(
                    None,
                    format!(
                        "{}字体「{family}」未安装：docx 里写这个名字 Word 会静默替换（C-62）{}",
                        role.label(),
                        id16_hint(fonts.font(role)),
                    ),
                )),
                Err(err) => out.push(error(
                    None,
                    format!("{}字体的已安装检测失败：{err}", role.label()),
                )),
            }
        }
    }

    // 落款缺失：一条 Warning，写明缺哪个；不阻断导出，但不得静默省略（C-17）。
    let missing: Vec<&str> = [
        ("署名", meta.signature.is_none()),
        ("成文日期", meta.date.is_none()),
    ]
    .into_iter()
    .filter(|(_, absent)| *absent)
    .map(|(name, _)| name)
    .collect();
    if !missing.is_empty() {
        out.push(Diagnostic {
            level: Level::Warning,
            span: None,
            message: format!(
                "落款不完整：{}未填，不输出落款（不阻断导出，但不得静默省略）",
                missing.join("与")
            ),
        });
    }

    out.sort_by_key(|diagnostic| {
        (
            diagnostic.span.map_or(usize::MAX, |span| span.start),
            matches!(diagnostic.level, Level::Warning),
        )
    });
    out
}

/// 各要素用哪个字体角色，从生效的 `Spec` 取。
struct Roles {
    title: FontRole,
    body: FontRole,
    heading: [FontRole; 4],
    signature: FontRole,
    date: FontRole,
    page_number: FontRole,
}

impl Roles {
    fn from_spec(spec: &Spec) -> Self {
        let styles = &spec.styles;
        Roles {
            title: styles.title.font,
            body: styles.body.font,
            heading: [
                styles.heading1.font,
                styles.heading2.font,
                styles.heading3.font,
                styles.heading4.font,
            ],
            signature: styles.signature.font,
            date: styles.date.font,
            page_number: styles.page_number.font,
        }
    }
}

fn error(span: Option<Span>, message: String) -> Diagnostic {
    Diagnostic {
        level: Level::Error,
        span,
        message,
    }
}

/// 片段序列的文本拼起来——缺字判定看的是渲染出来的字，链接目标不渲染、不算。
fn runs_text(runs: &[Run]) -> String {
    runs.iter().map(|run| run.text.as_str()).collect()
}

fn heading_label(level: HeadingLevel) -> &'static str {
    match level {
        HeadingLevel::H1 => "一级标题",
        HeadingLevel::H2 => "二级标题",
        HeadingLevel::H3 => "三级标题",
        HeadingLevel::H4 => "四级标题",
    }
}

fn heading_mark(level: HeadingLevel) -> &'static str {
    match level {
        HeadingLevel::H1 => "#",
        HeadingLevel::H2 => "##",
        HeadingLevel::H3 => "###",
        HeadingLevel::H4 => "####",
    }
}

/// 跳级：每节独立判定；每节第一个标题必须是 `#`；往下一次只能深一级；回退任意。
fn check_heading_level(
    level: HeadingLevel,
    first_in_section: bool,
    previous: Option<HeadingLevel>,
    span: Span,
    out: &mut Vec<Diagnostic>,
) {
    if first_in_section {
        if level != HeadingLevel::H1 {
            out.push(error(
                Some(span),
                format!(
                    "这一节的第一个标题是 {}，必须从 # 开始",
                    heading_mark(level)
                ),
            ));
        }
        return;
    }
    if let Some(previous) = previous {
        if level_index(level) > level_index(previous) + 1 {
            out.push(error(
                Some(span),
                format!(
                    "标题从 {} 直接跳到 {}：往下一次只能深一级",
                    heading_mark(previous),
                    heading_mark(level)
                ),
            ));
        }
    }
}

/// 标题文本开头是不是引擎那四种编号之一。
///
/// 只认这四种（与引擎自动编号同形），数字开头但不是编号的标题不拦——"2026年工作
/// 安排"是正常标题。三级形式要求句点后面不是数字，否则"1.5 倍"会被误判。
fn handwritten_number(text: &str) -> Option<String> {
    let trimmed = text.trim_start();

    // （一） / （1）
    if let Some(rest) = trimmed.strip_prefix('（') {
        let digits = take_prefix(rest, |ch| is_chinese_numeral(ch) || ch.is_ascii_digit());
        if !digits.is_empty() && rest[digits.len()..].starts_with('）') {
            return Some(format!("（{digits}）"));
        }
        return None;
    }

    // 一、
    let chinese = take_prefix(trimmed, is_chinese_numeral);
    if !chinese.is_empty() && trimmed[chinese.len()..].starts_with('、') {
        return Some(format!("{chinese}、"));
    }

    // 1.
    let arabic = take_prefix(trimmed, |ch| ch.is_ascii_digit());
    if !arabic.is_empty() {
        if let Some(after) = trimmed[arabic.len()..].strip_prefix('.') {
            if !after.starts_with(|ch: char| ch.is_ascii_digit()) {
                return Some(format!("{arabic}."));
            }
        }
    }
    None
}

fn is_chinese_numeral(ch: char) -> bool {
    matches!(
        ch,
        '零' | '一' | '二' | '三' | '四' | '五' | '六' | '七' | '八' | '九' | '十' | '百' | '千'
    )
}

/// 取开头连续满足条件的那一段（按字节切在字符边界上）。
fn take_prefix(text: &str, mut predicate: impl FnMut(char) -> bool) -> &str {
    let end = text
        .char_indices()
        .find(|(_, ch)| !predicate(*ch))
        .map_or(text.len(), |(index, _)| index);
    &text[..end]
}

/// 缺字：必须走 `FontSet::missing_chars`——它把扩展 B 字体算进去了，直接调
/// `LoadedFont` 会漏（C-21）。
///
/// 校验前先做两件事：
/// 1. XML 1.0 非法控制字符（除 `\t`、`\n`、`\r` 外的 `< 0x20`）直接报错，防止流入 docx
///    导致 Word 报文件损坏；
/// 2. 过滤掉 `\n`、`\r`、`\t` 这类排版控制符——`parse` 把段内软/硬换行保留为 `\n`（对应
///    OOXML `<w:br/>`），字体 cmap 本身不含它们，不得误判成缺字。
fn check_missing(
    fonts: &FontSet,
    role: FontRole,
    text: &str,
    span: Option<Span>,
    label: &str,
    out: &mut Vec<Diagnostic>,
) {
    let illegal: Vec<String> = text
        .chars()
        .filter(|&ch| is_illegal_xml_control(ch))
        .map(|ch| format!("U+{:04X}", ch as u32))
        .collect();
    if !illegal.is_empty() {
        out.push(error(
            span,
            format!(
                "{label}：包含 XML 1.0 非法控制字符 {}，写入 docx 会导致文件损坏",
                illegal.join("、")
            ),
        ));
    }

    let visible: String = text
        .chars()
        .filter(|&ch| !matches!(ch, '\n' | '\r' | '\t') && !is_illegal_xml_control(ch))
        .collect();
    let missing = fonts.missing_chars(role, &visible);
    if missing.is_empty() {
        return;
    }
    let chars = missing
        .iter()
        .map(|ch| ch.to_string())
        .collect::<Vec<_>>()
        .join("、");
    out.push(error(
        span,
        format!("{label}：{}字体缺字 {chars}", role.label()),
    ));
}

/// XML 1.0 禁止出现在文档里的控制字符（0x00..=0x1F 中除 TAB/LF/CR 之外的全部）。
fn is_illegal_xml_control(ch: char) -> bool {
    let code = ch as u32;
    code < 0x20 && !matches!(ch, '\t' | '\n' | '\r')
}

/// 资源文件：`src` 相对公文目录解析；绝对路径、含 `..`、空串一律报错（信任边界）。
fn check_resource(src: &str, doc_dir: &Path, span: Span) -> Option<Diagnostic> {
    if src.trim().is_empty() {
        return Some(error(Some(span), "图片路径是空的".to_string()));
    }
    let path = Path::new(src);
    let problem = path.components().find_map(|component| match component {
        Component::ParentDir => Some("含 `..`"),
        Component::RootDir | Component::Prefix(_) => Some("是绝对路径"),
        _ => None,
    });
    if let Some(reason) = problem {
        return Some(error(
            Some(span),
            format!("图片路径 {src} {reason}：只接受相对公文目录的路径"),
        ));
    }
    let resolved = doc_dir.join(path);
    if !resolved.is_file() {
        return Some(error(
            Some(span),
            format!(
                "图片 {src} 不存在（按公文目录解析为 {}）",
                resolved.display()
            ),
        ));
    }
    None
}

/// name ID 16 只供诊断：ID 1 解析不到时把它一起报出来，用户能看出配的文件对不对。
fn id16_hint(font: &dnx_font::LoadedFont) -> String {
    match font.typographic_family_name() {
        Some(name) => format!("（该字体还有 name ID 16「{name}」，未自动回退）"),
        None => String::new(),
    }
}

/// 测试用的系统字体路径。**不做"字体不在就跳过"**——缺字体就让测试失败。
#[cfg(test)]
fn fixture(name: &str) -> std::path::PathBuf {
    let windir = std::env::var("WINDIR").unwrap_or_else(|_| r"C:\Windows".to_string());
    Path::new(&windir).join("Fonts").join(name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parse::parse;
    use crate::test_fonts::fixtures;

    /// 默认字体夹具（从系统字体动态挑选，不硬编码中文名与文件名）。
    fn config(with_ext_b: bool) -> FontConfig {
        let mut config = fixtures().config.clone();
        config.ext_b = if with_ext_b {
            Some(fixtures().ext_b_path.clone())
        } else {
            None
        };
        config
    }

    fn fonts(with_ext_b: bool) -> FontSet {
        load_fonts(&config(with_ext_b)).unwrap_or_else(|errors| panic!("字体应能加载：{errors:?}"))
    }

    fn meta() -> Meta {
        Meta {
            doc_id: "notice-001".to_string(),
            title: "关于开展年度检查的通知".to_string(),
            signature: Some("某某市人民政府办公室".to_string()),
            date: Some("2026年12月22日".to_string()),
        }
    }

    const STAGE_1: OutputCaps = OutputCaps {
        tables: false,
        images: false,
    };
    const FULL: OutputCaps = OutputCaps {
        tables: true,
        images: true,
    };

    fn document(markdown: &str) -> Document {
        parse(markdown).unwrap_or_else(|err| panic!("{markdown:?} 应能解析：{err}"))
    }

    /// 不带字体、不带资源的最小校验：文档 + 属性 + 默认版式 + 阶段 1 能力。
    fn check(markdown: &str) -> Vec<Diagnostic> {
        validate(
            &document(markdown),
            &meta(),
            &Spec::standard(),
            None,
            Path::new("不存在的目录"),
            STAGE_1,
        )
    }

    fn messages(diagnostics: &[Diagnostic]) -> Vec<&str> {
        diagnostics
            .iter()
            .map(|diagnostic| diagnostic.message.as_str())
            .collect()
    }

    #[test]
    fn a_jump_down_is_an_error() {
        let diagnostics = check("# 甲\n\n### 丙\n");
        assert_eq!(diagnostics.len(), 1, "{diagnostics:?}");
        assert!(diagnostics[0].message.contains("# 直接跳到 ###"), "{}", diagnostics[0].message);
    }

    #[test]
    fn a_section_must_start_from_level_one() {
        let diagnostics = check("## 乙\n");
        assert_eq!(diagnostics.len(), 1, "{diagnostics:?}");
        assert!(diagnostics[0].message.contains("必须从 # 开始"), "{}", diagnostics[0].message);
    }

    #[test]
    fn going_back_up_is_fine() {
        // 逐级下探、任意回退都不报错。
        assert!(check("# 甲\n\n## 乙\n\n# 丙\n\n## 丁\n").is_empty());
    }

    #[test]
    fn each_section_checks_levels_on_its_own() {
        // 附件节的节标题是 `#`，它之后直接出现 `###` 算跳级。
        let diagnostics = check("# 甲\n\n---\n\n# 附件\n\n### 丙\n");
        assert_eq!(diagnostics.len(), 1, "{diagnostics:?}");
        assert!(diagnostics[0].message.contains("## 直接跳到 ###") || diagnostics[0].message.contains("# 直接跳到 ###"), "{}", diagnostics[0].message);
    }

    #[test]
    fn handwritten_numbers_in_all_four_forms_are_rejected() {
        // 每一档都垫够层级，免得"跳级"那条一起报出来。
        for markdown in [
            "# 甲\n\n# 一、提高认识\n",
            "# 甲\n\n## （一）提高认识\n",
            "# 甲\n\n## 乙\n\n### 1. 提高认识\n",
            "# 甲\n\n## 乙\n\n### 丙\n\n#### （1）提高认识\n",
            "# 甲\n\n# 一、 提高认识\n",
        ] {
            let diagnostics = check(markdown);
            assert_eq!(diagnostics.len(), 1, "{markdown:?} → {diagnostics:?}");
            assert!(
                diagnostics[0].message.contains("双重编号"),
                "{markdown:?} → {}",
                diagnostics[0].message
            );
        }
    }

    #[test]
    fn headings_that_only_start_with_digits_are_left_alone() {
        for markdown in ["# 2026年工作安排\n", "# 1.5 倍增长\n", "# 一季度情况\n"] {
            assert!(check(markdown).is_empty(), "{markdown:?}");
        }
    }

    #[test]
    fn missing_characters_are_listed() {
        let document = document("正文里有𠀀这个字。\n");
        let diagnostics = validate(
            &document,
            &meta(),
            &Spec::standard(),
            Some(&fonts(false)),
            Path::new("不存在的目录"),
            STAGE_1,
        );
        assert_eq!(diagnostics.len(), 1, "{diagnostics:?}");
        assert!(diagnostics[0].message.contains("𠀀"), "{}", diagnostics[0].message);
        assert!(diagnostics[0].span.is_some());
    }

    #[test]
    fn the_ext_b_font_covers_what_the_role_font_lacks() {
        let document = document("正文里有𠀀这个字。\n");
        let diagnostics = validate(
            &document,
            &meta(),
            &Spec::standard(),
            Some(&fonts(true)),
            Path::new("不存在的目录"),
            STAGE_1,
        );
        assert!(diagnostics.is_empty(), "{diagnostics:?}");
    }

    #[test]
    fn attribute_text_is_checked_without_a_span() {
        let mut attribute = meta();
        attribute.title = "标题里有𠀀".to_string();
        let diagnostics = validate(
            &document("正文\n"),
            &attribute,
            &Spec::standard(),
            Some(&fonts(false)),
            Path::new("不存在的目录"),
            STAGE_1,
        );
        assert_eq!(diagnostics.len(), 1, "{diagnostics:?}");
        assert_eq!(diagnostics[0].span, None, "属性渲染文本没有 markdown 跨度");
        assert!(diagnostics[0].message.starts_with("标题："), "{}", diagnostics[0].message);
    }

    #[test]
    fn the_generated_number_is_checked_for_missing_characters_too() {
        // 用一个没有汉字的字体当二级标题的角色：标题文字与引擎生成的编号
        // 「（一）」都缺字，两条诊断都要有。
        let mut odd = config(false);
        odd.kai_ti = fixtures().non_cjk_path.clone();
        let fonts = load_fonts(&odd).unwrap_or_else(|errors| panic!("字体应能加载：{errors:?}"));
        let diagnostics = validate(
            &document("# 甲\n\n## 乙\n"),
            &meta(),
            &Spec::standard(),
            Some(&fonts),
            Path::new("不存在的目录"),
            STAGE_1,
        );
        let labels: Vec<&str> = diagnostics
            .iter()
            .map(|diagnostic| diagnostic.message.as_str())
            .collect();
        assert!(
            labels.iter().any(|message| message.starts_with("二级标题：")),
            "{labels:?}"
        );
        assert!(
            labels.iter().any(|message| message.starts_with("编号：")),
            "{labels:?}"
        );
    }

    #[test]
    fn a_missing_signature_is_a_single_warning() {
        let mut attribute = meta();
        attribute.signature = None;
        let diagnostics = validate(
            &document("正文\n"),
            &attribute,
            &Spec::standard(),
            None,
            Path::new("不存在的目录"),
            STAGE_1,
        );
        assert_eq!(diagnostics.len(), 1, "{diagnostics:?}");
        assert_eq!(diagnostics[0].level, Level::Warning);
        assert!(diagnostics[0].message.contains("署名未填"), "{}", diagnostics[0].message);
    }

    #[test]
    fn both_missing_signature_and_date_still_yield_one_warning() {
        let mut attribute = meta();
        attribute.signature = None;
        attribute.date = None;
        let diagnostics = validate(
            &document("正文\n"),
            &attribute,
            &Spec::standard(),
            None,
            Path::new("不存在的目录"),
            STAGE_1,
        );
        assert_eq!(diagnostics.len(), 1, "{diagnostics:?}");
        assert!(diagnostics[0].message.contains("署名与成文日期未填"), "{}", diagnostics[0].message);
    }

    #[test]
    fn a_missing_resource_file_is_an_error() {
        let diagnostics = validate(
            &document("![图](资源/图1.png)\n"),
            &meta(),
            &Spec::standard(),
            None,
            Path::new("不存在的目录"),
            FULL,
        );
        assert_eq!(diagnostics.len(), 1, "{diagnostics:?}");
        assert!(diagnostics[0].message.contains("资源/图1.png"), "{}", diagnostics[0].message);
    }

    #[test]
    fn resource_paths_that_escape_the_document_directory_are_rejected() {
        for src in ["../别的公文/图.png", "/etc/passwd", "C:\\Windows\\win.ini", "  "] {
            let markdown = format!("![图]({src})\n");
            let diagnostics = validate(
                &document(&markdown),
                &meta(),
                &Spec::standard(),
                None,
                Path::new("不存在的目录"),
                FULL,
            );
            assert!(
                diagnostics.iter().any(|diagnostic| diagnostic.level == Level::Error),
                "{src:?} → {diagnostics:?}"
            );
        }
    }

    #[test]
    fn unsupported_blocks_are_rejected_but_supported_ones_pass() {
        let markdown = "| a |\n|---|\n| 1 |\n\n![图](资源/图1.png)\n";
        let blocked = validate(
            &document(markdown),
            &meta(),
            &Spec::standard(),
            None,
            Path::new("不存在的目录"),
            STAGE_1,
        );
        // 表格未支持 + 图片未支持 + 图片文件不存在（资源缺失与能力无关，照样报）。
        assert_eq!(blocked.len(), 3, "{blocked:?}");
        assert!(messages(&blocked)[0].contains("表格尚未支持"));
        assert!(messages(&blocked)[1].contains("图片尚未支持"));
        assert!(messages(&blocked)[2].contains("不存在"));

        // 能力打开之后，未支持那两条不再出现，只剩资源缺失。
        let allowed = validate(
            &document(markdown),
            &meta(),
            &Spec::standard(),
            None,
            Path::new("不存在的目录"),
            FULL,
        );
        assert_eq!(allowed.len(), 1, "{allowed:?}");
        assert!(allowed[0].message.contains("不存在"));
    }

    #[test]
    fn every_problem_is_reported_in_one_pass() {
        // 跳级 + 手写编号 + 资源缺失同时存在：三条都在。
        let markdown = "# 一、手写编号\n\n### 跳级\n\n![图](资源/缺.png)\n";
        let diagnostics = validate(
            &document(markdown),
            &meta(),
            &Spec::standard(),
            None,
            Path::new("不存在的目录"),
            FULL,
        );
        assert_eq!(diagnostics.len(), 3, "{diagnostics:?}");
    }

    #[test]
    fn diagnostics_are_ordered_by_position_with_attribute_ones_last() {
        let mut attribute = meta();
        attribute.signature = None;
        let markdown = "# 一、手写编号\n\n### 跳级\n";
        let diagnostics = validate(
            &document(markdown),
            &attribute,
            &Spec::standard(),
            None,
            Path::new("不存在的目录"),
            FULL,
        );
        let starts: Vec<Option<usize>> = diagnostics
            .iter()
            .map(|diagnostic| diagnostic.span.map(|span| span.start))
            .collect();
        assert_eq!(starts.len(), 3, "{diagnostics:?}");
        assert!(starts[0] <= starts[1], "{starts:?}");
        assert_eq!(starts[2], None, "属性类诊断排最后：{starts:?}");
    }

    #[test]
    fn without_fonts_the_font_dependent_checks_are_skipped() {
        // 字体没加载成功时，缺字与已安装检测跳过，其余项照常。
        let diagnostics = check("# 一、手写编号\n");
        assert_eq!(diagnostics.len(), 1, "{diagnostics:?}");
        assert!(diagnostics[0].message.contains("双重编号"));
    }

    #[test]
    fn installed_fonts_produce_no_diagnostics() {
        let diagnostics = validate(
            &document("各地区、各部门要认真贯彻执行。\n"),
            &meta(),
            &Spec::standard(),
            Some(&fonts(false)),
            Path::new("不存在的目录"),
            STAGE_1,
        );
        assert!(diagnostics.is_empty(), "{diagnostics:?}");
    }

    #[test]
    fn loading_fonts_reports_every_broken_file() {
        let mut broken = config(false);
        broken.hei_ti = fixture("缺一.ttf");
        broken.kai_ti = fixture("缺二.ttf");
        let diagnostics = load_fonts(&broken).unwrap_err();
        assert_eq!(diagnostics.len(), 2, "{diagnostics:?}");
        assert!(diagnostics.iter().all(|diagnostic| diagnostic.span.is_none()));
        let text = messages(&diagnostics).join("\n");
        assert!(text.contains("缺一.ttf"), "{text}");
        assert!(text.contains("缺二.ttf"), "{text}");
    }

    #[test]
    fn the_export_sample_is_clean_under_stage_one_capabilities() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../samples/notice.md");
        let markdown = std::fs::read_to_string(&path)
            .unwrap_or_else(|err| panic!("读不到样例 {}：{err}", path.display()));
        let diagnostics = validate(
            &document(&markdown),
            &meta(),
            &Spec::standard(),
            Some(&fonts(false)),
            Path::new("不存在的目录"),
            STAGE_1,
        );
        assert!(diagnostics.is_empty(), "{diagnostics:?}");
    }

    #[test]
    fn the_full_sample_only_complains_about_unsupported_blocks() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../samples/notice-full.md");
        let markdown = std::fs::read_to_string(&path)
            .unwrap_or_else(|err| panic!("读不到样例 {}：{err}", path.display()));
        let document = document(&markdown);
        let samples = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../samples");

        let blocked = validate(
            &document,
            &meta(),
            &Spec::standard(),
            Some(&fonts(false)),
            &samples,
            STAGE_1,
        );
        assert_eq!(blocked.len(), 2, "{blocked:?}");
        assert!(messages(&blocked)[0].contains("表格尚未支持"));
        assert!(messages(&blocked)[1].contains("图片尚未支持"));

        let allowed = validate(
            &document,
            &meta(),
            &Spec::standard(),
            Some(&fonts(false)),
            &samples,
            FULL,
        );
        assert!(allowed.is_empty(), "{allowed:?}");
    }

    #[test]
    fn multiline_paragraph_breaks_are_not_reported_as_missing_glyphs() {
        // parse 会把软换行与硬换行保留为 Run.text 里的 `\n`；字体 cmap 不含 `\n`，不得误报缺字。
        let markdown = "第一行软换行\n第二行硬换行  \n第三行结束。\n\n- 列表第一行\n  列表第二行\n";
        let diagnostics = validate(
            &document(markdown),
            &meta(),
            &Spec::standard(),
            Some(&fonts(false)),
            Path::new("."),
            STAGE_1,
        );
        assert!(diagnostics.is_empty(), "{diagnostics:?}");
    }

    #[test]
    fn illegal_xml_control_characters_are_rejected() {
        let mut meta = meta();
        meta.title = "关于工作\x07的通知".to_string();
        let diagnostics = validate(
            &document("正常正文。"),
            &meta,
            &Spec::standard(),
            Some(&fonts(false)),
            Path::new("."),
            STAGE_1,
        );
        assert_eq!(diagnostics.len(), 1, "{diagnostics:?}");
        assert!(
            diagnostics[0].message.contains("U+0007"),
            "{}",
            diagnostics[0].message
        );
    }

    #[test]
    fn page_number_format_is_checked_against_song_ti() {
        let mut spec = Spec::standard();
        spec.page_number.format = "𠀀 {n} —".to_string();
        let diagnostics = validate(
            &document("正常正文。\n"),
            &meta(),
            &spec,
            Some(&fonts(false)),
            Path::new("."),
            STAGE_1,
        );
        assert_eq!(diagnostics.len(), 1, "{diagnostics:?}");
        assert_eq!(diagnostics[0].span, None);
        assert!(
            diagnostics[0].message.starts_with("页码：宋体字体缺字 𠀀"),
            "{}",
            diagnostics[0].message
        );
    }

    #[test]
    fn template_font_override_still_enforces_missing_glyph_check() {
        // C-20 闭环：模板把正文仿宋换成不含汉字的已安装字体，经 with_family_overrides
        // 读取系统字体字节后，正文缺字校验必须拦下。
        let base_fonts = fonts(false);
        let non_cjk = fixtures().non_cjk_name.clone();
        let template = crate::parse_template(
            &format!("[fonts]\nfang_song = \"{non_cjk}\"\n"),
            Path::new("t.toml"),
        )
        .expect("覆盖字体已安装，模板应合法");
        let (spec, families) = crate::to_spec(&template, &base_fonts);
        let effective = base_fonts
            .with_family_overrides(&families)
            .expect("应能读出覆盖字体的系统字形数据");
        let diagnostics = validate(
            &document("正文汉字。\n"),
            &meta(),
            &spec,
            Some(&effective),
            Path::new("."),
            STAGE_1,
        );
        assert!(
            diagnostics
                .iter()
                .any(|d| d.message.starts_with("正文：仿宋字体缺字")),
            "{diagnostics:?}"
        );
    }
}
