//! 导出模板：加载、校验、转换（`Template` → `Spec` + `FontFamilies`）与保存。
//!
//! 规格出处：`docs/长期/公文版式规范.md` §11（§11.1 键名表、§11.3 取值范围、§11.4 护栏、
//! §11.5 与 `Spec` 的映射）；约束见 `docs/长期/需求与约束总册.md` C-70 ~ C-74 与
//! [ADR-0018]。
//!
//! **不用 serde**：与 [`crate::meta`] 同一个理由——`dnx-core` 零依赖（`scripts/
//! check-core-deps.sh` 硬校验），`Template` 加不了 derive，所以手工走 `toml::Table` /
//! `Value` 取值。
//!
//! **校验分两层**：结构层（TOML 语法、白名单、类型、对齐字面量）在解析时查；值层
//! （上下限、三条关系校验、页码格式、字体已安装）在 [`validate_template`] 查。
//! [`parse_template`] 与 [`load_template`] 把两层一起跑，所以**一次报全**；
//! [`save_template`] 复用值层校验，**不通过不写盘**（C-73）。
//!
//! [ADR-0018]: ../../../docs/长期/ADR/0018-导出模板全局库只影响docx.md

use std::path::Path;

use dnx_core::{
    Align, ElementStyle, FontFamilies, Spec, Template, TemplateFonts, TemplatePage,
    TemplatePageNumber, TemplateStyle, TemplateStyles,
};
use dnx_font::FontSet;
use toml::{Table, Value};

use crate::atomic::write_atomically;
use crate::meta::type_name;
use crate::template_error::TemplateError;

/// 内置默认模板的名字。它是纯代码内置（取值即 `Spec::standard()`），磁盘上不允许同名文件。
const BUILTIN_TEMPLATE: &str = "标准公文";

/// 内置默认模板的名字（公开：调用方据此判断"这个名字指的是内置默认模板"）。
pub const BUILTIN_TEMPLATE_NAME: &str = BUILTIN_TEMPLATE;

/// 顶层允许的节。
const TOP_KEYS: &[&str] = &["page", "fonts", "styles", "page_number"];
/// `[page]` 允许的键。
const PAGE_KEYS: &[&str] = &[
    "margin_top_mm",
    "margin_bottom_mm",
    "margin_left_mm",
    "margin_right_mm",
    "footer_mm",
    "line_pt",
];
/// `[fonts]` 允许的键（五个角色）。
const FONTS_KEYS: &[&str] = &[
    "xiao_biao_song",
    "fang_song",
    "hei_ti",
    "kai_ti",
    "song_ti",
];
/// `[styles]` 允许的节（八个要素；页码在 `[page_number]`）。
const STYLES_KEYS: &[&str] = &[
    "title",
    "body",
    "heading1",
    "heading2",
    "heading3",
    "heading4",
    "signature",
    "date",
];
/// 非正文要素的 `[styles.*]` 允许的键。
const STYLE_KEYS: &[&str] = &["size_pt", "align"];
/// `[styles.body]` 允许的键——多一个首行缩进。
const BODY_STYLE_KEYS: &[&str] = &["size_pt", "align", "indent_chars"];
/// `[page_number]` 允许的键。
const PAGE_NUMBER_KEYS: &[&str] = &[
    "size_pt",
    "odd_align",
    "even_align",
    "inset_chars",
    "format",
    "restart_per_section",
];

/// 页边距与页脚距的区间（毫米，闭区间）。
pub const MM_RANGE: (f64, f64) = (0.0, 100.0);
/// 行距的区间（磅，闭区间）。
pub const LINE_PT_RANGE: (f64, f64) = (10.0, 60.0);
/// 字号的区间（磅，闭区间）。
pub const SIZE_PT_RANGE: (f64, f64) = (6.0, 72.0);
/// 缩进与"空一字"的区间（字符数，闭区间）。
pub const CHARS_RANGE: (f64, f64) = (0.0, 10.0);

/// 一个可调数值字段的允许范围（闭区间）——与 `validate_template` 用同一组数字。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TemplateRangeSpec {
    /// 字段标识（如 `margin_top_mm`、`styles.title.size_pt`）。
    pub key: &'static str,
    /// 中文名（如"上边距"）。
    pub label: &'static str,
    /// 单位文字（毫米 / 磅 / 字符）。
    pub unit: &'static str,
    /// 闭区间下限。
    pub min: f64,
    /// 闭区间上限。
    pub max: f64,
}

/// 白名单全部 17 个数值字段的范围表（公文版式规范 §11.3；顺序按 §11.1 键名表）。
/// 界面显示的范围与默认值取自这里，`validate_template` 的上下限也取自同一张表。
pub const TEMPLATE_RANGES: &[TemplateRangeSpec] = &[
    TemplateRangeSpec { key: "margin_top_mm", label: "上边距", unit: "毫米", min: MM_RANGE.0, max: MM_RANGE.1 },
    TemplateRangeSpec { key: "margin_bottom_mm", label: "下边距", unit: "毫米", min: MM_RANGE.0, max: MM_RANGE.1 },
    TemplateRangeSpec { key: "margin_left_mm", label: "左边距", unit: "毫米", min: MM_RANGE.0, max: MM_RANGE.1 },
    TemplateRangeSpec { key: "margin_right_mm", label: "右边距", unit: "毫米", min: MM_RANGE.0, max: MM_RANGE.1 },
    TemplateRangeSpec { key: "footer_mm", label: "页脚距", unit: "毫米", min: MM_RANGE.0, max: MM_RANGE.1 },
    TemplateRangeSpec { key: "line_pt", label: "行距", unit: "磅", min: LINE_PT_RANGE.0, max: LINE_PT_RANGE.1 },
    TemplateRangeSpec { key: "styles.title.size_pt", label: "标题字号", unit: "磅", min: SIZE_PT_RANGE.0, max: SIZE_PT_RANGE.1 },
    TemplateRangeSpec { key: "styles.body.size_pt", label: "正文字号", unit: "磅", min: SIZE_PT_RANGE.0, max: SIZE_PT_RANGE.1 },
    TemplateRangeSpec { key: "styles.body.indent_chars", label: "正文首行缩进", unit: "字符", min: CHARS_RANGE.0, max: CHARS_RANGE.1 },
    TemplateRangeSpec { key: "styles.heading1.size_pt", label: "一级标题字号", unit: "磅", min: SIZE_PT_RANGE.0, max: SIZE_PT_RANGE.1 },
    TemplateRangeSpec { key: "styles.heading2.size_pt", label: "二级标题字号", unit: "磅", min: SIZE_PT_RANGE.0, max: SIZE_PT_RANGE.1 },
    TemplateRangeSpec { key: "styles.heading3.size_pt", label: "三级标题字号", unit: "磅", min: SIZE_PT_RANGE.0, max: SIZE_PT_RANGE.1 },
    TemplateRangeSpec { key: "styles.heading4.size_pt", label: "四级标题字号", unit: "磅", min: SIZE_PT_RANGE.0, max: SIZE_PT_RANGE.1 },
    TemplateRangeSpec { key: "styles.signature.size_pt", label: "署名字号", unit: "磅", min: SIZE_PT_RANGE.0, max: SIZE_PT_RANGE.1 },
    TemplateRangeSpec { key: "styles.date.size_pt", label: "成文日期字号", unit: "磅", min: SIZE_PT_RANGE.0, max: SIZE_PT_RANGE.1 },
    TemplateRangeSpec { key: "page_number.size_pt", label: "页码字号", unit: "磅", min: SIZE_PT_RANGE.0, max: SIZE_PT_RANGE.1 },
    TemplateRangeSpec { key: "page_number.inset_chars", label: "页码空一字", unit: "字符", min: CHARS_RANGE.0, max: CHARS_RANGE.1 },
];

