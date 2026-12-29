//! Commit 对象：确定性文本编码与严格解析（[版本管理设计 §2.2]）。
//!
//! 一份提交内容只有一种合法编码：固定行序、小写十六进制、十进制时间戳不带前导零，
//! 提交说明里的 `\r\n` 归一成 `\n`。解码时拒绝一切非规范写法——只有这样，对象 ID
//! （整个文件字节的 BLAKE3）才与提交内容一一对应。
//!
//! ```text
//! version=1
//! blob=<64 位小写 hex>
//! meta=<64 位小写 hex>
//! parent=<64 位小写 hex>        ← 首个提交写成 parent=
//! timestamp=<Unix 秒>
//! asset=<64 位小写 hex> <相对路径>   ← 每个资源一行，按路径的 UTF-8 字节序升序
//! <空行>
//! <提交说明原文>
//! ```
//!
//! `asset=` 行的哈希定长在前、一个空格、其后到行尾整段是路径，所以路径里的空格与 `=`
//! 不会造成歧义。
//!
//! [版本管理设计 §2.2]: ../../docs/长期/版本管理设计.md

use crate::error::VcsError;
use crate::id::{ObjectId, validate_asset_rel_path};

/// 当前唯一的 commit 对象格式版本。
pub const COMMIT_VERSION: u32 = 1;

/// `asset=` 行里哈希之后的那个分隔符。
const ASSET_SEPARATOR: char = ' ';

/// 一次提交：正文、属性与资源的快照，加上它在所属公文历史里的位置。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Commit {
    /// 对象格式版本，当前恒为 [`COMMIT_VERSION`]。
    pub version: u32,
    /// `正文.md` 的对象 ID。
    pub blob: ObjectId,
    /// `属性.toml` 的对象 ID：记录当时公文的标题、署名、成文日期与 `doc-id`。
    pub meta: ObjectId,
    /// 资源清单：按 `path` 的 UTF-8 字节序严格升序，不得重复。
    pub assets: Vec<AssetEntry>,
    /// 父提交；公文的首个提交为 `None`。
    pub parent: Option<ObjectId>,
    /// 提交时间，Unix 秒（UTC）。
    pub timestamp: u64,
    /// 提交说明；可为空，可多行。
    pub message: String,
}

/// 清单里的一个资源文件。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AssetEntry {
    /// 相对公文目录的路径，以 `资源/` 开头，用 `/` 分隔。
    pub path: String,
    /// 资源文件原始字节的对象 ID。
    pub blob: ObjectId,
}

impl Commit {
    /// 编码成确定性的 UTF-8 + LF 文本。
    ///
    /// 编码前先检查内容：版本号必须是 [`COMMIT_VERSION`]，资源路径必须合法、严格升序且不重复。
    /// 不合法时返回 [`VcsError::InvalidCommit`]，而不是产出一份坏对象。
    pub fn encode(&self) -> Result<Vec<u8>, VcsError> {
        self.validate()?;

        let mut out = String::with_capacity(256);
        let mut field = |key: &str, value: &str| {
            out.push_str(key);
            out.push('=');
            out.push_str(value);
            out.push('\n');
        };
        field("version", &self.version.to_string());
        field("blob", &self.blob.to_hex());
        field("meta", &self.meta.to_hex());
        field(
            "parent",
            &self
                .parent
                .map(|parent| parent.to_hex())
                .unwrap_or_default(),
        );
        field("timestamp", &self.timestamp.to_string());

        for asset in &self.assets {
            out.push_str("asset=");
            out.push_str(&asset.blob.to_hex());
            out.push(ASSET_SEPARATOR);
            out.push_str(&asset.path);
            out.push('\n');
        }

        out.push('\n');
        out.push_str(&self.message.replace("\r\n", "\n"));
        Ok(out.into_bytes())
    }

