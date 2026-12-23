//! 自动编号：一、（一）、1.、（1），以及附件节标题的"附件N"。
//!
//! 规格出处：`docs/长期/公文版式规范.md` §5.3 / §9、`docs/长期/核心管线.md` §4.4。
//! 编号体系不可由模板调整（ADR-0018），契约层也没有存它的地方，所以四个字符串
//! 硬编码在这里——版式规范是唯一的权威。

use dnx_core::{Block, Document, HeadingLevel, Section, SectionKind};

/// 把 `Document` 里每个标题的 `number` 填上。
///
/// **调用方必须先确认没有 error 级诊断**（C-36）：跳级在校验期已经是 error，这里
/// 不做校验，遇到跳级时行为确定（当前层级从 1 起、下级清零），不 panic。
pub fn number(document: &mut Document) {
    let mut attachments = 0usize;
    for section in &mut document.sections {
        if section.kind == SectionKind::Attachment {
            attachments += 1;
        }
        number_section(section, attachments);
    }
}

/// 一节内的编号。计数器是这一节自己的，跨节不串号。
fn number_section(section: &mut Section, attachment: usize) {
    let mut counters = [0usize; 4];
    let mut previous: Option<usize> = None;
    // 附件节的**第一个 `#`** 是节标题，写"附件N"，不占编号计数器。
    let mut title_pending = section.kind == SectionKind::Attachment;

    for block in &mut section.blocks {
        let Block::Heading {
            level, number, ..
        } = block
        else {
            continue;
        };
        if title_pending && *level == HeadingLevel::H1 {
            *number = format!("附件{attachment}");
            title_pending = false;
            continue;
        }

        let index = level_index(*level);
        // 往下跳级：当前层级从 1 起，不接着更早的计数（跳级本身在校验期是 error）。
        if previous.is_some_and(|prev| index > prev + 1) {
            counters[index] = 0;
        }
        counters[index] += 1;
        for counter in counters.iter_mut().skip(index + 1) {
            *counter = 0;
        }
        previous = Some(index);
        *number = format_number(*level, counters[index]);
    }
}

/// 层级在计数器数组里的下标。校验层也用它比较相邻标题。
pub(crate) fn level_index(level: HeadingLevel) -> usize {
    match level {
        HeadingLevel::H1 => 0,
        HeadingLevel::H2 => 1,
        HeadingLevel::H3 => 2,
        HeadingLevel::H4 => 3,
    }
}

/// 四个编号字符串，标点按字节级写法：全角顿号、全角括号、半角句点。
fn format_number(level: HeadingLevel, n: usize) -> String {
    match level {
        HeadingLevel::H1 => format!("{}、", chinese_number(n)),
        HeadingLevel::H2 => format!("（{}）", chinese_number(n)),
        HeadingLevel::H3 => format!("{n}."),
        HeadingLevel::H4 => format!("（{n}）"),
    }
}

