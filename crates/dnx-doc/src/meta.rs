//! 属性：读项目级与文档级 TOML，合并成契约层的 [`Meta`]。
//!
//! 规格出处：`docs/长期/核心管线.md` §5.2（两个文件各自的键白名单、逐字段合并、
//! 取值规则）；约束见 `docs/长期/需求与约束总册.md` C-14 ~ C-17、C-59、C-66。
//!
//! **不用 serde**：`dnx-core` 零依赖（`scripts/check-core-deps.sh` 硬校验
//! `cargo tree -p dnx-core` 只有它自己），`Meta` 加不了 derive，所以手工走
//! `toml::Table` / `Value` 取值。

use std::path::Path;
use std::time::SystemTime;

use dnx_core::Meta;
use toml::{Table, Value};

use crate::error::DocError;

/// 项目级 `project.toml` 允许的键。`name` 是项目名，`description` / `tags` 是项目说明与标签，
/// 都不进 `Meta`——契约没有这些字段。
pub(crate) const PROJECT_KEYS: &[&str] = &["name", "title", "signature", "date", "description", "tags"];
/// 项目表里值为字符串数组（而不是单个字符串）的键（S5.1）。
pub(crate) const PROJECT_ARRAY_KEYS: &[&str] = &["tags"];
/// 文档级 `属性.toml` 允许的键。
pub(crate) const DOC_KEYS: &[&str] = &["doc-id", "title", "signature", "date"];

/// 读项目级与文档级属性 TOML，合并成 [`Meta`]。
///
/// 两条路径都必须是显式路径：CLI 与单元测试可以直接给文件，不依赖项目布局。
pub fn load_meta(project_toml: &Path, doc_toml: &Path) -> Result<Meta, DocError> {
    let project_text = read(project_toml)?;
    let doc_text = read(doc_toml)?;
    merge(project_toml, &project_text, doc_toml, &doc_text)
}

/// 合并两份属性文本。
///
/// 公开 API 只负责读文件，这一段单独拆出来是为了能脱离文件系统测——错误消息里的
/// 路径只是标签，测的时候给两个假路径就行。
fn merge(
    project_path: &Path,
    project_text: &str,
    doc_path: &Path,
    doc_text: &str,
) -> Result<Meta, DocError> {
    let project = parse_table(project_path, project_text)?;
    let doc = parse_table(doc_path, doc_text)?;

    // 先查 `doc-id`：它在项目级不是"不认识的键"，而是作者把两份文件的职责搞混了。
    if project.contains_key("doc-id") {
        return Err(DocError::DocIdInProject {
            path: project_path.to_path_buf(),
        });
    }
    check_keys(project_path, &project, PROJECT_KEYS, PROJECT_ARRAY_KEYS)?;
    check_keys(doc_path, &doc, DOC_KEYS, &[])?;

    let doc_id = required(doc_path, &doc, "doc-id")?;
    if let Some(reason) = doc_id_problem(&doc_id) {
        return Err(DocError::InvalidDocId {
            path: doc_path.to_path_buf(),
            doc_id,
            reason,
        });
    }

    let (title, title_path) = merged("title", &doc, doc_path, &project, project_path);
    let title = match title {
        None => {
            return Err(DocError::Missing {
                path: doc_path.to_path_buf(),
                key: "title".to_string(),
            });
        }
        Some("") => {
            return Err(DocError::Blank {
                path: title_path.to_path_buf(),
                key: "title".to_string(),
            });
        }
        Some(text) => text.to_string(),
    };

    let (signature, _) = merged("signature", &doc, doc_path, &project, project_path);
    let (date, _) = merged("date", &doc, doc_path, &project, project_path);

    Ok(Meta {
        doc_id,
        title,
        signature: optional(signature),
        date: optional(date),
    })
}

/// 读文件；不存在、没权限、不是 UTF-8 都算读不出来。
fn read(path: &Path) -> Result<String, DocError> {
    std::fs::read_to_string(path).map_err(|err| DocError::Unreadable {
        path: path.to_path_buf(),
        reason: err.to_string(),
    })
}

pub(crate) fn parse_table(path: &Path, text: &str) -> Result<Table, DocError> {
    text.parse::<Table>().map_err(|err| DocError::Toml {
        path: path.to_path_buf(),
        reason: err.to_string(),
    })
}