/// 按字段标识查范围表。
pub fn template_range(key: &str) -> Option<&'static TemplateRangeSpec> {
    TEMPLATE_RANGES.iter().find(|entry| entry.key == key)
}

/// 按字段标识取默认取值（来自 `Spec::standard()`，与内置默认模板同源）。
pub fn template_range_default(key: &str) -> Option<f64> {
    let spec = Spec::standard();
    let value = match key {
        "margin_top_mm" => spec.page.margin_top_mm,
        "margin_bottom_mm" => spec.page.margin_bottom_mm,
        "margin_left_mm" => spec.page.margin_left_mm,
        "margin_right_mm" => spec.page.margin_right_mm,
        "footer_mm" => spec.page.footer_mm,
        "line_pt" => spec.line_pt,
        "styles.title.size_pt" => spec.styles.title.size_pt,
        "styles.body.size_pt" => spec.styles.body.size_pt,
        "styles.body.indent_chars" => spec.styles.body.first_line_indent_chars,
        "styles.heading1.size_pt" => spec.styles.heading1.size_pt,
        "styles.heading2.size_pt" => spec.styles.heading2.size_pt,
        "styles.heading3.size_pt" => spec.styles.heading3.size_pt,
        "styles.heading4.size_pt" => spec.styles.heading4.size_pt,
        "styles.signature.size_pt" => spec.styles.signature.size_pt,
        "styles.date.size_pt" => spec.styles.date.size_pt,
        "page_number.size_pt" => spec.styles.page_number.size_pt,
        "page_number.inset_chars" => spec.page_number.inset_chars,
        _ => return None,
    };
    Some(value)
}

/// 解析模板 TOML：结构层 + 值层校验一起跑，**一次报全**。
///
/// `path` 只用于错误消息——测试可以直接喂文本、给一个假路径。
pub fn parse_template(text: &str, path: &Path) -> Result<Template, Vec<TemplateError>> {
    let table: Table = match text.parse() {
        Ok(table) => table,
        // 语法错只有一条：解析器给不出第二个位置。
        Err(err) => {
            return Err(vec![TemplateError::Toml {
                path: path.to_path_buf(),
                reason: err.to_string(),
            }]);
        }
    };
    let mut errors = Vec::new();
    let template = read_template(path, &table, &mut errors);
    errors.extend(validate_template(&template));
    if errors.is_empty() {
        Ok(template)
    } else {
        Err(errors)
    }
}

/// 读文件并解析；**加载时就校验**（文件在用户目录、用户可见可改，C-73）。
pub fn load_template(path: &Path) -> Result<Template, Vec<TemplateError>> {
    if let Some(err) = reserved_name(path) {
        return Err(vec![err]);
    }
    let text = std::fs::read_to_string(path).map_err(|err| {
        vec![TemplateError::Unreadable {
            path: path.to_path_buf(),
            reason: err.to_string(),
        }]
    })?;
    parse_template(&text, path)
}

/// 值层校验：上下限、三条关系校验、页码格式、字体已安装。
///
/// 保存前与导出前都调它。结构层问题（白名单、类型、对齐字面量）进不了 `Template`，
/// 所以不在这里重复。
pub fn validate_template(template: &Template) -> Vec<TemplateError> {
    let mut errors = Vec::new();
    let standard = Spec::standard();
    if let Some(page) = &template.page {
        check_range("[page] margin_top_mm", "margin_top_mm", page.margin_top_mm, &mut errors);
        check_range(
            "[page] margin_bottom_mm",
            "margin_bottom_mm",
            page.margin_bottom_mm,
            &mut errors,
        );
        check_range(
            "[page] margin_left_mm",
            "margin_left_mm",
            page.margin_left_mm,
            &mut errors,
        );
        check_range(
            "[page] margin_right_mm",
            "margin_right_mm",
            page.margin_right_mm,
            &mut errors,
        );
        check_range("[page] footer_mm", "footer_mm", page.footer_mm, &mut errors);
        check_range("[page] line_pt", "line_pt", page.line_pt, &mut errors);
    }

    if let Some(styles) = &template.styles {
        for (range_prefix, label, style) in [
            ("styles.title", "[styles.title]", &styles.title),
            ("styles.body", "[styles.body]", &styles.body),
            ("styles.heading1", "[styles.heading1]", &styles.heading1),
            ("styles.heading2", "[styles.heading2]", &styles.heading2),
            ("styles.heading3", "[styles.heading3]", &styles.heading3),
            ("styles.heading4", "[styles.heading4]", &styles.heading4),
            ("styles.signature", "[styles.signature]", &styles.signature),
            ("styles.date", "[styles.date]", &styles.date),
        ] {
            if let Some(style) = style {
                check_range(
                    &format!("{label} size_pt"),
                    &format!("{range_prefix}.size_pt"),
                    style.size_pt,
                    &mut errors,
                );
            }
        }
        if let Some(body) = &styles.body {
            check_range(
                "[styles.body] indent_chars",
                "styles.body.indent_chars",
                body.indent_chars,
                &mut errors,
            );
        }
    }

    if let Some(page_number) = &template.page_number {
        check_range(
            "[page_number] size_pt",
            "page_number.size_pt",
            page_number.size_pt,
            &mut errors,
        );
        check_range(
            "[page_number] inset_chars",
            "page_number.inset_chars",
            page_number.inset_chars,
            &mut errors,
        );
        if let Some(format) = &page_number.format {
            // 恰好一个 `{n}`：`dnx-docx` 用 `split_once` 切前后两段，没有 `{n}` 则页码
            // 不出数字，两个则第二个会被当字面文本印在页面上。
            if format.matches("{n}").count() != 1 {
                errors.push(TemplateError::BadFormat {
                    value: format.clone(),
                });
            }
        }
    }

    // 关系校验用**合并默认值之后**的值：只写一个边距时另一个按默认值参与，
    // 否则只填一项就能绕过。页宽页高取 `Spec::standard()`，不在这里另写一份 A4。
    let page = template.page.as_ref();
    let margin = |field: Option<f64>, fallback: f64| field.unwrap_or(fallback);
    let left = margin(
        page.and_then(|page| page.margin_left_mm),
        standard.page.margin_left_mm,
    );
    let right = margin(
        page.and_then(|page| page.margin_right_mm),
        standard.page.margin_right_mm,
    );
    let top = margin(
        page.and_then(|page| page.margin_top_mm),
        standard.page.margin_top_mm,
    );
    let bottom = margin(
        page.and_then(|page| page.margin_bottom_mm),
        standard.page.margin_bottom_mm,
    );
    let footer = margin(
        page.and_then(|page| page.footer_mm),
        standard.page.footer_mm,
    );
    if left + right >= standard.page.width_mm {
        errors.push(TemplateError::MarginSum {
            which: "左边距 + 右边距",
            sum: left + right,
            limit: standard.page.width_mm,
            page: "页宽",
        });
    }
    if top + bottom >= standard.page.height_mm {
        errors.push(TemplateError::MarginSum {
            which: "上边距 + 下边距",
            sum: top + bottom,
            limit: standard.page.height_mm,
            page: "页高",
        });
    }
    if footer >= bottom {
        errors.push(TemplateError::FooterBeyondMargin {
            footer_mm: footer,
            margin_bottom_mm: bottom,
        });
    }

    check_fonts(template.fonts.as_ref(), &mut errors);
    errors
}

