//! S1.1 探针：7 个变体，每个隔离一个变量。
//!
//! | 变体 | 行距 | 内容 | 检验 |
//! |---|---|---|---|
//! | v1 基线 | exact 576 | 66 段 × 26 字 | 22 行/页 |
//! | v2 行距 578 | exact 578 | 同上 | 576 与 578 是否都 22 行 |
//! | v3 负对照 | exact 700 | 同上 | 测量方法是否有效（应明显不是 22 行） |
//! | v4 容量探测 | exact 576 | 22 段，长度 26/27/28/29 混合 | 每行到底放几个字 |
//! | v5 标题 22 磅 | exact 576 | 3 段 22 磅小标宋 | 是否被裁切 |
//! | v6 标题 22 磅 | atLeast 576 | 同上 | 不裁切的代价 |
//! | v7 无固定行距 | auto | 同 v1 | 对照：行数变成多少 |
//!
//! **字体名不再写死**（2026-12-25 起）：角色 → 注册显示名由 `FontSet::families()` 从
//! 字体配置给出，与导出走同一条路。

use std::fs;
use std::io;
use std::path::Path;

use dnx_core::{Align, FontFamilies, FontRole, SectionKind, Spec};
use dnx_docx::body::{LineRule, ParaProps, Paragraph, RunProps};
use dnx_docx::footer::{Footer, FooterIndent};
use dnx_docx::package::{Docx, DocxSection};
use dnx_docx::page::PageSetup;
use dnx_docx::styles::DocDefaults;

/// 填充用全角字，循环取用。
const FILLER: &[char] = &[
    '一', '二', '三', '四', '五', '六', '七', '八', '九', '十', '甲', '乙', '丙', '丁', '戊', '己',
    '庚', '辛', '壬', '癸', '子', '丑', '寅', '卯', '辰', '巳', '午', '未', '申', '酉', '戌', '亥',
];

/// 一个变体。
struct Variant {
    /// 输出文件名（不含目录）。
    name: &'static str,
    /// 行距（twips）与规则。
    line: (i32, LineRule),
    /// 段落对齐。
    align: Align,
    /// 每段的（文本, 字号半磅, 字体角色）。
    paragraphs: Vec<(String, i32, FontRole)>,
}

/// 写出全部变体。`families` 是写进 docx 的五个注册显示名。
pub fn write_all(dir: &Path, families: &FontFamilies) -> io::Result<()> {
    fs::create_dir_all(dir)?;
    let spec = Spec::standard();
    println!("写入目录：{}", dir.display());
    println!("{:<22} {:<14} {:<8} 说明", "文件", "行距", "段落数");

    for variant in variants(&spec) {
        let docx = build(&spec, &variant, families);
        let path = dir.join(format!("{}.docx", variant.name));
        fs::write(&path, docx.to_package().to_zip())?;
        println!(
            "{:<22} {:<14} {:<8} {}",
            format!("{}.docx", variant.name),
            format!("{} {}", variant.line.0, variant.line.1.as_str()),
            variant.paragraphs.len(),
            describe(variant.name),
        );
    }
    Ok(())
}

fn describe(name: &str) -> &'static str {
    match name {
        "v1-baseline" => "基线：期望 22 行/页，66 行 → 3 页",
        "v2-line-578" => "行距 578 对照",
        "v3-line-700" => "负对照：应明显不是 22 行",
        "v4-capacity" => "每行容量探测：26/27/28/29 字",
        "v5-title-exact" => "22 磅标题 + exact：是否裁切",
        "v6-title-atleast" => "22 磅标题 + atLeast：不裁切的代价",
        "v7-line-auto" => "无固定行距对照",
        _ => "",
    }
}