/// 白名单之外的键报错；值类型不对也报错。
///
/// `array_keys` 里的键要求是字符串数组（项目表的 `tags`），其余键要求是字符串——文档表
/// 一律传空表，属性字段全是字符串（S5.1）。
///
/// 键按字典序遍历（`toml::Map` 默认是 `BTreeMap`），所以多个问题同时存在时报的
/// 是确定的那一个，不会因为哈希顺序飘。
pub(crate) fn check_keys(
    path: &Path,
    table: &Table,
    allowed: &'static [&'static str],
    array_keys: &[&str],
) -> Result<(), DocError> {
    for (key, value) in table {
        if !allowed.contains(&key.as_str()) {
            return Err(DocError::UnknownKey {
                path: path.to_path_buf(),
                key: key.clone(),
                allowed,
            });
        }
        if array_keys.contains(&key.as_str()) {
            match value {
                Value::Array(items) => {
                    if items.iter().any(|item| item.as_str().is_none()) {
                        return Err(DocError::WrongType {
                            path: path.to_path_buf(),
                            key: key.clone(),
                            expected: "字符串数组",
                            found: "含非字符串元素的数组",
                        });
                    }
                }
                other => {
                    return Err(DocError::WrongType {
                        path: path.to_path_buf(),
                        key: key.clone(),
                        expected: "字符串数组",
                        found: type_name(other),
                    });
                }
            }
        } else if value.as_str().is_none() {
            return Err(DocError::WrongType {
                path: path.to_path_buf(),
                key: key.clone(),
                expected: "字符串",
                found: type_name(value),
            });
        }
    }
    Ok(())
}

/// 必填字段：缺失与空串分开报错，消息里能看出是哪一种。
pub(crate) fn required(path: &Path, table: &Table, key: &str) -> Result<String, DocError> {
    match table.get(key).and_then(Value::as_str) {
        None => Err(DocError::Missing {
            path: path.to_path_buf(),
            key: key.to_string(),
        }),
        Some("") => Err(DocError::Blank {
            path: path.to_path_buf(),
            key: key.to_string(),
        }),
        Some(text) => Ok(text.to_string()),
    }
}

/// 逐字段合并（C-16）：文档级**有该键**就用文档级的，没有才回落项目级。
///
/// 判定看键在不在，与值是不是空串无关——文档级写了空串就是空串，不会偷偷回落到
/// 项目级。返回值带上值来自哪个文件，`title` 为空时报错要用。
fn merged<'a>(
    key: &str,
    doc: &'a Table,
    doc_path: &'a Path,
    project: &'a Table,
    project_path: &'a Path,
) -> (Option<&'a str>, &'a Path) {
    if doc.contains_key(key) {
        (doc.get(key).and_then(Value::as_str), doc_path)
    } else {
        (project.get(key).and_then(Value::as_str), project_path)
    }
}

/// 可选字段：空串视为未填（与"键缺失"等价）。
fn optional(text: Option<&str>) -> Option<String> {
    text.filter(|value| !value.is_empty())
        .map(str::to_string)
}

/// `doc-id` 要当文件名用：既是公文目录名（C-59、C-66），也是版本库里 ref / tag 的文件名
/// （版本管理设计 §3）。规则共六条，与 `dnx-vcs::validate_doc_id` 是同一口径——两处不能各写
/// 一套，否则会出现"加载属性时放行、提交时却被拒绝"；改动其中任何一处，另一处必须同步。
/// 长度上限与 Windows 保留名仍不查（技术债务 D-06）。
pub(crate) fn doc_id_problem(doc_id: &str) -> Option<&'static str> {
    if doc_id.contains('/') || doc_id.contains('\\') {
        return Some("含路径分隔符");
    }
    if doc_id == "." || doc_id == ".." {
        return Some("是 `.` 或 `..`，不是可用的目录名");
    }
    if doc_id.chars().any(char::is_control) {
        return Some("含控制字符");
    }
    let bytes = doc_id.as_bytes();
    if bytes.len() >= 2 && bytes[1] == b':' && bytes[0].is_ascii_alphabetic() {
        return Some("是绝对路径（含盘符）");
    }
    if doc_id.contains(DOC_ID_FORBIDDEN_CHARS) {
        return Some("含 Windows 文件名不允许的字符 `< > : \" | ? *`");
    }
    if doc_id.ends_with(' ') || doc_id.ends_with('.') {
        return Some(
            "以空格或 `.` 结尾（Windows 会悄悄剥掉，可能和另一个 doc-id 落到同一个文件）",
        );
    }
    None
}

