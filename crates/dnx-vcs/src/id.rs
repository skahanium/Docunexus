//! 对象 ID 与两个名字校验函数。
//!
//! 对象 ID 是对象全部字节的 BLAKE3 哈希（[版本管理设计 §2.2]）。磁盘上按
//! `objects/<kind>/<前 2 位>/<后 62 位>` 存放，所以这里提供 `prefix` / `rest`。
//!
//! `validate_doc_id` 与 `validate_asset_rel_path` 是版本库的入口检查：`doc-id` 与资源路径
//! 最终都会变成 `.dnx/` 里或公文目录里的文件名，不合法的值必须在拼路径之前挡住。
//! 规则见[版本管理设计 §2.2]（资源路径）与[版本管理设计 §3]（`doc-id`）。
//!
//! [版本管理设计 §2.2]: ../../docs/长期/版本管理设计.md
//! [版本管理设计 §3]: ../../docs/长期/版本管理设计.md

use std::fmt;

use crate::error::VcsError;

/// 资源相对路径的固定前缀：资源都在公文目录的 `资源/` 下（C-59）。
pub const ASSET_DIR_PREFIX: &str = "资源/";

/// Windows 文件名里不允许出现的字符。
const WINDOWS_INVALID_CHARS: &[char] = &['<', '>', ':', '"', '|', '?', '*'];

/// 对象 ID：对象全部字节的 BLAKE3 哈希，32 字节。
///
/// 显示与写盘时是 64 位小写十六进制。对象 ID 只有一种写法：[`ObjectId::parse`] 拒绝大写、
/// 长度不对或非十六进制的文本，同一个对象不会出现两种拼法。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ObjectId([u8; 32]);

impl ObjectId {
    /// 计算 `bytes` 的对象 ID。
    pub fn hash(bytes: &[u8]) -> Self {
        Self(*blake3::hash(bytes).as_bytes())
    }

    /// 从 64 位小写十六进制文本解析对象 ID。
    pub fn parse(hex: &str) -> Result<Self, VcsError> {
        let text = hex.as_bytes();
        if text.len() != 64 {
            return Err(VcsError::InvalidObjectId {
                value: hex.to_string(),
            });
        }
        let mut id = [0u8; 32];
        for (i, pair) in text.chunks(2).enumerate() {
            match (hex_value(pair[0]), hex_value(pair[1])) {
                (Some(high), Some(low)) => id[i] = high << 4 | low,
                _ => {
                    return Err(VcsError::InvalidObjectId {
                        value: hex.to_string(),
                    });
                }
            }
        }
        Ok(Self(id))
    }

    /// 64 位小写十六进制。
    pub fn to_hex(&self) -> String {
        const DIGITS: &[u8; 16] = b"0123456789abcdef";
        let mut out = String::with_capacity(64);
        for byte in self.0 {
            out.push(DIGITS[usize::from(byte >> 4)] as char);
            out.push(DIGITS[usize::from(byte & 0x0f)] as char);
        }
        out
    }

    /// 十六进制的前 2 位：对象文件所在的两级子目录名。
    pub fn prefix(&self) -> String {
        self.to_hex()[..2].to_string()
    }

    /// 十六进制的后 62 位：对象文件的文件名。
    pub fn rest(&self) -> String {
        self.to_hex()[2..].to_string()
    }
}

impl fmt::Display for ObjectId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.to_hex())
    }
}

/// 一个十六进制字符对应的数值；只认小写字母。
fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        _ => None,
    }
}

