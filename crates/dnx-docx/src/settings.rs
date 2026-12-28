//! 最小 `settings.xml`。
//!
//! 只写两个元素：`w:evenAndOddHeaders`（奇偶页脚）与 `w:compat`（声明排版引擎版本）。
//! `CT_Settings` 有 99 个子元素且顺序敏感——`evenAndOddHeaders` 是第 48 个、`compat` 是
//! 第 81 个（OOXML 调研 §6.1），**写在前面的序号更小，顺序成立**；`w:compat` 里只放
//! `w:compatSetting`，它本身是 `compat` 的最后一组子元素，也没有顺序风险。

use crate::xml::{DECL, W_NS};

/// `word/settings.xml` 的完整内容。
///
/// `compatibilityMode=15`（Word 2013 起）：**不写 `w:compat` 时 Word 按旧版兼容行为
/// 排版，标题栏显示"兼容性模式"**——2026-12-25 实测。显式声明换来确定性，也让版式
/// 基线不再建立在"缺省即 Word 2007 行为"这种隐式前提上（ADR-0007 修订）。
pub fn settings_xml() -> String {
    format!(
        r#"{DECL}<w:settings xmlns:w="{W_NS}"><w:evenAndOddHeaders/><w:compat><w:compatSetting w:name="compatibilityMode" w:uri="http://schemas.microsoft.com/office/word" w:val="15"/></w:compat></w:settings>"#
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::xml::check_well_formed;

    #[test]
    fn settings_declare_odd_even_headers_and_the_layout_engine() {
        let xml = settings_xml();
        assert!(check_well_formed(&xml).is_ok());
        assert!(xml.contains("<w:evenAndOddHeaders/>"));
        assert!(xml.contains(r#"<w:compatSetting w:name="compatibilityMode""#));
        assert!(xml.contains(r#"w:uri="http://schemas.microsoft.com/office/word""#));
        assert!(xml.contains(r#"w:val="15""#));
    }

    #[test]
    fn even_and_odd_headers_precedes_compat() {
        // CT_Settings 第 48 位 < 第 81 位
        let xml = settings_xml();
        let headers = xml.find("<w:evenAndOddHeaders/>").expect("应有奇偶页脚");
        let compat = xml.find("<w:compat>").expect("应有 compat");
        assert!(headers < compat, "顺序必须是 evenAndOddHeaders → compat");
    }

    #[test]
    fn nothing_beyond_those_two_elements_is_written() {
        let xml = settings_xml();
        // 根元素 + evenAndOddHeaders + compat + compatSetting + 两个结束标签不计
        assert_eq!(xml.matches("<w:evenAndOddHeaders/>").count(), 1);
        assert_eq!(xml.matches("<w:compat>").count(), 1);
        assert_eq!(xml.matches("<w:compatSetting").count(), 1);
        assert_eq!(xml.matches("<w:").count(), 4, "根元素 + 三个子元素");
    }
}