/// Windows 文件名里不允许出现的字符。`doc-id` 含其中任何一个，目录或 ref 文件都建不出来；
/// 其中 `:` 还会被解释成备用数据流，把 ref 悄悄写到别的位置。
const DOC_ID_FORBIDDEN_CHARS: &[char] = &['<', '>', ':', '"', '|', '?', '*'];

/// 值类型的中文名，错误消息里用（`template.rs` 也用这一份，不各写一遍）。
pub(crate) fn type_name(value: &Value) -> &'static str {
    match value {
        Value::String(_) => "字符串",
        Value::Integer(_) => "整数",
        Value::Float(_) => "浮点数",
        Value::Boolean(_) => "布尔值",
        Value::Datetime(_) => "日期时间",
        Value::Array(_) => "数组",
        Value::Table(_) => "表",
    }
}

/// 进程内单调计数器：给 `new_doc_id` 的哈希混合提供同纳秒内也不重复的种子。
static DOC_ID_COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

/// 生成新公文的 `doc-id`：`doc-<YYYYMMDD>-<8 位小写十六进制>`（核心管线 §5.2、界面规范 §7）。
///
/// - 日期部分取 `now` 对应的 **UTC** 日期（只用 `std` 的时间差与公历算法换算，不引 chrono）。
/// - 十六进制部分取“Unix 纳秒 + 进程号 + 进程内计数器”混合后的 64 位值的**高 32 位**；
///   只用于分散命名防撞名，不承担安全职能。
/// - 结果满足 [版本管理设计 §3] 与 `dnx_vcs::validate_doc_id` 的全部文件名规则。
///
/// [版本管理设计 §3]: ../../docs/长期/版本管理设计.md
pub fn new_doc_id(now: SystemTime) -> String {
    use std::sync::atomic::Ordering;

    let nanos: u128 = now
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let secs = (nanos / 1_000_000_000) as i64;
    let days = secs.div_euclid(86_400);
    let (year, month, day) = civil_from_days(days);

    let counter = DOC_ID_COUNTER.fetch_add(1, Ordering::Relaxed);
    let pid = u64::from(std::process::id());
    // splitmix64 风格的雪崩混合（纯 std，非密码学用途）。
    let mut h = (nanos as u64) ^ (pid.wrapping_mul(0x9e37_79b9_7f4a_7c15)) ^ counter.rotate_left(29);
    h = (h ^ (h >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    h = (h ^ (h >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    h ^= h >> 31;
    let high32 = (h >> 32) as u32;

    format!("doc-{year:04}{month:02}{day:02}-{high32:08x}")
}

/// 把 Unix 秒格式成 `YYYY-MM-DD HH:MM`（UTC）。
///
/// 界面与命令行显示提交时间共用这一份换算（与 [`new_doc_id`] 的日期部分同一套公历算法），
/// 不各写一遍；显示的是 UTC，本地时区换算由调用方自己决定要不要做。
pub fn format_utc_timestamp(unix_seconds: u64) -> String {
    let days = (unix_seconds / 86_400) as i64;
    let rest = unix_seconds % 86_400;
    let (year, month, day) = civil_from_days(days);
    format!(
        "{year:04}-{month:02}-{day:02} {:02}:{:02}",
        rest / 3_600,
        (rest % 3_600) / 60
    )
}

/// 由“自 1970-01-01 起的天数”换算 UTC 公历（Howard Hinnant 的 civil_from_days 算法）。
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if m <= 2 { y + 1 } else { y };
    (year, m as u32, d as u32)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    const PROJECT: &str = "project.toml";
    const DOC: &str = "属性.toml";

    fn merged_meta(project: &str, doc: &str) -> Result<Meta, DocError> {
        merge(Path::new(PROJECT), project, Path::new(DOC), doc)
    }

    /// 一个只含必填字段的文档级属性，测各个分支时往里加键。
    fn doc_with(extra: &str) -> String {
        format!("doc-id = \"notice-001\"\ntitle = \"关于开展年度检查的通知\"\n{extra}")
    }

    #[test]
    fn document_level_overrides_project_level() {
        let meta = merged_meta(
            "title = \"项目默认标题\"\nsignature = \"项目默认署名\"\n",
            "doc-id = \"notice-001\"\ntitle = \"文档标题\"\nsignature = \"文档署名\"\n",
        )
        .unwrap();
        assert_eq!(meta.doc_id, "notice-001");
        assert_eq!(meta.title, "文档标题");
        assert_eq!(meta.signature.as_deref(), Some("文档署名"));
    }

    #[test]
    fn missing_document_field_falls_back_to_project() {
        let meta = merged_meta(
            "title = \"项目默认标题\"\nsignature = \"项目署名\"\ndate = \"2026年12月22日\"\n",
            "doc-id = \"notice-001\"\n",
        )
        .unwrap();
        assert_eq!(meta.title, "项目默认标题");
        assert_eq!(meta.signature.as_deref(), Some("项目署名"));
        assert_eq!(meta.date.as_deref(), Some("2026年12月22日"));
    }

    #[test]
    fn blank_document_field_does_not_fall_back() {
        // 文档级写了空串就是空串：不回落项目级，否则作者清空一个字段却发现没清掉。
        let meta = merged_meta(
            "signature = \"项目署名\"\ndate = \"2026年12月22日\"\n",
            &doc_with("signature = \"\"\ndate = \"\"\n"),
        )
        .unwrap();
        assert_eq!(meta.signature, None);
        assert_eq!(meta.date, None);
    }

    #[test]
    fn project_name_is_accepted_but_does_not_reach_meta() {
        let meta = merged_meta("name = \"示例项目\"\n", &doc_with("")).unwrap();
        assert_eq!(meta.title, "关于开展年度检查的通知");
    }

    #[test]
    fn project_description_and_tags_are_accepted_but_do_not_reach_meta() {
        let meta = merged_meta(
            "name = \"示例项目\"\ndescription = \"说明\"\ntags = [\"工作\", \"年度\"]\n",
            &doc_with(""),
        )
        .unwrap();
        assert_eq!(meta.title, "关于开展年度检查的通知");
        assert_eq!(meta.signature, None);
        assert_eq!(meta.date, None);
    }

    #[test]
    fn project_tags_must_be_a_string_array_while_doc_table_stays_all_strings() {
        let err = merged_meta("tags = \"工作\"\n", &doc_with("")).unwrap_err();
        assert!(
            matches!(&err, DocError::WrongType { key, expected, .. } if key == "tags" && *expected == "字符串数组"),
            "{err}"
        );
        let err = merged_meta("tags = [\"工作\", 2]\n", &doc_with("")).unwrap_err();
        assert!(matches!(&err, DocError::WrongType { key, .. } if key == "tags"), "{err}");
        // 文档级仍只接受字符串。
        let err = merged_meta("", &doc_with("date = [\"2026\"]\n")).unwrap_err();
        assert!(
            matches!(&err, DocError::WrongType { key, expected, .. } if key == "date" && *expected == "字符串"),
            "{err}"
        );
    }

    #[test]
    fn date_is_kept_verbatim() {
        // 不做日期格式校验：公文日期写法不统一，格式校验只会误拦。
        let meta = merged_meta("", &doc_with("date = \"2026.12.22\"\n")).unwrap();
        assert_eq!(meta.date.as_deref(), Some("2026.12.22"));
    }

    #[test]
    fn unknown_key_is_rejected() {
        let err = merged_meta("", &doc_with("author = \"张三\"\n")).unwrap_err();
        assert!(
            matches!(&err, DocError::UnknownKey { key, allowed, .. } if key == "author" && *allowed == DOC_KEYS),
            "{err}"
        );
        assert!(err.to_string().contains("author"), "{err}");
    }

    #[test]
    fn unknown_key_in_project_file_is_rejected_too() {
        // 键得加引号：TOML 的裸键只认字母、数字、`-`、`_`。
        let err = merged_meta("\"发文机关\" = \"某某办\"\n", &doc_with("")).unwrap_err();
        assert!(matches!(err, DocError::UnknownKey { .. }), "{err}");
    }

    #[test]
    fn doc_id_in_project_file_is_rejected() {
        let err = merged_meta("doc-id = \"notice-001\"\n", &doc_with("")).unwrap_err();
        assert!(matches!(err, DocError::DocIdInProject { .. }), "{err}");
        assert!(err.to_string().contains("doc-id"), "{err}");
    }

    #[test]
    fn missing_title_is_rejected() {
        let err = merged_meta("", "doc-id = \"notice-001\"\n").unwrap_err();
        assert!(
            matches!(&err, DocError::Missing { key, .. } if key == "title"),
            "{err}"
        );
    }

    #[test]
    fn missing_doc_id_is_rejected() {
        let err = merged_meta("", "title = \"标题\"\n").unwrap_err();
        assert!(
            matches!(&err, DocError::Missing { key, .. } if key == "doc-id"),
            "{err}"
        );
    }

    #[test]
    fn blank_title_is_rejected_and_names_the_file_it_came_from() {
        // 标题只写在项目级且是空串：报错要指向项目级文件。
        let err = merged_meta("title = \"\"\n", "doc-id = \"notice-001\"\n").unwrap_err();
        assert!(
            matches!(&err, DocError::Blank { key, path, .. } if key == "title" && path == Path::new(PROJECT)),
            "{err}"
        );
    }

    #[test]
    fn blank_doc_id_is_rejected() {
        let err = merged_meta("", "doc-id = \"\"\ntitle = \"标题\"\n").unwrap_err();
        assert!(
            matches!(&err, DocError::Blank { key, .. } if key == "doc-id"),
            "{err}"
        );
    }

    #[test]
    fn non_string_value_is_rejected_with_a_readable_type() {
        let err = merged_meta("", &doc_with("date = 2026\n")).unwrap_err();
        assert!(
            matches!(&err, DocError::WrongType { key, found, .. } if key == "date" && *found == "整数"),
            "{err}"
        );
        assert!(err.to_string().contains("整数"), "{err}");
    }

    #[test]
    fn malformed_toml_is_rejected_with_the_file() {
        let err = merged_meta("", "doc-id = \n").unwrap_err();
        assert!(matches!(err, DocError::Toml { .. }), "{err}");
        assert!(err.to_string().contains(DOC), "{err}");
    }

    #[test]
    fn unreadable_file_is_rejected_with_its_path() {
        let missing = PathBuf::from("这个文件不存在.toml");
        let err = load_meta(&missing, &missing).unwrap_err();
        assert!(matches!(err, DocError::Unreadable { .. }), "{err}");
        assert!(err.to_string().contains("这个文件不存在.toml"), "{err}");
    }

    #[test]
    fn doc_id_that_cannot_be_a_directory_name_is_rejected() {
        // 每条都写成 TOML 文本里的值；控制字符用 TOML 的 \u 转义写进去。
        for (toml_value, expected) in [
            ("..", "`.` 或 `..`"),
            (".", "`.` 或 `..`"),
            ("a/b", "路径分隔符"),
            ("a\\\\b", "路径分隔符"),
            ("C:x", "绝对路径"),
            ("\\u0007", "控制字符"),
            // 版本管理设计 §3 追加的两条：doc-id 同时是版本库里的文件名。
            ("a<b", "Windows"),
            ("a|b", "Windows"),
            ("ab:c", "Windows"),
            ("a?", "Windows"),
            ("a.", "结尾"),
            ("a ", "结尾"),
        ] {
            let doc = format!("doc-id = \"{toml_value}\"\ntitle = \"标题\"\n");
            let err = merged_meta("", &doc).unwrap_err();
            assert!(
                matches!(
                    &err,
                    DocError::InvalidDocId { reason, .. } if reason.contains(expected)
                ),
                "{toml_value:?} → {err}"
            );
        }
    }

    #[test]
    fn ordinary_doc_ids_are_accepted() {
        // 与 dnx-vcs 的 validate_doc_id 接受同一批名字：中间的点、连续的点、开头的点、
        // 中间的空格都是合法的 Windows 文件名。
        for doc_id in [
            "notice-001",
            "2026年通知-001",
            "a.b",
            "a..b",
            ".hidden",
            "带 空格",
        ] {
            let doc = format!("doc-id = \"{doc_id}\"\ntitle = \"标题\"\n");
            let meta = merged_meta("", &doc).unwrap_or_else(|err| panic!("{doc_id:?} → {err}"));
            assert_eq!(meta.doc_id, doc_id);
        }
    }

    #[test]
    fn a_plain_doc_id_is_accepted() {
        let meta = merged_meta("", &doc_with("")).unwrap();
        assert_eq!(meta.doc_id, "notice-001");
    }

    #[test]
    fn attribute_toml_with_utf8_bom_yields_clean_values() {
        // 核心管线 §4.2：正文 BOM 报错，但属性 TOML 不受影响——`toml` 会跳过 BOM。
        // 锁住这条断言：升级 `toml` 后行为一旦变化，这里会红。
        let project =
            "\u{FEFF}title = \"项目默认标题\"\nsignature = \"项目署名\"\ndate = \"2026年12月22日\"\n";
        let doc = "\u{FEFF}doc-id = \"notice-001\"\ntitle = \"文档标题\"\n";
        let meta = merged_meta(project, doc).unwrap();
        assert_eq!(meta.doc_id, "notice-001");
        assert_eq!(meta.title, "文档标题");
        assert_eq!(meta.signature.as_deref(), Some("项目署名"));
        assert_eq!(meta.date.as_deref(), Some("2026年12月22日"));
    }

    #[test]
    fn sample_files_merge_as_documented() {
        let samples = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../samples");
        let meta = load_meta(&samples.join("project.toml"), &samples.join("notice.toml")).unwrap();
        assert_eq!(meta.doc_id, "notice-2026-001");
        // 文档级覆盖标题与署名；成文日期只在项目级，回落过来。
        assert_eq!(meta.title, "关于做好2026年度工作总结的通知");
        assert_eq!(meta.signature.as_deref(), Some("某某市人民政府办公室"));
        assert_eq!(meta.date.as_deref(), Some("2026年12月22日"));
    }

    #[test]
    fn new_doc_id_format_and_utc_date_for_known_timestamp() {
        // 2026-01-01T00:00:00Z = 1767225600 秒
        let id = new_doc_id(std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_767_225_600));
        assert!(id.starts_with("doc-20260101-"), "UTC 日期应为 20260101: {id}");
        assert!(id.len() == 4 + 8 + 1 + 8, "长度固定: {id}");
        let hex = &id[14..];
        assert!(hex.chars().all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()), "应为小写十六进制: {hex}");

        // 2026-12-31T23:59:59Z 与 2027-01-01T00:00:00Z 跨日边界
        let eoy = new_doc_id(std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_798_761_599));
        assert!(eoy.starts_with("doc-20261231-"), "{eoy}");
        let ny = new_doc_id(std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_798_761_600));
        assert!(ny.starts_with("doc-20270101-"), "{ny}");
    }

    #[test]
    fn new_doc_id_is_unique_across_many_calls_even_at_same_instant() {
        // doc-id 只有 8 位十六进制（32 位），按生日界 1 万次整体去重的碰撞概率约 1%——
        // 这不是安全问题：撞名由 create_document 重新生成兜底（S4.2 §3.1）。这里对
        // 1 万次连续生成断言“相邻两次必不同”（10^4 / 2^32 ≈ 2e-6 量级）与格式合法，
        // 再用 512 次做集合去重（生日碰撞概率 ≈ 1.5e-5）。
        let now = std::time::UNIX_EPOCH + std::time::Duration::from_millis(1_767_226_800_123);
        let mut previous: Option<String> = None;
        let mut unique = std::collections::HashSet::new();
        for i in 0..10_000 {
            let id = new_doc_id(now);
            assert!(doc_id_problem(&id).is_none(), "doc_id_problem: {id}");
            if let Some(prev) = &previous {
                assert_ne!(prev, &id, "相邻两次生成不应相同");
            }
            if i < 512 {
                assert!(unique.insert(id.clone()), "连续 512 次内出现了重复: {id}");
            }
            previous = Some(id);
        }
    }
}