fn variants(spec: &Spec) -> Vec<Variant> {
    let body_size = (spec.styles.body.size_pt * 2.0) as i32;
    let title_size = (spec.styles.title.size_pt * 2.0) as i32;
    let baseline_line = spec.docx_line_twips();

    let body_lines = |count: usize, len: usize| -> Vec<(String, i32, FontRole)> {
        (1..=count)
            .map(|i| (line_text(i, len), body_size, FontRole::FangSong))
            .collect()
    };

    vec![
        Variant {
            name: "v1-baseline",
            line: (baseline_line, LineRule::Exact),
            align: Align::Justify,
            paragraphs: body_lines(66, 26),
        },
        Variant {
            name: "v2-line-578",
            line: (578, LineRule::Exact),
            align: Align::Justify,
            paragraphs: body_lines(66, 26),
        },
        Variant {
            name: "v3-line-700",
            line: (700, LineRule::Exact),
            align: Align::Justify,
            paragraphs: body_lines(66, 26),
        },
        Variant {
            name: "v4-capacity",
            line: (baseline_line, LineRule::Exact),
            align: Align::Justify,
            paragraphs: (1..=22)
                .map(|i| (line_text(i, 26 + (i - 1) % 4), body_size, FontRole::FangSong))
                .collect(),
        },
        Variant {
            name: "v5-title-exact",
            line: (baseline_line, LineRule::Exact),
            align: Align::Center,
            paragraphs: (1..=3)
                .map(|i| {
                    (
                        line_text(i, 10),
                        title_size,
                        FontRole::XiaoBiaoSong,
                    )
                })
                .collect(),
        },
        Variant {
            name: "v6-title-atleast",
            line: (baseline_line, LineRule::AtLeast),
            align: Align::Center,
            paragraphs: (1..=3)
                .map(|i| {
                    (
                        line_text(i, 10),
                        title_size,
                        FontRole::XiaoBiaoSong,
                    )
                })
                .collect(),
        },
        Variant {
            name: "v7-line-auto",
            line: (240, LineRule::Auto),
            align: Align::Justify,
            paragraphs: body_lines(66, 26),
        },
    ]
}

fn build(spec: &Spec, variant: &Variant, families: &FontFamilies) -> Docx {
    let paragraphs = variant
        .paragraphs
        .iter()
        .map(|(text, size_half_pt, role)| {
            Paragraph::simple(
                text,
                RunProps::new(families.get(*role), *size_half_pt),
                ParaProps {
                    line: Some(variant.line),
                    first_line_chars: None,
                    align: Some(variant.align),
                },
            )
        })
        .collect();

    let page_number = &spec.page_number;
    // "空一字"：字符单位是 1/100 字符，取值来自 Spec，不在探针里写死
    let inset = (page_number.inset_chars * 100.0).round() as u32;
    let make_footer = |align: Align, indent: FooterIndent| Footer {
        align,
        indent,
        font: families.song_ti.clone(),
        size_half_pt: (spec.styles.page_number.size_pt * 2.0) as i32,
        format: page_number.format.clone(),
    };

    Docx {
        page: PageSetup::from_spec(spec),
        defaults: DocDefaults {
            font: families.fang_song.clone(),
            size_half_pt: (spec.styles.body.size_pt * 2.0) as i32,
        },
        sections: vec![DocxSection {
            paragraphs,
            kind: SectionKind::Body,
            restart_page_numbering: false,
        }],
        footers: Some((
            make_footer(page_number.odd_align, FooterIndent::Right(inset)),
            make_footer(page_number.even_align, FooterIndent::Left(inset)),
        )),
        links: Vec::new(),
    }
}

/// 一行探针文本：前两个字符是全角两位行号，便于人工核对每页行数。
fn line_text(index: usize, len: usize) -> String {
    let mut text = String::with_capacity(len);
    text.push(fullwidth_digit(index / 10 % 10));
    text.push(fullwidth_digit(index % 10));
    for i in 0..len.saturating_sub(2) {
        text.push(FILLER[(index + i) % FILLER.len()]);
    }
    text
}