    /// 从对象文本解析提交。只接受规范写法，任何偏离都返回 [`VcsError::InvalidCommitFormat`]。
    ///
    /// `id` 只用于错误消息；内容哈希的核对由 [`crate::Repository::read_commit`] 负责。
    pub fn decode(id: ObjectId, bytes: &[u8]) -> Result<Commit, VcsError> {
        let invalid = |reason: &str| VcsError::InvalidCommitFormat {
            id,
            reason: reason.to_string(),
        };

        let text = std::str::from_utf8(bytes).map_err(|_| invalid("不是合法的 UTF-8"))?;
        let separator = text
            .find("\n\n")
            .ok_or_else(|| invalid("头部与提交说明之间缺少一个空行"))?;
        let (header, message) = (&text[..separator], &text[separator + 2..]);

        let mut lines = header.split('\n');
        let next = |what: &str| invalid(&format!("头部缺少 `{what}` 行"));

        match lines.next() {
            Some("version=1") => {}
            Some(other) => return Err(invalid(&format!("首行应是 `version=1`，实际是 `{other}`"))),
            None => return Err(next("version")),
        }
        let blob = parse_id_line(lines.next(), "blob", &invalid)?;
        let meta = parse_id_line(lines.next(), "meta", &invalid)?;
        let parent = match lines.next() {
            Some(line) => match line.strip_prefix("parent=") {
                Some("") => None,
                Some(hex) => Some(parse_hex(hex, "parent", &invalid)?),
                None => return Err(next("parent")),
            },
            None => return Err(next("parent")),
        };
        let timestamp = match lines.next() {
            Some(line) => match line.strip_prefix("timestamp=") {
                Some(digits) => parse_timestamp(digits).ok_or_else(|| {
                    invalid(&format!(
                        "`timestamp` 应是非负整数的规范十进制写法，实际是 `{digits}`"
                    ))
                })?,
                None => return Err(next("timestamp")),
            },
            None => return Err(next("timestamp")),
        };

        let mut assets = Vec::new();
        let mut previous: Option<&str> = None;
        for line in lines {
            let rest = line
                .strip_prefix("asset=")
                .ok_or_else(|| invalid(&format!("头部出现了不认识的行 `{line}`")))?;
            if rest.len() < 66 || rest.as_bytes()[64] != b' ' {
                return Err(invalid(
                    "`asset` 行应写成 `asset=<64 位小写 hex><空格><相对路径>`",
                ));
            }
            // 第 64 字节是空格，所以它两侧一定是 UTF-8 字符边界，可以直接按字节下标切。
            let (hash, path) = (&rest[..64], &rest[65..]);
            let blob = parse_hex(hash, "asset", &invalid)?;

            if let Err(err) = validate_asset_rel_path(path) {
                return Err(invalid(&format!("资源路径不合法（{err}）")));
            }
            if previous.is_some_and(|earlier| earlier.as_bytes() >= path.as_bytes()) {
                return Err(invalid(&format!(
                    "资源路径 `{path}` 重复，或没有按 UTF-8 字节序升序排列"
                )));
            }
            previous = Some(path);
            assets.push(AssetEntry {
                path: path.to_string(),
                blob,
            });
        }

        Ok(Commit {
            version: COMMIT_VERSION,
            blob,
            meta,
            assets,
            parent,
            timestamp,
            message: message.to_string(),
        })
    }

    fn validate(&self) -> Result<(), VcsError> {
        let invalid = |reason: String| VcsError::InvalidCommit { reason };

        if self.version != COMMIT_VERSION {
            return Err(invalid(format!(
                "版本号是 {}，当前只认 {COMMIT_VERSION}",
                self.version
            )));
        }
        let mut previous: Option<&str> = None;
        for asset in &self.assets {
            if let Err(err) = validate_asset_rel_path(&asset.path) {
                return Err(invalid(format!("资源路径不合法（{err}）")));
            }
            if previous.is_some_and(|earlier| earlier.as_bytes() >= asset.path.as_bytes()) {
                return Err(invalid(format!(
                    "资源路径 `{}` 重复，或没有按 UTF-8 字节序升序排列",
                    asset.path
                )));
            }
            previous = Some(&asset.path);
        }
        Ok(())
    }
}

/// 解析 `<键>=<64 位小写 hex>` 形式的一行。
fn parse_id_line(
    line: Option<&str>,
    key: &str,
    invalid: &dyn Fn(&str) -> VcsError,
) -> Result<ObjectId, VcsError> {
    match line {
        Some(line) => match line.strip_prefix(&format!("{key}=")) {
            Some(hex) => parse_hex(hex, key, invalid),
            None => Err(invalid(&format!("头部缺少 `{key}` 行"))),
        },
        None => Err(invalid(&format!("头部缺少 `{key}` 行"))),
    }
}

fn parse_hex(
    hex: &str,
    key: &str,
    invalid: &dyn Fn(&str) -> VcsError,
) -> Result<ObjectId, VcsError> {
    ObjectId::parse(hex)
        .map_err(|_| invalid(&format!("`{key}` 应是 64 位小写十六进制，实际是 `{hex}`")))
}