/// 转换 `Template` → (`Spec`, `FontFamilies`)。`dnx-docx` 只吃这两个，不知道模板存在。
///
/// 缺字段回落 `Spec::standard()`（版式）或 `FontSet::families()`（字体 family name）。
/// **不覆盖**白名单之外的字段（`bold`、非正文缩进、`rows_per_page`、页面尺寸、页眉距、
/// 装订线、页码要素的 `align`），清单见公文版式规范 §11.5。
pub fn to_spec(template: &Template, fonts: &FontSet) -> (Spec, FontFamilies) {
    let mut spec = Spec::standard();

    if let Some(page) = &template.page {
        if let Some(value) = page.margin_top_mm {
            spec.page.margin_top_mm = value;
        }
        if let Some(value) = page.margin_bottom_mm {
            spec.page.margin_bottom_mm = value;
        }
        if let Some(value) = page.margin_left_mm {
            spec.page.margin_left_mm = value;
        }
        if let Some(value) = page.margin_right_mm {
            spec.page.margin_right_mm = value;
        }
        if let Some(value) = page.footer_mm {
            spec.page.footer_mm = value;
        }
        if let Some(value) = page.line_pt {
            spec.line_pt = value;
        }
    }

    if let Some(styles) = &template.styles {
        apply_style(&mut spec.styles.title, &styles.title);
        apply_style(&mut spec.styles.body, &styles.body);
        apply_style(&mut spec.styles.heading1, &styles.heading1);
        apply_style(&mut spec.styles.heading2, &styles.heading2);
        apply_style(&mut spec.styles.heading3, &styles.heading3);
        apply_style(&mut spec.styles.heading4, &styles.heading4);
        apply_style(&mut spec.styles.signature, &styles.signature);
        apply_style(&mut spec.styles.date, &styles.date);
        // 缩进只有正文可调（§11.1 键名表），所以单独覆盖，不跟着 `apply_style` 走。
        if let Some(indent) = styles.body.as_ref().and_then(|style| style.indent_chars) {
            spec.styles.body.first_line_indent_chars = indent;
        }
    }

    if let Some(page_number) = &template.page_number {
        if let Some(value) = page_number.size_pt {
            spec.styles.page_number.size_pt = value;
        }
        if let Some(value) = page_number.odd_align {
            spec.page_number.odd_align = value;
        }
        if let Some(value) = page_number.even_align {
            spec.page_number.even_align = value;
        }
        if let Some(value) = page_number.inset_chars {
            spec.page_number.inset_chars = value;
        }
        if let Some(value) = &page_number.format {
            spec.page_number.format = value.clone();
        }
        if let Some(value) = page_number.restart_per_section {
            spec.page_number.restart_per_section = value;
        }
    }

    let fallback = fonts.families();
    let families = FontFamilies {
        xiao_biao_song: family(template, |fonts| fonts.xiao_biao_song.clone(), fallback.xiao_biao_song),
        fang_song: family(template, |fonts| fonts.fang_song.clone(), fallback.fang_song),
        hei_ti: family(template, |fonts| fonts.hei_ti.clone(), fallback.hei_ti),
        kai_ti: family(template, |fonts| fonts.kai_ti.clone(), fallback.kai_ti),
        song_ti: family(template, |fonts| fonts.song_ti.clone(), fallback.song_ti),
    };
    (spec, families)
}

/// 保存模板：**先校验，通过才原子写**（临时文件 + rename，口径同 C-58）。
///
/// 校验不通过**不写盘**——不是"写了再报错"（C-73）。写的是当前 `Template` 的等价
/// TOML；空节（整节没有任何键）写回时省略，语义等价（缺字段与空节都回落默认值）。
pub fn save_template(path: &Path, template: &Template) -> Result<(), Vec<TemplateError>> {
    if let Some(err) = reserved_name(path) {
        return Err(vec![err]);
    }
    let errors = validate_template(template);
    if !errors.is_empty() {
        return Err(errors);
    }
    write_atomically(path, render(template).as_bytes()).map_err(|err| {
        vec![TemplateError::Save {
            path: path.to_path_buf(),
            reason: err.to_string(),
        }]
    })
}

/// 读顶层表：四节各自可选，节名不在白名单里就报 `UnknownKey`。
fn read_template(path: &Path, table: &Table, errors: &mut Vec<TemplateError>) -> Template {
    let mut template = Template::default();
    for (key, value) in table {
        match key.as_str() {
            "page" => template.page = read_page(path, value, errors),
            "fonts" => template.fonts = read_fonts(path, value, errors),
            "styles" => template.styles = read_styles(path, value, errors),
            "page_number" => template.page_number = read_page_number(path, value, errors),
            _ => errors.push(TemplateError::UnknownKey {
                path: path.to_path_buf(),
                section: "[顶层]",
                key: key.clone(),
                allowed: TOP_KEYS,
            }),
        }
    }
    template
}

