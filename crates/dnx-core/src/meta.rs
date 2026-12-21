//! 合并后的公文属性。
//!
//! 项目级默认与文档级覆盖的合并规则在 `dnx-doc`；这里只是合并结果。
//! 属性字段只有三项加 `doc-id`（R-02、ADR-0014）——版头、主送、抄送、印发、版记
//! 不属于本产品，由导出后的 Word 手工补齐。

/// 合并后的属性。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Meta {
    /// 稳定公文 ID：公文目录名，并写入属性 TOML（C-59 C-66）。必填。
    pub doc_id: String,
    /// 公文标题，2 号小标宋居中（C-26）。必填。
    pub title: String,
    /// 署名（落款单位）。缺失时不输出落款，校验给 Warning。
    pub signature: Option<String>,
    /// 成文日期。原样字符串，**不做日期格式校验**。缺失时同上。
    pub date: Option<String>,
}