/// 时间戳只接受规范十进制写法：非空、全是数字、除 `0` 以外不以 `0` 开头、没有正负号。
fn parse_timestamp(digits: &str) -> Option<u64> {
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    if digits.len() > 1 && digits.starts_with('0') {
        return None;
    }
    digits.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Commit {
        Commit {
            version: 1,
            blob: ObjectId::hash("正文".as_bytes()),
            meta: ObjectId::hash("doc-id = \"notice-001\"\n".as_bytes()),
            assets: vec![
                AssetEntry {
                    path: "资源/图/a.png".to_string(),
                    blob: ObjectId::hash(b"png-a"),
                },
                AssetEntry {
                    path: "资源/附图 1=终稿.png".to_string(),
                    blob: ObjectId::hash(b"png-b"),
                },
            ],
            parent: Some(ObjectId::hash(b"parent")),
            timestamp: 1_700_000_000,
            message: "补充材料已归档。\n特此通知。".to_string(),
        }
    }

    #[test]
    fn encode_follows_the_documented_layout() {
        let commit = sample();
        let [first, second] = &commit.assets[..] else {
            panic!("样例应有两个资源");
        };
        let expected = format!(
            "version=1\nblob={}\nmeta={}\nparent={}\ntimestamp=1700000000\n\
             asset={} 资源/图/a.png\nasset={} 资源/附图 1=终稿.png\n\n\
             补充材料已归档。\n特此通知。",
            commit.blob,
            commit.meta,
            commit.parent.unwrap(),
            first.blob,
            second.blob,
        );
        assert_eq!(commit.encode().expect("应能编码"), expected.as_bytes());
    }

    #[test]
    fn the_first_commit_has_an_empty_parent_and_may_have_no_assets_or_message() {
        let commit = Commit {
            parent: None,
            assets: Vec::new(),
            message: String::new(),
            timestamp: 0,
            ..sample()
        };
        let expected = format!(
            "version=1\nblob={}\nmeta={}\nparent=\ntimestamp=0\n\n",
            commit.blob, commit.meta
        );
        assert_eq!(commit.encode().expect("应能编码"), expected.as_bytes());
    }

    #[test]
    fn encode_normalizes_line_endings_inside_the_message() {
        let mut commit = sample();
        commit.message = "第一行\r\n第二行\r\n".to_string();
        let encoded = commit.encode().expect("应能编码");
        assert!(
            encoded.ends_with("\n\n第一行\n第二行\n".as_bytes()),
            "{}",
            String::from_utf8_lossy(&encoded)
        );
    }

    #[test]
    fn encoding_is_deterministic() {
        let commit = sample();
        assert_eq!(commit.encode().unwrap(), commit.encode().unwrap());
        assert_eq!(
            ObjectId::hash(&commit.encode().unwrap()),
            ObjectId::hash(&commit.encode().unwrap())
        );
    }

    #[test]
    fn encode_rejects_content_that_cannot_be_a_valid_object() {
        let mut commit = sample();
        commit.version = 2;
        assert!(matches!(
            commit.encode(),
            Err(VcsError::InvalidCommit { .. })
        ));

        let mut commit = sample();
        commit.assets.swap(0, 1);
        let err = commit.encode().expect_err("乱序的资源应被拒绝");
        assert!(err.to_string().contains("升序"), "{err}");

        let mut commit = sample();
        commit.assets[1].path = commit.assets[0].path.clone();
        assert!(commit.encode().is_err(), "重复的资源路径应被拒绝");

        let mut commit = sample();
        commit.assets[0].path = "资源/../越界".to_string();
        let err = commit.encode().expect_err("越界的资源路径应被拒绝");
        assert!(err.to_string().contains("资源路径"), "{err}");
    }

    #[test]
    fn decode_round_trips_a_canonical_object() {
        let commit = sample();
        let id = ObjectId::hash("任意".as_bytes());
        let encoded = commit.encode().expect("应能编码");

        let decoded = Commit::decode(id, &encoded).expect("规范写法应能解析");
        assert_eq!(decoded, commit);
        assert_eq!(
            decoded.encode().expect("应能编码"),
            encoded,
            "重新编码应逐字节一致"
        );
    }

    #[test]
    fn decode_keeps_a_lone_carriage_return_in_the_message() {
        let id = ObjectId::hash("任意".as_bytes());
        let text = format!(
            "version=1\nblob={}\nmeta={}\nparent=\ntimestamp=1\n\n旧式换行\r保留",
            ObjectId::hash(b"a"),
            ObjectId::hash(b"b")
        );
        let decoded = Commit::decode(id, text.as_bytes()).expect("应能解析");
        assert_eq!(decoded.message, "旧式换行\r保留");
        assert_eq!(decoded.parent, None);
    }

    #[test]
    fn a_message_may_contain_equals_signs_and_look_like_header_lines() {
        let mut commit = sample();
        commit.message =
            "version=2\nblob=0000\n\nasset=deadbeef 资源/x.png\n含等号：a=b=c\n".to_string();
        let id = ObjectId::hash("任意".as_bytes());
        let encoded = commit.encode().expect("应能编码");

        let decoded = Commit::decode(id, &encoded).expect("说明里像头部的行不应干扰解析");
        assert_eq!(decoded, commit);
        assert_eq!(decoded.version, 1);
        assert_eq!(decoded.assets.len(), 2);
    }

    #[test]
    fn decode_rejects_every_non_canonical_form() {
        let blob = ObjectId::hash(b"blob");
        let meta = ObjectId::hash(b"meta");
        let asset = ObjectId::hash(b"asset");
        let valid = format!(
            "version=1\nblob={blob}\nmeta={meta}\nparent=\ntimestamp=5\n\
             asset={asset} 资源/图.png\n\n说明"
        );
        let id = ObjectId::hash("任意".as_bytes());
        assert!(
            Commit::decode(id, valid.as_bytes()).is_ok(),
            "基准样例本身应合法"
        );

        let blob_upper: String = blob
            .to_hex()
            .chars()
            .map(|c| {
                if c.is_ascii_digit() {
                    c
                } else {
                    c.to_ascii_uppercase()
                }
            })
            .collect();
        assert_ne!(blob_upper, blob.to_string());

        let cases: Vec<(&str, String)> = vec![
            ("version", valid.replace("version=1", "version=2")),
            ("missing meta", valid.replace(&format!("meta={meta}\n"), "")),
            ("missing parent", valid.replace("parent=\n", "")),
            (
                "out of order",
                valid
                    .replace(&format!("blob={blob}\n"), "占位\n")
                    .replace(&format!("meta={meta}\n"), &format!("blob={blob}\n"))
                    .replace("占位\n", &format!("meta={meta}\n")),
            ),
            (
                "unknown field",
                valid.replace("timestamp=5\n", "timestamp=5\nfoo=1\n"),
            ),
            ("escape via dot-dot", valid.replace("资源/图.png", "../x")),
            ("drive letter", valid.replace("资源/图.png", "C:\\a")),
            (
                "outside the asset directory",
                valid.replace("资源/图.png", "正文.md"),
            ),
            (
                "duplicate asset",
                valid.replace(
                    &format!("asset={asset} 资源/图.png\n"),
                    &format!("asset={asset} 资源/图.png\nasset={asset} 资源/图.png\n"),
                ),
            ),
            (
                "assets out of order",
                // “甲”的 UTF-8 编码（E7 …）大于“乙”（E4 …），先甲后乙即降序。
                format!(
                    "version=1\nblob={blob}\nmeta={meta}\nparent=\ntimestamp=5\n\
                     asset={asset} 资源/甲.png\nasset={asset} 资源/乙.png\n\n说明"
                ),
            ),
            ("no blank line", valid.replace("\n\n", "\n")),
            (
                "uppercase hex",
                valid.replace(&blob.to_string(), &blob_upper),
            ),
            ("short parent", valid.replace("parent=\n", "parent=abc\n")),
            ("leading zero", valid.replace("timestamp=5", "timestamp=05")),
            ("plus sign", valid.replace("timestamp=5", "timestamp=+5")),
            ("minus sign", valid.replace("timestamp=5", "timestamp=-5")),
            (
                "empty timestamp",
                valid.replace("timestamp=5", "timestamp="),
            ),
            (
                "overflow",
                valid.replace("timestamp=5", "timestamp=99999999999999999999"),
            ),
            (
                "carriage return in header",
                valid.replace("version=1\n", "version=1\r\n"),
            ),
            (
                "two spaces after the hash",
                valid.replace(
                    &format!("asset={asset} 资源"),
                    &format!("asset={asset}  资源"),
                ),
            ),
            (
                "empty asset path",
                valid.replace(
                    &format!("asset={asset} 资源/图.png\n"),
                    &format!("asset={asset} \n"),
                ),
            ),
            (
                "missing path separator",
                valid.replace(
                    &format!("asset={asset} 资源/图.png"),
                    &format!("asset={asset}资源/图.png"),
                ),
            ),
            (
                "spaces around equals",
                valid.replace("version=1", "version = 1"),
            ),
        ];

        for (name, text) in &cases {
            let err = Commit::decode(id, text.as_bytes()).expect_err(&format!("`{name}` 应被拒绝"));
            assert!(
                matches!(&err, VcsError::InvalidCommitFormat { id: reported, .. } if *reported == id),
                "`{name}`：{err}"
            );
        }

        let mut not_utf8 = valid.into_bytes();
        not_utf8.push(0xFF);
        assert!(Commit::decode(id, &not_utf8).is_err(), "非 UTF-8 应被拒绝");
    }
}