fn read_page(path: &Path, value: &Value, errors: &mut Vec<TemplateError>) -> Option<TemplatePage> {
    let table = as_table(path, "[page]", value, errors)?;
    let mut page = TemplatePage::default();
    for (key, value) in table {
        let label = format!("[page] {key}");
        match key.as_str() {
            "margin_top_mm" => page.margin_top_mm = number(path, &label, value, errors),
            "margin_bottom_mm" => page.margin_bottom_mm = number(path, &label, value, errors),
            "margin_left_mm" => page.margin_left_mm = number(path, &label, value, errors),
            "margin_right_mm" => page.margin_right_mm = number(path, &label, value, errors),
            "footer_mm" => page.footer_mm = number(path, &label, value, errors),
            "line_pt" => page.line_pt = number(path, &label, value, errors),
            _ => errors.push(TemplateError::UnknownKey {
                path: path.to_path_buf(),
                section: "[page]",
                key: key.clone(),
                allowed: PAGE_KEYS,
            }),
        }
    }
    Some(page)
}

fn read_fonts(path: &Path, value: &Value, errors: &mut Vec<TemplateError>) -> Option<TemplateFonts> {
    let table = as_table(path, "[fonts]", value, errors)?;
    let mut fonts = TemplateFonts::default();
    for (key, value) in table {
        let label = format!("[fonts] {key}");
        match key.as_str() {
            "xiao_biao_song" => fonts.xiao_biao_song = string(path, &label, value, errors),
            "fang_song" => fonts.fang_song = string(path, &label, value, errors),
            "hei_ti" => fonts.hei_ti = string(path, &label, value, errors),
            "kai_ti" => fonts.kai_ti = string(path, &label, value, errors),
            "song_ti" => fonts.song_ti = string(path, &label, value, errors),
            _ => errors.push(TemplateError::UnknownKey {
                path: path.to_path_buf(),
                section: "[fonts]",
                key: key.clone(),
                allowed: FONTS_KEYS,
            }),
        }
    }
    Some(fonts)
}

fn read_styles(path: &Path, value: &Value, errors: &mut Vec<TemplateError>) -> Option<TemplateStyles> {
    let table = as_table(path, "[styles]", value, errors)?;
    let mut styles = TemplateStyles::default();
    for (key, value) in table {
        match key.as_str() {
            "title" => styles.title = read_style(path, "[styles.title]", false, value, errors),
            "body" => styles.body = read_style(path, "[styles.body]", true, value, errors),
            "heading1" => {
                styles.heading1 = read_style(path, "[styles.heading1]", false, value, errors)
            }
            "heading2" => {
                styles.heading2 = read_style(path, "[styles.heading2]", false, value, errors)
            }
            "heading3" => {
                styles.heading3 = read_style(path, "[styles.heading3]", false, value, errors)
            }
            "heading4" => {
                styles.heading4 = read_style(path, "[styles.heading4]", false, value, errors)
            }
            "signature" => {
                styles.signature = read_style(path, "[styles.signature]", false, value, errors)
            }
            "date" => styles.date = read_style(path, "[styles.date]", false, value, errors),
            _ => errors.push(TemplateError::UnknownKey {
                path: path.to_path_buf(),
                section: "[styles]",
                key: key.clone(),
                allowed: STYLES_KEYS,
            }),
        }
    }
    Some(styles)
}

/// 读一个要素的样式节；`is_body` 决定允不允许 `indent_chars`（只有正文可调）。
fn read_style(
    path: &Path,
    section: &'static str,
    is_body: bool,
    value: &Value,
    errors: &mut Vec<TemplateError>,
) -> Option<TemplateStyle> {
    let table = as_table(path, section, value, errors)?;
    let allowed = if is_body { BODY_STYLE_KEYS } else { STYLE_KEYS };
    let mut style = TemplateStyle::default();
    for (key, value) in table {
        let label = format!("{section} {key}");
        match key.as_str() {
            "size_pt" => style.size_pt = number(path, &label, value, errors),
            "align" => style.align = align(path, &label, value, errors),
            "indent_chars" if is_body => style.indent_chars = number(path, &label, value, errors),
            _ => errors.push(TemplateError::UnknownKey {
                path: path.to_path_buf(),
                section,
                key: key.clone(),
                allowed,
            }),
        }
    }
    Some(style)
}

fn read_page_number(
    path: &Path,
    value: &Value,
    errors: &mut Vec<TemplateError>,
) -> Option<TemplatePageNumber> {
    let table = as_table(path, "[page_number]", value, errors)?;
    let mut page_number = TemplatePageNumber::default();
    for (key, value) in table {
        let label = format!("[page_number] {key}");
        match key.as_str() {
            "size_pt" => page_number.size_pt = number(path, &label, value, errors),
            "odd_align" => page_number.odd_align = align(path, &label, value, errors),
            "even_align" => page_number.even_align = align(path, &label, value, errors),
            "inset_chars" => page_number.inset_chars = number(path, &label, value, errors),
            "format" => page_number.format = string(path, &label, value, errors),
            "restart_per_section" => {
                page_number.restart_per_section = boolean(path, &label, value, errors)
            }
            _ => errors.push(TemplateError::UnknownKey {
                path: path.to_path_buf(),
                section: "[page_number]",
                key: key.clone(),
                allowed: PAGE_NUMBER_KEYS,
            }),
        }
    }
    Some(page_number)
}

/// 值必须是表；不是就报类型错并返回 `None`（这一节整体不读）。
fn as_table<'a>(
    path: &Path,
    label: &str,
    value: &'a Value,
    errors: &mut Vec<TemplateError>,
) -> Option<&'a Table> {
    match value.as_table() {
        Some(table) => Some(table),
        None => {
            errors.push(TemplateError::WrongType {
                path: path.to_path_buf(),
                key: label.to_string(),
                expected: "表",
                found: type_name(value),
            });
            None
        }
    }
}

/// 数值键：整数与浮点都接受（`28` 与 `28.0` 等价）。
fn number(path: &Path, key: &str, value: &Value, errors: &mut Vec<TemplateError>) -> Option<f64> {
    match value {
        Value::Integer(number) => Some(*number as f64),
        Value::Float(number) => Some(*number),
        other => {
            errors.push(TemplateError::WrongType {
                path: path.to_path_buf(),
                key: key.to_string(),
                expected: "数值",
                found: type_name(other),
            });
            None
        }
    }
}

