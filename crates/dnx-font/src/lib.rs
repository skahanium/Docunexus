//! 字体层：按路径加载字体、读度量（advance / ascent / descent）、字形覆盖率、
//! family name，以及系统已安装字体检测。
//!
//! 本步（S1.0）只验证依赖基线：`skrifa` 的锁定版本能编译，且计划使用的 API 真实存在。
//! 实际实现见 S1.2。

#![forbid(unsafe_code)]

#[cfg(test)]
mod tests {
    /// 证明 `MetadataProvider` 这条 trait 路径存在——度量、cmap、名称都经由它。
    fn assert_metadata_provider<'a, T: skrifa::MetadataProvider<'a>>() {}

    #[test]
    fn skrifa_空数据报错() {
        assert!(skrifa::FontRef::new(&[]).is_err());
    }

    #[test]
    fn skrifa_可按索引遍历字体集合() {
        // simsun.ttc 是 TTC 集合，S1.2 需要逐个取其中的字体
        assert_eq!(skrifa::FontRef::fonts(&[]).count(), 0);
    }

    #[test]
    fn skrifa_度量与名称_trait_可解析() {
        assert_metadata_provider::<skrifa::FontRef<'static>>();
    }
}