/// 校验 `doc-id` 能不能安全地当文件名用（[版本管理设计 §3]）。
///
/// 六条规则与 `dnx-doc` 加载属性时的检查一致（两处各自实现、互不依赖，靠约定保持同口径）。
/// `doc-id` 除了当公文目录名，还直接充当 `.dnx/refs/docs/<doc-id>` 这类路径里的文件名。
pub fn validate_doc_id(doc_id: &str) -> Result<(), VcsError> {
    let invalid = |reason: &'static str| VcsError::InvalidName {
        kind: "doc-id",
        value: doc_id.to_string(),
        reason,
    };

    if doc_id.is_empty() {
        return Err(invalid("是空串"));
    }
    if doc_id.contains('/') || doc_id.contains('\\') {
        return Err(invalid("含路径分隔符"));
    }
    if doc_id == "." || doc_id == ".." {
        return Err(invalid("是 `.` 或 `..`，不是可用的目录名"));
    }
    if doc_id.chars().any(char::is_control) {
        return Err(invalid("含控制字符"));
    }
    let bytes = doc_id.as_bytes();
    if bytes.len() >= 2 && bytes[1] == b':' && bytes[0].is_ascii_alphabetic() {
        return Err(invalid("是绝对路径（含盘符）"));
    }
    if doc_id.contains(WINDOWS_INVALID_CHARS) {
        return Err(invalid("含 Windows 文件名不允许的字符 `< > : \" | ? *`"));
    }
    if doc_id.ends_with(' ') || doc_id.ends_with('.') {
        return Err(invalid(
            "以空格或 `.` 结尾（Windows 会悄悄剥掉，可能和另一个 doc-id 落到同一个文件）",
        ));
    }
    Ok(())
}

