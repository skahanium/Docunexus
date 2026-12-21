//! 语义路径 docx 生成：手写 OOXML + 最小 ZIP writer（ADR-0005、ADR-0007）。
//!
//! 本步（S1.0）只验证依赖基线：`miniz_oxide` 的锁定版本能编译，且压缩往返正确。
//! 实际实现见 S1.1 / S1.7 ~ S1.9。

#![forbid(unsafe_code)]

#[cfg(test)]
mod tests {
    use miniz_oxide::deflate::compress_to_vec;
    use miniz_oxide::inflate::decompress_to_vec;

    #[test]
    fn miniz_oxide_压缩往返一致() {
        // compress_to_vec 没有默认 level，必须显式传 u8（DefaultCompression = -1 不能 as u8）
        let data = b"hello hello hello hello hello";
        let packed = compress_to_vec(data, 6);
        let back = decompress_to_vec(&packed).expect("应能解压");
        assert_eq!(back, data);
    }
}
