//! 属性合并、markdown 解析、校验（唯一一次，C-57）、自动编号 → `Document`。
//!
//! 本步（S1.0）只验证依赖基线：`pulldown-cmark` 与 `toml` 的锁定版本能编译，
//! 且计划使用的 API 真实存在。实际实现见 S1.3 / S1.4。

#![forbid(unsafe_code)]

#[cfg(test)]
mod tests {
    use pulldown_cmark::{Options, Parser};

    #[test]
    fn pulldown_cmark_空输入无事件且可取字节跨度() {
        // into_offset_iter 给出 (Event, Range<usize>)，诊断与编辑器色带靠它定位
        assert_eq!(Parser::new_ext("", Options::empty()).into_offset_iter().count(), 0);
    }

    #[test]
    fn toml_空表可解析() {
        let table: toml::Table = "".parse().expect("空 TOML 应可解析");
        assert!(table.is_empty());
    }
}