fn fullwidth_digit(digit: usize) -> char {
    char::from_u32('０' as u32 + digit as u32).expect("全角数字在 BMP 内")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 假字体名：探针只验证"名字从 `FontFamilies` 来"，不依赖本机装了哪套字体。
    fn families() -> FontFamilies {
        FontFamilies {
            xiao_biao_song: "小标宋假名".to_string(),
            fang_song: "仿宋假名".to_string(),
            hei_ti: "黑体假名".to_string(),
            kai_ti: "楷体假名".to_string(),
            song_ti: "宋体假名".to_string(),
        }
    }

    #[test]
    fn line_text_has_requested_length_and_leading_number() {
        let text = line_text(7, 26);
        assert_eq!(text.chars().count(), 26);
        assert!(text.starts_with("０７"));
        // 全部是全角字符，才能各占一个自然字宽
        assert!(text.chars().all(|c| c as u32 > 0x2E80));
    }

    #[test]
    fn seven_variants_are_generated() {
        let spec = Spec::standard();
        let variants = variants(&spec);
        assert_eq!(variants.len(), 7);
        assert_eq!(variants[0].name, "v1-baseline");
        assert_eq!(variants[0].paragraphs.len(), 66);
        assert_eq!(variants[0].line, (576, LineRule::Exact));
    }

    #[test]
    fn capacity_variant_mixes_four_lengths() {
        let spec = Spec::standard();
        let variants = variants(&spec);
        let capacity = &variants[3];
        let lengths: Vec<usize> = capacity
            .paragraphs
            .iter()
            .map(|(t, _, _)| t.chars().count())
            .collect();
        assert_eq!(lengths[0], 26);
        assert_eq!(lengths[1], 27);
        assert_eq!(lengths[2], 28);
        assert_eq!(lengths[3], 29);
    }

    #[test]
    fn negative_control_uses_a_much_larger_line_pitch() {
        let spec = Spec::standard();
        let variants = variants(&spec);
        assert_eq!(variants[2].line, (700, LineRule::Exact));
    }

    #[test]
    fn font_names_come_from_the_families_argument() {
        let spec = Spec::standard();
        let package = build(&spec, &variants(&spec)[0], &families()).to_package();
        let document = String::from_utf8(package.part("word/document.xml").unwrap().to_vec()).unwrap();
        let styles = String::from_utf8(package.part("word/styles.xml").unwrap().to_vec()).unwrap();
        let odd = String::from_utf8(package.part("word/footer1.xml").unwrap().to_vec()).unwrap();
        assert!(document.contains(r#"w:eastAsia="仿宋假名""#), "正文用仿宋角色");
        assert!(styles.contains(r#"w:eastAsia="仿宋假名""#), "docDefaults 用正文字体");
        assert!(odd.contains(r#"w:eastAsia="宋体假名""#), "页码用宋体角色");
    }

    #[test]
    fn the_title_variants_use_the_xiao_biao_song_role() {
        let spec = Spec::standard();
        let package = build(&spec, &variants(&spec)[4], &families()).to_package();
        let document = String::from_utf8(package.part("word/document.xml").unwrap().to_vec()).unwrap();
        assert!(document.contains(r#"w:eastAsia="小标宋假名""#));
    }

    #[test]
    fn footer_inset_comes_from_spec() {
        // 页码"空一字"来自 Spec 的 inset_chars，不在探针里写死
        let spec = Spec::standard();
        assert_eq!(spec.page_number.inset_chars, 1.0);
        let package = build(&spec, &variants(&spec)[0], &families()).to_package();
        let odd = String::from_utf8(package.part("word/footer1.xml").unwrap().to_vec()).unwrap();
        let even = String::from_utf8(package.part("word/footer2.xml").unwrap().to_vec()).unwrap();
        assert!(odd.contains(r#"<w:ind w:rightChars="100"/>"#));
        assert!(even.contains(r#"<w:ind w:leftChars="100"/>"#));
    }
}