/// 校验 commit 里资源的相对路径（[版本管理设计 §2.2][版本管理设计 §2.2]）。
///
/// 路径相对公文目录，必须以 `资源/` 开头、用 `/` 分隔，每一段都非空且不是 `.` / `..`。
/// 中文、空格、`=` 都可以出现在文件名里。
pub fn validate_asset_rel_path(path: &str) -> Result<(), VcsError> {
    let invalid = |reason: &'static str| VcsError::InvalidName {
        kind: "资源路径",
        value: path.to_string(),
        reason,
    };

    let Some(name) = path.strip_prefix(ASSET_DIR_PREFIX) else {
        return Err(invalid("必须以 `资源/` 开头"));
    };
    if name.is_empty() {
        return Err(invalid("`资源/` 后面没有文件名"));
    }
    if path.contains('\\') {
        return Err(invalid("含反斜杠，分隔符必须是 `/`"));
    }
    if path.chars().any(char::is_control) {
        return Err(invalid("含控制字符"));
    }
    if path.contains(':') {
        return Err(invalid("含盘符或冒号"));
    }
    for segment in name.split('/') {
        if segment.is_empty() {
            return Err(invalid("含有空的路径段"));
        }
        if segment == "." || segment == ".." {
            return Err(invalid("含 `.` 或 `..` 路径段"));
        }
        if segment.ends_with(' ') || segment.ends_with('.') {
            return Err(invalid(
                "有路径段以空格或 `.` 结尾（Windows 会悄悄剥掉，清单里的路径就对不上落盘的文件）",
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const BLAKE3_OF_EMPTY: &str =
        "af1349b9f5f9a1a6a0404dea36dcc9499bcb25c9adc112b7cc9a93cae41f3262";

    #[test]
    fn object_id_is_64_lowercase_hex() {
        let id = ObjectId::hash(b"");
        assert_eq!(id.to_hex(), BLAKE3_OF_EMPTY);
        assert_eq!(id.to_string(), BLAKE3_OF_EMPTY);

        // 与 blake3 自己的十六进制输出一致：写盘与显示不会出现两种写法。
        let bytes: Vec<u8> = (0..=255u8).cycle().take(1000).collect();
        let expected = blake3::hash(&bytes).to_hex().to_string();
        assert_eq!(ObjectId::hash(&bytes).to_hex(), expected);
    }

    #[test]
    fn object_id_parse_round_trips_and_splits_into_path_parts() {
        let id = ObjectId::hash(b"notice");
        let parsed = ObjectId::parse(&id.to_hex()).expect("合法的十六进制应能解析");
        assert_eq!(parsed, id);

        let hex = id.to_hex();
        assert_eq!(id.prefix(), hex[..2]);
        assert_eq!(id.rest(), hex[2..]);
        assert_eq!((id.prefix().len(), id.rest().len()), (2, 62));
    }

    #[test]
    fn object_id_parse_rejects_non_canonical_text() {
        let valid = ObjectId::hash(b"x").to_hex();
        let letters_uppercased: String = valid
            .chars()
            .map(|c| {
                if c.is_ascii_digit() {
                    c
                } else {
                    c.to_ascii_uppercase()
                }
            })
            .collect();
        assert_ne!(letters_uppercased, valid, "样例里应含字母，否则测不到大写");

        let mut wrong_digit = valid.clone();
        wrong_digit.pop();
        wrong_digit.push('g');

        for value in [
            String::new(),
            valid[..63].to_string(),
            format!("{valid}0"),
            letters_uppercased,
            wrong_digit,
        ] {
            let err = ObjectId::parse(&value).expect_err("非规范写法应被拒绝");
            assert!(
                matches!(&err, VcsError::InvalidObjectId { value: v } if *v == value),
                "{err}"
            );
        }
    }

    #[test]
    fn doc_id_accepts_ordinary_names() {
        for doc_id in [
            "notice-001",
            "2026年通知-001",
            "a.b",
            "a..b",
            ".hidden",
            "带 空格",
        ] {
            assert!(validate_doc_id(doc_id).is_ok(), "{doc_id}");
        }
    }

    #[test]
    fn doc_id_rejects_names_that_are_unsafe_as_file_names() {
        let cases: &[(&str, &str)] = &[
            ("", "空串"),
            ("a/b", "路径分隔符"),
            ("a\\b", "路径分隔符"),
            ("/abs", "路径分隔符"),
            (".", "`.` 或 `..`"),
            ("..", "`.` 或 `..`"),
            ("C:x", "盘符"),
            ("C:\\x", "路径分隔符"),
            ("a\u{0}b", "控制字符"),
            ("a\nb", "控制字符"),
            ("a<b", "Windows"),
            (">", "Windows"),
            ("a:b", "盘符"),
            ("ab:c", "Windows"),
            ("a\"b", "Windows"),
            ("a|b", "Windows"),
            ("a?b", "Windows"),
            ("a*b", "Windows"),
            ("abc.", "结尾"),
            ("abc ", "结尾"),
            ("abc. ", "结尾"),
        ];

        for (doc_id, expected) in cases {
            let err = validate_doc_id(doc_id).expect_err("不安全的名字应被拒绝");
            let VcsError::InvalidName {
                kind,
                value,
                reason,
            } = &err
            else {
                panic!("应为 InvalidName，实际是 {err:?}");
            };
            assert_eq!(*kind, "doc-id");
            assert_eq!(value, doc_id);
            assert!(reason.contains(expected), "{doc_id}: {err}");
        }
    }

    #[test]
    fn asset_path_accepts_realistic_paths() {
        for path in [
            "资源/图1.png",
            "资源/附图 1=终稿.png",
            "资源/图/a.png",
            "资源/图/子 目录/b c=d.png",
            "资源/.隐藏文件",
            "资源/a..b",
            "资源/=等号开头.png",
        ] {
            assert!(validate_asset_rel_path(path).is_ok(), "{path}");
        }
    }

    #[test]
    fn asset_path_rejects_escapes_and_malformed_paths() {
        let cases: &[(&str, &str)] = &[
            ("", "`资源/`"),
            ("资源", "`资源/`"),
            ("资源/", "没有文件名"),
            ("正文.md", "`资源/`"),
            ("图1.png", "`资源/`"),
            ("/资源/a", "`资源/`"),
            ("C:/资源/a", "`资源/`"),
            ("资源//a", "空的路径段"),
            ("资源/a/", "空的路径段"),
            ("资源/./a", "`.` 或 `..`"),
            ("资源/../a", "`.` 或 `..`"),
            ("资源/a/../b", "`.` 或 `..`"),
            ("资源/..", "`.` 或 `..`"),
            ("资源\\a", "`资源/`"),
            ("资源/a\\b", "反斜杠"),
            ("资源/C:a", "冒号"),
            ("资源/a:b", "冒号"),
            ("资源/a\u{0}b", "控制字符"),
            ("资源/a\nb", "控制字符"),
            ("资源/a\rb", "控制字符"),
            ("资源/a.", "结尾"),
            ("资源/a b ", "结尾"),
            ("资源/目录./a", "结尾"),
        ];

        for (path, expected) in cases {
            let err = validate_asset_rel_path(path).expect_err("越界或不规范的路径应被拒绝");
            let VcsError::InvalidName {
                kind,
                value,
                reason,
            } = &err
            else {
                panic!("应为 InvalidName，实际是 {err:?}");
            };
            assert_eq!(*kind, "资源路径");
            assert_eq!(value, path);
            assert!(reason.contains(expected), "{path}: {err}");
        }
    }
}
