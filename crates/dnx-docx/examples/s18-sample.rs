//! S1.8 语义层抽样：手写 `Document` fixture → docx，供 Word 16.0 人工抽查。
//!
//! 用法：`cargo run -p dnx-docx --example s18-sample -- out/s18`
//!
//! 这里**不经过 `dnx-doc`**：编号（`一、` / `（一）` / `附件1`）与分节都按
//! `dnx-doc::number` 的口径手写，字体名手写注册显示名。S1.11 接上端到端后，
//! 这两处都由上游给出，抽样只保留版式与块类型的覆盖面。

use std::env;
use std::error::Error;
use std::fs;
use std::path::PathBuf;

use dnx_core::{
    Block, Document, FontFamilies, HeadingLevel, Meta, Run, Section, SectionKind, Span, Spec,
};
use dnx_docx::render;

/// 五个角色的**注册显示名**（公文版式规范 §5.1，2026-12-24 已装齐）。
///
/// S1.11 起由 `dnx-font` 统一给出（`FontSet::families()`），这里手写只为抽查。
const XIAO_BIAO_SONG: &str = "方正小标宋简体";
const FANG_SONG: &str = "仿宋_GB2312";
const HEI_TI: &str = "黑体";
const KAI_TI: &str = "楷体_GB2312";
const SONG_TI: &str = "宋体";

/// 填充用全角字，循环取用。
const FILLER: &[char] = &[
    '一', '二', '三', '四', '五', '六', '七', '八', '九', '十', '甲', '乙', '丙', '丁', '戊', '己',
    '庚', '辛', '壬', '癸', '子', '丑', '寅', '卯', '辰', '巳', '午', '未', '申', '酉', '戌', '亥',
];

/// 行数核对用填充段数（3 页正文）。
const FILLER_LINES: usize = 66;

fn main() -> Result<(), Box<dyn Error>> {
    let dir = PathBuf::from(env::args().nth(1).unwrap_or_else(|| "out/s18".to_string()));
    fs::create_dir_all(&dir)?;

    let document = document();
    let meta = meta();
    let spec = Spec::standard();
    let fonts = FontFamilies {
        xiao_biao_song: XIAO_BIAO_SONG.to_string(),
        fang_song: FANG_SONG.to_string(),
        hei_ti: HEI_TI.to_string(),
        kai_ti: KAI_TI.to_string(),
        song_ti: SONG_TI.to_string(),
    };

    let docx = render(&document, &meta, &spec, &fonts)?;
    let path = dir.join("s18-sample.docx");
    fs::write(&path, docx.to_package().to_zip())?;

    println!("已写出 {}", path.display());
    println!(
        "节数 {}（正文 1 + 附件 {}），外部关系 {}",
        docx.sections.len(),
        docx.sections.len() - 1,
        docx.links.len()
    );
    println!("Word 16.0 人工抽查清单：");
    println!("  1. 填充段每页 22 行（每段一行，行首是全角行号）");
    println!("  2. 公文标题二号小标宋居中；四级标题字体与编号");
    println!("  3. 奇数页页码居右、偶数页居左，空一字，格式「— n —」");
    println!("  4. 附件从新页开始，页码连续（restart_per_section = false）");
    println!("  5. 落款：正文末空两行，再署名与成文日期，右对齐");
    println!("  6. 列表前缀「● 」与「1. 」，无自动编号");
    println!("  7. 行内加粗 / 斜体 / 段内换行 / 超链接可点");
    Ok(())
}

fn meta() -> Meta {
    Meta {
        doc_id: "s18-sample".to_string(),
        title: "关于开展二〇二六年度工作总结的通知".to_string(),
        signature: Some("某某市某某局".to_string()),
        date: Some("2026年12月25日".to_string()),
    }
}

fn document() -> Document {
    Document {
        sections: vec![
            Section {
                kind: SectionKind::Body,
                blocks: body_blocks(),
            },
            Section {
                kind: SectionKind::Attachment,
                blocks: attachment_blocks(),
            },
        ],
    }
}