fn boolean(path: &Path, key: &str, value: &Value, errors: &mut Vec<TemplateError>) -> Option<bool> {
    match value.as_bool() {
        Some(flag) => Some(flag),
        None => {
            errors.push(TemplateError::WrongType {
                path: path.to_path_buf(),
                key: key.to_string(),
                expected: "布尔值",
                found: type_name(value),
            });
            None
        }
    }
}

fn string(path: &Path, key: &str, value: &Value, errors: &mut Vec<TemplateError>) -> Option<String> {
    match value.as_str() {
        Some(text) => Some(text.to_string()),
        None => {
            errors.push(TemplateError::WrongType {
                path: path.to_path_buf(),
                key: key.to_string(),
                expected: "字符串",
                found: type_name(value),
            });
            None
        }
    }
}

/// 对齐字面量：英文小写，与 docx 的 `w:jc` 取值同形（界面层显示中文）。
fn align(path: &Path, key: &str, value: &Value, errors: &mut Vec<TemplateError>) -> Option<Align> {
    match value.as_str() {
        Some("left") => Some(Align::Left),
        Some("center") => Some(Align::Center),
        Some("right") => Some(Align::Right),
        Some("justify") => Some(Align::Justify),
        Some(other) => {
            errors.push(TemplateError::BadAlign {
                key: key.to_string(),
                value: other.to_string(),
            });
            None
        }
        None => {
            errors.push(TemplateError::WrongType {
                path: path.to_path_buf(),
                key: key.to_string(),
                expected: "字符串",
                found: type_name(value),
            });
            None
        }
    }
}

/// 区间校验。用 `>=` / `<=` 判通过：NaN 与无穷大两边都不成立，自然判越界。
fn check_range(label: &str, key: &str, value: Option<f64>, errors: &mut Vec<TemplateError>) {
    let spec = template_range(key).expect("范围表里应有该字段");
    let (min, max) = (spec.min, spec.max);
    let Some(value) = value else {
        return;
    };
    if value >= min && value <= max {
        return;
    }
    errors.push(TemplateError::OutOfRange {
        key: label.to_string(),
        value,
        min,
        max,
    });
}

/// 字体已安装：只查模板**显式给了**的角色（缺字段用 `FontSet` 的名字，S1.4 已查过）。
fn check_fonts(fonts: Option<&TemplateFonts>, errors: &mut Vec<TemplateError>) {
    let Some(fonts) = fonts else {
        return;
    };
    for (key, family) in [
        ("xiao_biao_song", &fonts.xiao_biao_song),
        ("fang_song", &fonts.fang_song),
        ("hei_ti", &fonts.hei_ti),
        ("kai_ti", &fonts.kai_ti),
        ("song_ti", &fonts.song_ti),
    ] {
        let Some(family) = family else {
            continue;
        };
        match dnx_font::is_installed(family) {
            Ok(true) => {}
            Ok(false) => errors.push(TemplateError::FontNotInstalled {
                key,
                family: family.clone(),
            }),
            Err(err) => errors.push(TemplateError::FontCheckFailed {
                key,
                family: family.clone(),
                reason: err.to_string(),
            }),
        }
    }
}

/// 覆盖一个要素的字号与对齐（缩进只在正文覆盖，见 [`to_spec`]）。
fn apply_style(target: &mut ElementStyle, source: &Option<TemplateStyle>) {
    if let Some(style) = source {
        if let Some(value) = style.size_pt {
            target.size_pt = value;
        }
        if let Some(value) = style.align {
            target.align = value;
        }
    }
}

/// 模板给了就用模板的，没给回落 `FontSet` 从字体文件读出的那条。
fn family(
    template: &Template,
    pick: impl Fn(&TemplateFonts) -> Option<String>,
    fallback: String,
) -> String {
    template
        .fonts
        .as_ref()
        .and_then(pick)
        .unwrap_or(fallback)
}

/// 把模板写回等价的 TOML 文本。
fn render(template: &Template) -> String {
    let mut out = String::new();

    if let Some(page) = &template.page {
        let mut body = String::new();
        push_number(&mut body, "margin_top_mm", page.margin_top_mm);
        push_number(&mut body, "margin_bottom_mm", page.margin_bottom_mm);
        push_number(&mut body, "margin_left_mm", page.margin_left_mm);
        push_number(&mut body, "margin_right_mm", page.margin_right_mm);
        push_number(&mut body, "footer_mm", page.footer_mm);
        push_number(&mut body, "line_pt", page.line_pt);
        push_section(&mut out, "[page]", &body);
    }

    if let Some(fonts) = &template.fonts {
        let mut body = String::new();
        push_string(&mut body, "xiao_biao_song", &fonts.xiao_biao_song);
        push_string(&mut body, "fang_song", &fonts.fang_song);
        push_string(&mut body, "hei_ti", &fonts.hei_ti);
        push_string(&mut body, "kai_ti", &fonts.kai_ti);
        push_string(&mut body, "song_ti", &fonts.song_ti);
        push_section(&mut out, "[fonts]", &body);
    }

    if let Some(styles) = &template.styles {
        for (name, style) in [
            ("title", &styles.title),
            ("body", &styles.body),
            ("heading1", &styles.heading1),
            ("heading2", &styles.heading2),
            ("heading3", &styles.heading3),
            ("heading4", &styles.heading4),
            ("signature", &styles.signature),
            ("date", &styles.date),
        ] {
            let Some(style) = style else {
                continue;
            };
            let mut body = String::new();
            push_number(&mut body, "size_pt", style.size_pt);
            push_align(&mut body, "align", style.align);
            if name == "body" {
                push_number(&mut body, "indent_chars", style.indent_chars);
            }
            push_section(&mut out, &format!("[styles.{name}]"), &body);
        }
    }

    if let Some(page_number) = &template.page_number {
        let mut body = String::new();
        push_number(&mut body, "size_pt", page_number.size_pt);
        push_align(&mut body, "odd_align", page_number.odd_align);
        push_align(&mut body, "even_align", page_number.even_align);
        push_number(&mut body, "inset_chars", page_number.inset_chars);
        push_string(&mut body, "format", &page_number.format);
        push_bool(
            &mut body,
            "restart_per_section",
            page_number.restart_per_section,
        );
        push_section(&mut out, "[page_number]", &body);
    }

    out
}

fn push_section(out: &mut String, name: &str, body: &str) {
    if !body.is_empty() {
        out.push_str(name);
        out.push('\n');
        out.push_str(body);
    }
}

