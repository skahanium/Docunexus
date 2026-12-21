//! 最小 `settings.xml`。
//!
//! **只写 `w:evenAndOddHeaders` 一个元素**：`CT_Settings` 有 99 个子元素且顺序敏感，
//! 我们只掌握其中 5 个的序号；单元素没有顺序风险。

use crate::xml::{DECL, W_NS};

/// `word/settings.xml` 的完整内容。
pub fn settings_xml() -> String {
    format!(r#"{DECL}<w:settings xmlns:w="{W_NS}"><w:evenAndOddHeaders/></w:settings>"#)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::xml::check_well_formed;

    #[test]
    fn settings_contain_only_even_and_odd_headers() {
        let xml = settings_xml();
        assert!(check_well_formed(&xml).is_ok());
        assert!(xml.contains("<w:evenAndOddHeaders/>"));
        // 除根元素外只应有一个子元素
        assert_eq!(xml.matches("<w:").count(), 2, "根元素 + evenAndOddHeaders");
    }
}