fn body_blocks() -> Vec<Block> {
    let mut blocks = vec![
        heading(HeadingLevel::H1, "一、", "总体要求"),
        paragraph(vec![run(
            "各地区、各部门要认真贯彻执行本通知要求，结合实际抓好落实，确保年度工作总结按时完成。",
        )]),
        paragraph(vec![
            run("本通知的"),
            bold("重点内容"),
            run("与"),
            italic("时间安排"),
            run("见"),
            link("工作要点", "https://example.com/guide"),
            run("，请及时查阅。\n如有疑问，请与市局办公室联系。"),
        ]),
        heading(HeadingLevel::H2, "（一）", "组织领导"),
        paragraph(vec![run("各单位主要负责同志要亲自抓、负总责，明确分管领导与具体承办人员。")]),
        heading(HeadingLevel::H3, "1.", "制定方案"),
        paragraph(vec![run("结合本单位实际制定工作方案，明确任务分工与进度安排。")]),
        heading(HeadingLevel::H4, "（1）", "时间安排"),
        paragraph(vec![run("请于二〇二七年一月十五日前完成总结并报送市局办公室。")]),
        list(
            false,
            vec![
                vec![run("总结材料一式两份")],
                vec![run("电子版同步报送")],
                vec![run("涉密内容按有关规定办理")],
            ],
        ),
        list(
            true,
            vec![
                vec![run("梳理年度重点工作")],
                vec![run("汇总数据与典型做法")],
                vec![run("形成总结报告")],
            ],
        ),
        heading(HeadingLevel::H1, "二、", "行数核对填充段"),
    ];
    blocks.extend((1..=FILLER_LINES).map(filler_line));
    blocks
}

fn attachment_blocks() -> Vec<Block> {
    vec![
        // 附件节标题：语义层按两段输出（`附件1` + 标题文字）
        heading(HeadingLevel::H1, "附件1", "年度工作总结提纲"),
        paragraph(vec![run("请按下列提纲组织材料，条目可结合实际适当增减。")]),
        heading(HeadingLevel::H2, "（一）", "主要工作与成效"),
        paragraph(vec![run("概述本年度完成的主要工作、取得的主要成效与亮点做法。")]),
        list(
            true,
            vec![vec![run("工作完成情况")], vec![run("主要成效与经验")]],
        ),
    ]
}

// ---- fixture 构造 ----

fn span() -> Span {
    Span { start: 0, end: 0 }
}

fn run(text: &str) -> Run {
    Run {
        text: text.to_string(),
        bold: false,
        italic: false,
        link: None,
    }
}

fn bold(text: &str) -> Run {
    Run {
        bold: true,
        ..run(text)
    }
}

fn italic(text: &str) -> Run {
    Run {
        italic: true,
        ..run(text)
    }
}

fn link(text: &str, url: &str) -> Run {
    Run {
        link: Some(url.to_string()),
        ..run(text)
    }
}

fn heading(level: HeadingLevel, number: &str, text: &str) -> Block {
    Block::Heading {
        level,
        number: number.to_string(),
        text: text.to_string(),
        span: span(),
    }
}

fn paragraph(runs: Vec<Run>) -> Block {
    Block::Paragraph { runs, span: span() }
}

fn list(ordered: bool, items: Vec<Vec<Run>>) -> Block {
    Block::List {
        ordered,
        items,
        span: span(),
    }
}

/// 一行填充段：24 个全角字，前两个字符是全角两位行号，便于人工核对每页行数。
///
/// 24 字是"一行"的保证：正文首行缩进 2 字符，版心宽 442.2 磅，16 磅全角字 24 个
/// （384 磅）+ 缩进 32 磅 = 416 磅，仍在一行内；26 字（416 + 32 = 448 磅）会折行。
fn filler_line(index: usize) -> Block {
    let mut text = String::new();
    text.push(fullwidth_digit(index / 10 % 10));
    text.push(fullwidth_digit(index % 10));
    for i in 0..22 {
        text.push(FILLER[(index + i) % FILLER.len()]);
    }
    paragraph(vec![run(&text)])
}

fn fullwidth_digit(digit: usize) -> char {
    char::from_u32('０' as u32 + digit as u32).expect("全角数字在 BMP 内")
}