fn push_number(out: &mut String, key: &str, value: Option<f64>) {
    if let Some(value) = value {
        out.push_str(&format!("{key} = {value}\n"));
    }
}

fn push_bool(out: &mut String, key: &str, value: Option<bool>) {
    if let Some(value) = value {
        out.push_str(&format!("{key} = {value}\n"));
    }
}

fn push_string(out: &mut String, key: &str, value: &Option<String>) {
    if let Some(value) = value {
        out.push_str(&format!("{key} = {}\n", toml_string(value)));
    }
}

fn push_align(out: &mut String, key: &str, value: Option<Align>) {
    if let Some(value) = value {
        out.push_str(&format!("{key} = \"{}\"\n", align_literal(value)));
    }
}

fn align_literal(align: Align) -> &'static str {
    match align {
        Align::Left => "left",
        Align::Center => "center",
        Align::Right => "right",
        Align::Justify => "justify",
    }
}

/// TOML 基本字符串：引号、反斜杠与控制字符要转义。
fn toml_string(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for ch in text.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            control if control.is_control() => {
                out.push_str(&format!("\\u{:04X}", control as u32));
            }
            other => out.push(other),
        }
    }
    out.push('"');
    out
}

/// 内置默认模板的名字被磁盘文件占用（纯代码内置，不允许同名文件）。
fn reserved_name(path: &Path) -> Option<TemplateError> {
    let stem = path.file_stem()?;
    if stem.to_str() == Some(BUILTIN_TEMPLATE) {
        return Some(TemplateError::ReservedName {
            path: path.to_path_buf(),
        });
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_fonts::fixtures;
    use std::path::PathBuf;

    const PATH: &str = "模板.toml";

    /// 角色位复用现有字体（本机不一定装小标宋），够测转换逻辑。
    fn fonts() -> FontSet {
        let mut config = fixtures().config.clone();
        config.ext_b = None;
        FontSet::load(&config).unwrap_or_else(|errors| panic!("字体应能加载：{errors:?}"))
    }

    fn parse(text: &str) -> Result<Template, Vec<TemplateError>> {
        parse_template(text, Path::new(PATH))
    }

    fn messages(errors: &[TemplateError]) -> Vec<String> {
        errors.iter().map(ToString::to_string).collect()
    }

    fn sample_path(name: &str) -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../samples/templates")
            .join(name)
    }

    #[test]
    fn a_full_template_converts_to_the_expected_spec() {
        let family = fixtures().cjk_name.clone();
        let template = parse(&format!(
            r#"
[page]
margin_top_mm = 30
margin_bottom_mm = 32
margin_left_mm = 25
margin_right_mm = 24
footer_mm = 20
line_pt = 26.5

[fonts]
xiao_biao_song = "{family}"
fang_song = "{family}"
hei_ti = "{family}"
kai_ti = "{family}"
song_ti = "{family}"

[styles.title]
size_pt = 20
align = "center"

[styles.body]
size_pt = 15
align = "justify"
indent_chars = 3

[styles.heading1]
size_pt = 15.5
align = "left"

[page_number]
size_pt = 13
odd_align = "center"
even_align = "right"
inset_chars = 2
format = "第 {{n}} 页"
"#,
        ))
        .unwrap_or_else(|errors| panic!("应能解析：{:?}", messages(&errors)));

        let (spec, families) = to_spec(&template, &fonts());
        assert_eq!(spec.page.margin_top_mm, 30.0);
        assert_eq!(spec.page.margin_bottom_mm, 32.0);
        assert_eq!(spec.page.margin_left_mm, 25.0);
        assert_eq!(spec.page.margin_right_mm, 24.0);
        assert_eq!(spec.page.footer_mm, 20.0);
        assert_eq!(spec.line_pt, 26.5);
        assert_eq!(spec.styles.title.size_pt, 20.0);
        assert_eq!(spec.styles.body.size_pt, 15.0);
        assert_eq!(spec.styles.body.align, Align::Justify);
        assert_eq!(spec.styles.body.first_line_indent_chars, 3.0);
        assert_eq!(spec.styles.heading1.size_pt, 15.5);
        assert_eq!(spec.styles.page_number.size_pt, 13.0);
        assert_eq!(spec.page_number.odd_align, Align::Center);
        assert_eq!(spec.page_number.even_align, Align::Right);
        assert_eq!(spec.page_number.inset_chars, 2.0);
        assert_eq!(spec.page_number.format, "第 {n} 页");
        assert_eq!(families.fang_song, family);
        assert_eq!(families.song_ti, family);
        // 白名单之外的字段保持 standard 值。
        assert_eq!(spec.page.width_mm, 210.0);
        assert_eq!(spec.page.header_mm, 15.0);
        assert_eq!(spec.page.gutter_mm, 0.0);
        assert_eq!(spec.rows_per_page, 22);
        assert!(spec.styles.heading3.bold, "三级标题的加粗不可调");
        assert_eq!(spec.styles.heading2.first_line_indent_chars, 0.0);
        assert_eq!(
            spec.styles.page_number.align,
            Align::Right,
            "页码要素的 align 不可调，对齐由奇偶对齐决定"
        );
    }

    #[test]
    fn an_empty_template_falls_back_to_the_standard_spec() {
        let (spec, families) = to_spec(&Template::default(), &fonts());
        assert_eq!(spec, Spec::standard(), "空模板应等于内置默认值");
        assert_eq!(families, fonts().families(), "字体应回落 FontSet 的名字");
    }

    #[test]
    fn fonts_fall_back_per_role() {
        let family = fixtures().cjk_name.clone();
        let template = parse(&format!("[fonts]\nfang_song = \"{family}\"\n"))
            .unwrap_or_else(|errors| panic!("应能解析：{:?}", messages(&errors)));
        let (spec, families) = to_spec(&template, &fonts());
        assert_eq!(families.fang_song, family, "给了的角色用模板的");
        assert_eq!(
            families.hei_ti,
            fonts().families().hei_ti,
            "没给的角色回落 FontSet 从字体文件读出的名字"
        );
        assert_eq!(spec, Spec::standard(), "字体不影响 Spec");
    }

    #[test]
    fn an_unknown_alignment_literal_is_rejected() {
        let errors = parse(
            r#"
[styles.body]
align = "middle"
"#,
        )
        .unwrap_err();
        let text = messages(&errors).join("\n");
        assert!(
            text.contains("middle") && text.contains("justify"),
            "消息要列出允许的取值：{text}"
        );
    }

    #[test]
    fn a_broken_toml_file_yields_a_single_error() {
        // 语法错只有一条：解析器给不出第二个位置。
        let errors = parse("[page\nline_pt = 30\n").unwrap_err();
        assert_eq!(errors.len(), 1, "{:?}", messages(&errors));
        assert!(
            messages(&errors)[0].contains("不是合法的 TOML"),
            "{:?}",
            messages(&errors)
        );
    }

    #[test]
    fn a_missing_template_file_is_reported_with_its_path() {
        let path = sample_path("这个模板不存在.toml");
        let errors = load_template(&path).unwrap_err();
        let text = messages(&errors).join("\n");
        assert!(
            text.contains("读不出模板文件") && text.contains("这个模板不存在.toml"),
            "{text}"
        );
    }

    #[test]
    fn the_illegal_samples_are_rejected() {
        // 样例与实现一起漂移就红：文件名说它非法，它就必须因为那个原因非法。
        for (name, needle) in [
            ("非法-行距越界.toml", "越界"),
            ("非法-边距和越界.toml", "左边距 + 右边距"),
            ("非法-白名单外键.toml", "gutter_mm"),
            ("非法-字体未安装.toml", "没有安装"),
        ] {
            let errors = load_template(&sample_path(name)).unwrap_err();
            let text = messages(&errors).join("\n");
            assert!(text.contains(needle), "{name} 应报「{needle}」：{text}");
        }
    }

    #[test]
    fn keys_outside_the_whitelist_are_rejected_at_every_level() {
        let errors = parse(
            r#"
grid = 1

[page]
margin_top_mm = 37
gutter_mm = 5

[styles.title]
indent_chars = 2
"#,
        )
        .unwrap_err();
        let text = messages(&errors).join("\n");
        assert_eq!(errors.len(), 3, "{text}");
        assert!(text.contains("[顶层]"), "{text}");
        assert!(text.contains("gutter_mm"), "{text}");
        assert!(
            text.contains("[styles.title]") && text.contains("indent_chars"),
            "非正文要素的缩进不在白名单里：{text}"
        );
    }

    #[test]
    fn wrong_types_are_rejected() {
        let errors = parse(
            r#"
[page]
line_pt = "28.8"
margin_top_mm = [37]

[fonts]
fang_song = 1

[styles.body]
align = 2
"#,
        )
        .unwrap_err();
        let text = messages(&errors).join("\n");
        assert_eq!(errors.len(), 4, "{text}");
        assert!(text.contains("[page] line_pt"), "{text}");
        assert!(text.contains("[page] margin_top_mm"), "{text}");
        assert!(text.contains("[fonts] fang_song"), "{text}");
        assert!(text.contains("[styles.body] align"), "{text}");
    }

    #[test]
    fn out_of_range_values_are_rejected_and_the_bounds_pass() {
        let errors = parse(
            r#"
[page]
line_pt = 999
margin_top_mm = -1

[styles.body]
size_pt = 5
indent_chars = 11

[page_number]
size_pt = 73
inset_chars = 11
"#,
        )
        .unwrap_err();
        assert_eq!(errors.len(), 6, "{:?}", messages(&errors));

        // 边界值全部合法（闭区间）。
        parse(
            r#"
[page]
line_pt = 10
margin_top_mm = 0
margin_right_mm = 100
footer_mm = 0

[styles.body]
size_pt = 6
indent_chars = 10

[page_number]
size_pt = 72
inset_chars = 0
"#,
        )
        .unwrap_or_else(|errors| panic!("边界值应通过：{:?}", messages(&errors)));
    }

    #[test]
    fn a_footer_beyond_the_range_also_breaks_the_relation() {
        // 页脚距最大 100、下边距最大 100，所以页脚距一旦越界必然同时违反
        // "页脚距 < 下边距"——两条一起报，不互相掩盖。
        let errors = parse(
            r#"
[page]
footer_mm = 101
"#,
        )
        .unwrap_err();
        let text = messages(&errors).join("\n");
        assert_eq!(errors.len(), 2, "{text}");
        assert!(text.contains("越界"), "{text}");
        assert!(text.contains("下边距"), "{text}");
    }

    #[test]
    fn nan_and_infinity_are_out_of_range() {
        // 只用不参与关系校验的两个字段：边距写 inf 还会连带触发"上 + 下 < 页高"。
        let errors = parse(
            r#"
[page]
line_pt = nan

[styles.body]
size_pt = inf
"#,
        )
        .unwrap_err();
        let text = messages(&errors).join("\n");
        assert_eq!(errors.len(), 2, "{text}");
        assert!(text.contains("[page] line_pt"), "{text}");
        assert!(text.contains("[styles.body] size_pt"), "{text}");
    }

    #[test]
    fn margin_relations_must_be_strictly_smaller() {
        // 页宽页高两条关系校验在**合法区间内触发不了**（两边距各最大 100，和最大 200，
        // 小于 A4 的 210 / 297），所以直接构造 `Template` 测关系逻辑本身。
        let template = Template {
            page: Some(TemplatePage {
                margin_left_mm: Some(150.0),
                margin_right_mm: Some(100.0),
                margin_top_mm: Some(200.0),
                margin_bottom_mm: Some(150.0),
                ..TemplatePage::default()
            }),
            ..Template::default()
        };
        let errors = validate_template(&template);
        let text = messages(&errors).join("\n");
        assert!(
            text.contains("左边距 + 右边距") && text.contains("页宽"),
            "{text}"
        );
        assert!(
            text.contains("上边距 + 下边距") && text.contains("页高"),
            "{text}"
        );

        // 页脚距 == 下边距：相等也报错（严格小于）。
        let errors = parse(
            r#"
[page]
footer_mm = 35
"#,
        )
        .unwrap_err();
        let text = messages(&errors).join("\n");
        assert!(text.contains("footer_mm") && text.contains("下边距"), "{text}");
    }

    #[test]
    fn relations_use_defaults_for_missing_fields() {
        // 只写左边距 100：右边距按默认 26 参与，126 < 210，通过。
        parse(
            r#"
[page]
margin_left_mm = 100
"#,
        )
        .unwrap_or_else(|errors| panic!("126 < 210 应通过：{:?}", messages(&errors)));

        // 只写左边距 190：右边距若被当成 0 就不报错，按默认值算是 216 ≥ 210。
        let errors = parse(
            r#"
[page]
margin_left_mm = 190
"#,
        )
        .unwrap_err();
        assert!(
            messages(&errors).join("\n").contains("左边距 + 右边距"),
            "{:?}",
            messages(&errors)
        );
    }

    #[test]
    fn page_number_format_needs_exactly_one_placeholder() {
        for format in ["— 1 —", "第 {n} 页 第 {n} 页", ""] {
            let errors = parse(&format!("[page_number]\nformat = \"{format}\"\n")).unwrap_err();
            assert!(
                messages(&errors).join("\n").contains("恰好含一个"),
                "{format:?} 应报错：{:?}",
                messages(&errors)
            );
        }
        parse("[page_number]\nformat = \"— {n} —\"\n")
            .unwrap_or_else(|errors| panic!("一个占位应通过：{:?}", messages(&errors)));
    }

    #[test]
    fn fonts_must_be_installed() {
        let errors = parse(
            r#"
[fonts]
fang_song = "这个字体一定不存在XYZ"
"#,
        )
        .unwrap_err();
        let text = messages(&errors).join("\n");
        assert!(text.contains("没有安装"), "{text}");

        let family = fixtures().cjk_name.clone();
        parse(&format!("[fonts]\nfang_song = \"{family}\"\n"))
            .unwrap_or_else(|errors| panic!("本机装了 {family}：{:?}", messages(&errors)));
    }

    #[test]
    fn an_overlong_name_is_not_installed_rather_than_a_failed_check() {
        // 判据是注册显示名（Word 字体表口径）：超长名字不会被"截断后去问 GDI"撞上假阳性，
        // 它只是不在注册显示名里——按未安装报，不按"检测本身失败"报。
        let family = "超长字体名".repeat(10);
        let errors = parse(&format!("[fonts]\nfang_song = \"{family}\"\n")).unwrap_err();
        let text = messages(&errors).join("\n");
        assert!(text.contains("没有安装"), "{text}");
        assert!(!text.contains("检测本身失败"), "{text}");
    }

    #[test]
    fn the_builtin_template_name_is_reserved() {
        let path = Path::new("标准公文.toml");
        let errors = load_template(path).unwrap_err();
        assert!(
            messages(&errors).join("\n").contains("标准公文"),
            "{:?}",
            messages(&errors)
        );

        let errors = save_template(path, &Template::default()).unwrap_err();
        assert!(
            messages(&errors).join("\n").contains("标准公文"),
            "{:?}",
            messages(&errors)
        );
        assert!(!path.exists(), "保留名不该被写盘");
    }

    #[test]
    fn every_problem_is_reported_in_one_pass() {
        let errors = parse(
            r#"
[page]
line_pt = 999
footer_mm = 40

[styles.title]
bold = true
"#,
        )
        .unwrap_err();
        let text = messages(&errors).join("\n");
        assert_eq!(errors.len(), 3, "{text}");
        assert!(text.contains("越界"), "{text}");
        assert!(text.contains("下边距"), "{text}");
        assert!(text.contains("bold"), "{text}");
    }

    #[test]
    fn a_template_that_fails_validation_is_not_written() {
        let dir = std::env::temp_dir().join("dnx-doc-template-rejected");
        std::fs::create_dir_all(&dir).expect("应能建临时目录");
        let path = dir.join("不该出现.toml");
        let _ = std::fs::remove_file(&path);

        let template = Template {
            page: Some(TemplatePage {
                line_pt: Some(999.0),
                ..TemplatePage::default()
            }),
            ..Template::default()
        };
        let errors = save_template(&path, &template).unwrap_err();
        assert!(
            messages(&errors).join("\n").contains("越界"),
            "{:?}",
            messages(&errors)
        );
        assert!(!path.exists(), "校验不通过不写盘：{}", path.display());
    }

    #[test]
    fn a_saved_template_loads_back() {
        let dir = std::env::temp_dir().join("dnx-doc-template-round-trip");
        std::fs::create_dir_all(&dir).expect("应能建临时目录");
        let path = dir.join("往返.toml");
        let _ = std::fs::remove_file(&path);

        let family = fixtures().cjk_name.clone();
        let template = parse(&format!(
            r#"
[page]
margin_top_mm = 30
line_pt = 26.5

[fonts]
fang_song = "{family}"

[styles.body]
size_pt = 15
align = "justify"
indent_chars = 3

[page_number]
format = "第 {{n}} 页"
restart_per_section = true
"#,
        ))
        .unwrap_or_else(|errors| panic!("应能解析：{:?}", messages(&errors)));

        let (spec, _) = to_spec(&template, &fonts());
        assert!(spec.page_number.restart_per_section, "模板应开启分节重编页");

        save_template(&path, &template).unwrap_or_else(|errors| {
            panic!("应能保存：{:?}", messages(&errors));
        });
        let reloaded = load_template(&path).unwrap_or_else(|errors| {
            panic!("应能读回：{:?}", messages(&errors));
        });
        assert_eq!(reloaded, template, "写出的 TOML 应读回同一个模板");
    }

    #[test]
    fn restart_per_section_rejects_non_boolean() {
        let errors = parse(
            r#"
[page_number]
restart_per_section = "yes"
"#,
        )
        .unwrap_err();
        assert!(
            messages(&errors)
                .iter()
                .any(|m| m.contains("restart_per_section") && m.contains("布尔值")),
            "{errors:?}"
        );
    }

    #[test]
    fn the_sample_template_loads_and_overrides_line_and_margins() {
        let path = sample_path("内部稿.toml");
        let template = load_template(&path).unwrap_or_else(|errors| {
            panic!("样例应能加载：{:?}", messages(&errors));
        });
        let (spec, _) = to_spec(&template, &fonts());
        assert_eq!(spec.line_pt, 30.0, "样例改了行距");
        assert_eq!(spec.page.margin_top_mm, 40.0, "样例改了上边距");
        assert_eq!(spec.page.margin_bottom_mm, 38.0, "样例改了下边距");
        // 页脚距必须仍小于下边距。
        assert!(spec.page.footer_mm < spec.page.margin_bottom_mm);
    }


    #[test]
    fn the_range_table_covers_all_whitelisted_numeric_fields_and_shares_validation_bounds() {
        assert_eq!(TEMPLATE_RANGES.len(), 17, "白名单共 17 个数值字段");
        for spec in TEMPLATE_RANGES {
            let default = template_range_default(spec.key).expect("表里的字段都有默认值");
            assert!(
                default >= spec.min && default <= spec.max,
                "{} 的默认值 {default} 应在 [{}, {}] 内",
                spec.label, spec.min, spec.max
            );
        }
        assert_eq!(
            template_range_default("margin_top_mm"),
            Some(Spec::standard().page.margin_top_mm)
        );
        assert_eq!(
            template_range_default("styles.body.indent_chars"),
            Some(Spec::standard().styles.body.first_line_indent_chars)
        );
    }
}