/// 汉字数字（1 ~ 9999）：`一`、`十`、`十一`、`二十`、`二十一`、`一百零一`。
///
/// 最高位是"一十"时省掉"一"：10 是"十"不是"一十"，20 是"二十"。
///
/// 超过 9999 直接 panic——公文不会有这个量级的同级标题，与 `dnx-font` 的
/// `.expect("加载时已验证该 face 可解析")` 同类：内部不变量被破坏就是 bug。
fn chinese_number(n: usize) -> String {
    assert!(
        (1..=9999).contains(&n),
        "同级标题序号 {n} 超出汉字数字支持范围（1~9999）"
    );
    const DIGITS: [char; 10] = ['零', '一', '二', '三', '四', '五', '六', '七', '八', '九'];
    const UNITS: [&str; 4] = ["", "十", "百", "千"];

    let mut out = String::new();
    let mut started = false;
    let mut zero_pending = false;
    for position in (0..4).rev() {
        let digit = (n / 10usize.pow(position as u32)) % 10;
        if digit == 0 {
            if started {
                zero_pending = true;
            }
            continue;
        }
        if zero_pending {
            out.push(DIGITS[0]);
            zero_pending = false;
        }
        if !(digit == 1 && position == 1 && !started) {
            out.push(DIGITS[digit]);
        }
        out.push_str(UNITS[position]);
        started = true;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parse::parse;

    /// 解析正文并编号，返回每节的标题编号序列。
    fn numbers(markdown: &str) -> Vec<Vec<String>> {
        let mut document = parse(markdown).unwrap_or_else(|err| panic!("{markdown:?} 应能解析：{err}"));
        number(&mut document);
        document
            .sections
            .iter()
            .map(|section| {
                section
                    .blocks
                    .iter()
                    .filter_map(|block| match block {
                        Block::Heading { number, .. } => Some(number.clone()),
                        _ => None,
                    })
                    .collect()
            })
            .collect()
    }

    #[test]
    fn four_levels_get_their_own_punctuation() {
        let numbers = numbers("# 一级\n\n## 二级\n\n### 三级\n\n#### 四级\n");
        assert_eq!(numbers[0], vec!["一、", "（一）", "1.", "（1）"]);
    }

    #[test]
    fn counters_advance_and_reset_deeper_levels() {
        let numbers = numbers("# 甲\n\n## 乙\n\n## 丙\n\n# 丁\n\n## 戊\n");
        assert_eq!(numbers[0], vec!["一、", "（一）", "（二）", "二、", "（一）"]);
    }

    #[test]
    fn each_section_counts_from_one() {
        // 正文节与附件节各自从一开始，跨节不串号。
        let numbers = numbers("# 甲\n\n## 乙\n\n---\n\n# 附件标题\n\n## 附件里的二级\n");
        assert_eq!(numbers[0], vec!["一、", "（一）"]);
        assert_eq!(numbers[1], vec!["附件1", "（一）"]);
    }

    #[test]
    fn attachment_titles_count_up_across_sections() {
        let numbers = numbers("正文\n\n---\n\n# 第一份\n\n---\n\n# 第二份\n");
        assert_eq!(numbers[1], vec!["附件1"]);
        assert_eq!(numbers[2], vec!["附件2"]);
    }

    #[test]
    fn headings_after_the_attachment_title_restart_inside_the_section() {
        let numbers = numbers("正文\n\n---\n\n# 附件标题\n\n# 附件里的一级\n\n## 附件里的二级\n");
        assert_eq!(numbers[1], vec!["附件1", "一、", "（一）"]);
    }

    #[test]
    fn the_attachment_title_need_not_be_the_first_block() {
        // C-25 说的是"分节符之后的 `#`"，不要求它是该节的第一个块。
        let numbers = numbers("正文\n\n---\n\n说明性文字\n\n# 附件标题\n");
        assert_eq!(numbers[1], vec!["附件1"]);
    }

    #[test]
    fn attachment_first_h1_is_still_numbered_attachment_even_after_stray_h2() {
        // 即使附件节开头误写了 `##`（校验期会报跳级），首个 `#` 仍应按节标题编为"附件1"。
        let numbers = numbers("正文\n\n---\n\n## 误写二级\n\n# 附件标题\n");
        assert_eq!(numbers[1], vec!["（一）", "附件1"]);
    }

    #[test]
    fn a_jump_down_restarts_that_level_instead_of_panicking() {
        // 跳级在校验期是 error；这里只保证编号行为确定，不 panic。
        let numbers = numbers("# 甲\n\n### 丙\n");
        assert_eq!(numbers[0], vec!["一、", "1."]);
    }

    #[test]
    fn chinese_numerals_follow_the_usual_rules() {
        for (n, expected) in [
            (1, "一"),
            (9, "九"),
            (10, "十"),
            (11, "十一"),
            (19, "十九"),
            (20, "二十"),
            (21, "二十一"),
            (99, "九十九"),
            (100, "一百"),
            (101, "一百零一"),
            (110, "一百一十"),
            (999, "九百九十九"),
            (1000, "一千"),
            (1001, "一千零一"),
            (1010, "一千零一十"),
            (9999, "九千九百九十九"),
        ] {
            assert_eq!(chinese_number(n), expected, "{n}");
        }
    }

    #[test]
    fn arabic_levels_pass_ten_without_chinese_numerals() {
        let mut markdown = String::from("# 甲\n");
        for _ in 0..11 {
            markdown.push_str("\n### 三级\n");
        }
        let numbers = numbers(&markdown);
        assert_eq!(numbers[0][1], "1.");
        assert_eq!(numbers[0][10], "10.");
        assert_eq!(numbers[0][11], "11.");
    }
}
