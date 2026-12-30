//! 字体配置：读用户配置 TOML → `dnx_font::FontConfig`。
//!
//! 规格出处：`docs/长期/公文版式规范.md` §5.1.1（位置、键名表、白名单）；
//! 约束见 `docs/长期/需求与约束总册.md` C-18（用户配置路径）、C-19（坏文件必须报错）、
//! C-21（扩展 B）。
//!
//! **只查"读得出、类型对、键在白名单里、五个角色齐"**：路径存不存在、face 越不越界
//! 由 `FontSet::load` / `load_fonts` 逐文件报诊断（C-19、`NoSuchFace`），这里不重复
//! 检查——那两件事需要真的去打开字体文件。
//!
//! **不用 serde**：与属性、模板同一套手工 `toml::Table` / `Value` 取值（`dnx-core`
//! 零依赖，契约类型加不了 derive）。

use std::path::{Path, PathBuf};

use dnx_font::{FontConfig, FontFaceIndices};
use toml::{Table, Value};

use crate::error::DocError;
use crate::meta::type_name;

/// 顶层允许的键。
const ROOT_KEYS: &[&str] = &["fonts"];
/// `[fonts]` 允许的键：五个角色 + 扩展 B + face 索引子表。
const FONT_KEYS: &[&str] = &[
    "xiao_biao_song",
    "fang_song",
    "hei_ti",
    "kai_ti",
    "song_ti",
    "ext_b",
    "face_indices",
];
/// `[fonts.face_indices]` 允许的键：六个字体槽。
const FACE_INDEX_KEYS: &[&str] = &[
    "xiao_biao_song",
    "fang_song",
    "hei_ti",
    "kai_ti",
    "song_ti",
    "ext_b",
];
/// 必填的五个角色。
const REQUIRED_ROLES: &[&str] = &["xiao_biao_song", "fang_song", "hei_ti", "kai_ti", "song_ti"];

/// 读字体配置 TOML。
pub fn load_font_config(path: &Path) -> Result<FontConfig, DocError> {
    let text = std::fs::read_to_string(path).map_err(|err| DocError::Unreadable {
        path: path.to_path_buf(),
        reason: err.to_string(),
    })?;
    parse_font_config(path, &text)
}

/// 写字体配置 TOML（原子写，公文版式规范 §5.1.1）。
///
/// - `[fonts]` 下五个角色按固定顺序写出；`ext_b` 为 `None`（或空路径）时不写。
/// - `[fonts.face_indices]` 只在至少一个槽有 `Some` 时写出；全为 `None` 时不写这个表，
///   避免把默认的 `0` 固化进配置。
/// - Windows 路径含反斜杠，默认写成**单引号字面量**（TOML literal string）免转义；
///   个别含单引号的路径退回标准双引号字符串并转义反斜杠。
/// - 这里**只负责把配置格式写对，不检查字体文件是否存在、能否加载**——路径有效性由
///   调用方在保存前调 `load_fonts` 完成（C-19 / C-64）。
pub fn save_font_config(path: &Path, config: &FontConfig) -> Result<(), DocError> {
    let mut text = String::from("[fonts]\n");
    push_font_path(&mut text, "xiao_biao_song", &config.xiao_biao_song);
    push_font_path(&mut text, "fang_song", &config.fang_song);
    push_font_path(&mut text, "hei_ti", &config.hei_ti);
    push_font_path(&mut text, "kai_ti", &config.kai_ti);
    push_font_path(&mut text, "song_ti", &config.song_ti);
    if let Some(ext_b) = config.ext_b.as_deref().filter(|p| !p.as_os_str().is_empty()) {
        push_font_path(&mut text, "ext_b", ext_b);
    }

    let indices = &config.face_indices;
    let pairs = [
        ("xiao_biao_song", indices.xiao_biao_song),
        ("fang_song", indices.fang_song),
        ("hei_ti", indices.hei_ti),
        ("kai_ti", indices.kai_ti),
        ("song_ti", indices.song_ti),
        ("ext_b", indices.ext_b),
    ];
    if pairs.iter().any(|(_, value)| value.is_some()) {
        text.push_str("\n[fonts.face_indices]\n");
        for (key, value) in pairs {
            if let Some(value) = value {
                text.push_str(&format!("{key} = {value}\n"));
            }
        }
    }

    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent).map_err(|err| DocError::WriteFailed {
            path: path.to_path_buf(),
            reason: err.to_string(),
        })?;
    }
    crate::atomic::write_atomically(path, text.as_bytes()).map_err(|err| DocError::WriteFailed {
        path: path.to_path_buf(),
        reason: err.to_string(),
    })
}

fn push_font_path(out: &mut String, key: &str, value: &Path) {
    let raw = value.to_string_lossy();
    let literal = if raw.contains('\'') {
        let escaped = raw.replace('\\', "\\\\").replace('"', "\\\"");
        format!("\"{escaped}\"")
    } else {
        format!("'{raw}'")
    };
    out.push_str(&format!("{key} = {literal}\n"));
}

/// 解析字体配置文本。
///
/// 公开 API 只负责读文件，这一段单独拆出来是为了能脱离文件系统测——错误消息里的
/// 路径只是标签。
fn parse_font_config(path: &Path, text: &str) -> Result<FontConfig, DocError> {
    let root: Table = text.parse::<Table>().map_err(|err| DocError::Toml {
        path: path.to_path_buf(),
        reason: err.to_string(),
    })?;

    for key in root.keys() {
        if !ROOT_KEYS.contains(&key.as_str()) {
            return Err(DocError::UnknownKey {
                path: path.to_path_buf(),
                key: key.clone(),
                allowed: ROOT_KEYS,
            });
        }
    }
    let Some(fonts_value) = root.get("fonts") else {
        return Err(DocError::Missing {
            path: path.to_path_buf(),
            key: "fonts".to_string(),
        });
    };
    let Some(fonts) = fonts_value.as_table() else {
        return Err(DocError::WrongType {
            path: path.to_path_buf(),
            key: "fonts".to_string(),
            expected: "表（写作 `[fonts]`）",
            found: type_name(fonts_value),
        });
    };

    for key in fonts.keys() {
        if !FONT_KEYS.contains(&key.as_str()) {
            return Err(DocError::UnknownKey {
                path: path.to_path_buf(),
                key: key.clone(),
                allowed: FONT_KEYS,
            });
        }
    }

    let face_indices = match fonts.get("face_indices") {
        None => FontFaceIndices::default(),
        Some(value) => {
            let Some(table) = value.as_table() else {
                return Err(DocError::WrongType {
                    path: path.to_path_buf(),
                    key: "face_indices".to_string(),
                    expected: "表（写作 `[fonts.face_indices]`）",
                    found: type_name(value),
                });
            };
            parse_face_indices(path, table)?
        }
    };

    // 五个角色齐不齐：按固定顺序报第一个缺的（§5.1.1 写明五个必填）
    for role in REQUIRED_ROLES {
        if !fonts.contains_key(*role) {
            return Err(DocError::Missing {
                path: path.to_path_buf(),
                key: (*role).to_string(),
            });
        }
    }

    Ok(FontConfig {
        xiao_biao_song: required_path(path, &fonts["xiao_biao_song"], "xiao_biao_song")?,
        fang_song: required_path(path, &fonts["fang_song"], "fang_song")?,
        hei_ti: required_path(path, &fonts["hei_ti"], "hei_ti")?,
        kai_ti: required_path(path, &fonts["kai_ti"], "kai_ti")?,
        song_ti: required_path(path, &fonts["song_ti"], "song_ti")?,
        ext_b: optional_path(path, fonts, "ext_b")?,
        face_indices,
    })
}

/// `[fonts.face_indices]`：六个槽各一个可选的非负整数。
fn parse_face_indices(path: &Path, table: &Table) -> Result<FontFaceIndices, DocError> {
    let mut indices = FontFaceIndices::default();
    for (key, value) in table {
        if !FACE_INDEX_KEYS.contains(&key.as_str()) {
            return Err(DocError::UnknownKey {
                path: path.to_path_buf(),
                key: key.clone(),
                allowed: FACE_INDEX_KEYS,
            });
        }
        let index = face_index(path, key, value)?;
        match key.as_str() {
            "xiao_biao_song" => indices.xiao_biao_song = Some(index),
            "fang_song" => indices.fang_song = Some(index),
            "hei_ti" => indices.hei_ti = Some(index),
            "kai_ti" => indices.kai_ti = Some(index),
            "song_ti" => indices.song_ti = Some(index),
            "ext_b" => indices.ext_b = Some(index),
            // 上面已按白名单拦过，走不到这里
            other => unreachable!("白名单之外的键 `{other}` 应已被拦下"),
        }
    }
    Ok(indices)
}

/// face 索引：非负整数。越界与负数在这里拦——`FontFaceIndices` 存的是 `u32`。
fn face_index(path: &Path, key: &str, value: &Value) -> Result<u32, DocError> {
    let Some(raw) = value.as_integer() else {
        return Err(DocError::WrongType {
            path: path.to_path_buf(),
            key: key.to_string(),
            expected: "非负整数",
            found: type_name(value),
        });
    };
    u32::try_from(raw).map_err(|_| DocError::WrongType {
        path: path.to_path_buf(),
        key: key.to_string(),
        expected: "非负整数",
        found: if raw < 0 {
            "负整数"
        } else {
            "超出 u32 范围的整数"
        },
    })
}

/// 必填路径的值：类型不对、空串分别报错（"在不在"已由调用方按 [`REQUIRED_ROLES`] 查过）。
fn required_path(path: &Path, value: &Value, key: &str) -> Result<PathBuf, DocError> {
    match value.as_str() {
        None => Err(DocError::WrongType {
            path: path.to_path_buf(),
            key: key.to_string(),
            expected: "字符串",
            found: type_name(value),
        }),
        Some("") => Err(DocError::Blank {
            path: path.to_path_buf(),
            key: key.to_string(),
        }),
        Some(text) => Ok(PathBuf::from(text)),
    }
}

/// 可选路径：缺省与空串都算未填（与属性的可选字段同一口径）。
fn optional_path(path: &Path, table: &Table, key: &str) -> Result<Option<PathBuf>, DocError> {
    match table.get(key) {
        None => Ok(None),
        Some(value) => match value.as_str() {
            None => Err(DocError::WrongType {
                path: path.to_path_buf(),
                key: key.to_string(),
                expected: "字符串",
                found: type_name(value),
            }),
            Some("") => Ok(None),
            Some(text) => Ok(Some(PathBuf::from(text))),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn label() -> &'static Path {
        Path::new("fonts.toml")
    }

    const FULL: &str = r#"
[fonts]
xiao_biao_song = "C:/fonts/方正小标宋简体.ttf"
fang_song = "C:/fonts/仿宋_GB2312.ttf"
hei_ti = "C:/Windows/Fonts/simhei.ttf"
kai_ti = "C:/fonts/楷体_GB2312.ttf"
song_ti = "C:/Windows/Fonts/simsun.ttc"
ext_b = "C:/Windows/Fonts/simsunb.ttf"

[fonts.face_indices]
song_ti = 1
ext_b = 2
"#;

    const MINIMAL: &str = r#"
[fonts]
xiao_biao_song = "a.ttf"
fang_song = "b.ttf"
hei_ti = "c.ttf"
kai_ti = "d.ttf"
song_ti = "e.ttc"
"#;

    #[test]
    fn a_full_config_maps_onto_font_config() {
        let config = parse_font_config(label(), FULL).expect("应能解析");
        assert_eq!(
            config.xiao_biao_song,
            PathBuf::from("C:/fonts/方正小标宋简体.ttf")
        );
        assert_eq!(config.song_ti, PathBuf::from("C:/Windows/Fonts/simsun.ttc"));
        assert_eq!(config.ext_b, Some(PathBuf::from("C:/Windows/Fonts/simsunb.ttf")));
        assert_eq!(config.face_indices.song_ti, Some(1));
        assert_eq!(config.face_indices.ext_b, Some(2));
        assert_eq!(config.face_indices.fang_song, None, "没写的槽取第 0 个 face");
    }

    #[test]
    fn ext_b_and_face_indices_are_optional() {
        let config = parse_font_config(label(), MINIMAL).expect("应能解析");
        assert_eq!(config.ext_b, None);
        assert_eq!(config.face_indices, FontFaceIndices::default());
    }

    #[test]
    fn an_empty_optional_path_counts_as_absent() {
        let text = MINIMAL.replace("song_ti = \"e.ttc\"", "song_ti = \"e.ttc\"\next_b = \"\"");
        let config = parse_font_config(label(), &text).expect("应能解析");
        assert_eq!(config.ext_b, None);
    }

    #[test]
    fn a_missing_role_is_rejected() {
        let text = MINIMAL.replace("kai_ti = \"d.ttf\"\n", "");
        let err = parse_font_config(label(), &text).expect_err("缺角色应报错");
        assert!(
            matches!(&err, DocError::Missing { key, .. } if key == "kai_ti"),
            "{err}"
        );
    }

    #[test]
    fn a_missing_fonts_table_is_rejected() {
        let err = parse_font_config(label(), "name = \"x\"\n").expect_err("缺 [fonts] 应报错");
        assert!(
            matches!(&err, DocError::UnknownKey { key, allowed, .. }
                if key == "name" && *allowed == ROOT_KEYS),
            "{err}"
        );

        let err = parse_font_config(label(), "").expect_err("空文件应报错");
        assert!(matches!(&err, DocError::Missing { key, .. } if key == "fonts"), "{err}");
    }

    #[test]
    fn keys_outside_the_whitelist_are_rejected() {
        let text = MINIMAL.replace("song_ti = \"e.ttc\"", "song_ti = \"e.ttc\"\nauthor = \"某人\"");
        let err = parse_font_config(label(), &text).expect_err("白名单外键应报错");
        assert!(
            matches!(&err, DocError::UnknownKey { key, allowed, .. }
                if key == "author" && *allowed == FONT_KEYS),
            "{err}"
        );

        let text = format!("{MINIMAL}\n[fonts.face_indices]\nunknown_slot = 1\n");
        let err = parse_font_config(label(), &text).expect_err("face 索引白名单外键应报错");
        assert!(
            matches!(&err, DocError::UnknownKey { key, allowed, .. }
                if key == "unknown_slot" && *allowed == FACE_INDEX_KEYS),
            "{err}"
        );
    }

    #[test]
    fn wrong_types_are_rejected() {
        let text = MINIMAL.replace("hei_ti = \"c.ttf\"", "hei_ti = 3");
        let err = parse_font_config(label(), &text).expect_err("路径不是字符串应报错");
        assert!(
            matches!(&err, DocError::WrongType { key, expected, found, .. }
                if key == "hei_ti" && *expected == "字符串" && *found == "整数"),
            "{err}"
        );

        let text = format!("{MINIMAL}\n[fonts.face_indices]\nsong_ti = \"1\"\n");
        let err = parse_font_config(label(), &text).expect_err("face 索引不是整数应报错");
        assert!(
            matches!(&err, DocError::WrongType { key, expected, found, .. }
                if key == "song_ti" && *expected == "非负整数" && *found == "字符串"),
            "{err}"
        );

        let err = parse_font_config(label(), "fonts = 1\n").expect_err("[fonts] 不是表应报错");
        assert!(
            matches!(&err, DocError::WrongType { key, .. } if key == "fonts"),
            "{err}"
        );

        let text = MINIMAL.replace("song_ti = \"e.ttc\"", "song_ti = \"e.ttc\"\nface_indices = 1");
        let err = parse_font_config(label(), &text).expect_err("face_indices 不是表应报错");
        assert!(
            matches!(&err, DocError::WrongType { key, .. } if key == "face_indices"),
            "{err}"
        );
    }

    #[test]
    fn negative_and_oversized_face_indices_are_rejected() {
        let text = format!("{MINIMAL}\n[fonts.face_indices]\nsong_ti = -1\n");
        let err = parse_font_config(label(), &text).expect_err("负 face 索引应报错");
        assert!(
            matches!(&err, DocError::WrongType { expected, found, .. }
                if *expected == "非负整数" && *found == "负整数"),
            "{err}"
        );

        let text = format!("{MINIMAL}\n[fonts.face_indices]\nsong_ti = 4294967296\n");
        let err = parse_font_config(label(), &text).expect_err("超范围 face 索引应报错");
        assert!(
            matches!(&err, DocError::WrongType { found, .. } if *found == "超出 u32 范围的整数"),
            "{err}"
        );
    }

    #[test]
    fn a_blank_required_path_is_rejected() {
        let text = MINIMAL.replace("fang_song = \"b.ttf\"", "fang_song = \"\"");
        let err = parse_font_config(label(), &text).expect_err("必填路径空串应报错");
        assert!(
            matches!(&err, DocError::Blank { key, .. } if key == "fang_song"),
            "{err}"
        );
    }

    #[test]
    fn broken_toml_and_unreadable_files_are_rejected() {
        let err = parse_font_config(label(), "[fonts").expect_err("非 TOML 应报错");
        assert!(matches!(&err, DocError::Toml { .. }), "{err}");

        let err = load_font_config(Path::new("这个文件一定不存在.toml"))
            .expect_err("读不出的文件应报错");
        assert!(matches!(&err, DocError::Unreadable { .. }), "{err}");
    }

    #[test]
    fn every_required_role_is_named_in_the_constant() {
        // 键名表与 `FontConfig` 字段同形：五个必填角色必须都在白名单里
        for role in REQUIRED_ROLES {
            assert!(FONT_KEYS.contains(role), "{role} 不在 [fonts] 白名单里");
            assert!(FACE_INDEX_KEYS.contains(role), "{role} 不在 face 索引白名单里");
        }
    }

    fn temp_font_path(tag: &str) -> PathBuf {
        static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let seq = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        std::env::temp_dir()
            .join(format!("dnx-font-save-{}-{seq}", std::process::id()))
            .join(tag)
            .join("fonts.toml")
    }

    #[test]
    fn save_round_trips_through_load_font_config() {
        let config = FontConfig {
            xiao_biao_song: PathBuf::from(r"C:\fonts\小标宋.ttf"),
            fang_song: PathBuf::from(r"C:\fonts\仿宋_GB2312.ttf"),
            hei_ti: PathBuf::from(r"C:\fonts\黑体.ttf"),
            kai_ti: PathBuf::from(r"C:\fonts\楷体_GB2312.ttf"),
            song_ti: PathBuf::from(r"C:\fonts\simsun.ttc"),
            ext_b: Some(PathBuf::from(r"C:\fonts\simsunb.ttf")),
            face_indices: FontFaceIndices {
                song_ti: Some(1),
                ext_b: Some(0),
                ..FontFaceIndices::default()
            },
        };
        let path = temp_font_path("roundtrip");
        save_font_config(&path, &config).expect("写入应成功");

        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("xiao_biao_song = 'C:\\fonts\\小标宋.ttf'"), "{text}");
        assert!(text.contains("[fonts.face_indices]"), "{text}");

        let loaded = load_font_config(&path).expect("写出的文件应能读回");
        assert_eq!(loaded, config);
        std::fs::remove_dir_all(path.parent().unwrap().parent().unwrap()).ok();
    }

    #[test]
    fn chinese_space_and_single_quote_paths_round_trip() {
        let config = FontConfig {
            xiao_biao_song: PathBuf::from("D:/我的 字体/方正 小标宋's.ttf"),
            fang_song: PathBuf::from("D:/我的 字体/仿宋 GB2312.ttf"),
            hei_ti: PathBuf::from("D:/我的 字体/simhei.ttf"),
            kai_ti: PathBuf::from("D:/我的 字体/楷体.ttf"),
            song_ti: PathBuf::from("D:/我的 字体/宋体 集合.ttc"),
            ext_b: None,
            face_indices: FontFaceIndices::default(),
        };
        let path = temp_font_path("chinese-space-quote");
        save_font_config(&path, &config).expect("中文空格路径写入应成功");
        let loaded = load_font_config(&path).expect("中文与单引号路径应原样读回");
        assert_eq!(loaded, config);
        std::fs::remove_dir_all(path.parent().unwrap().parent().unwrap()).ok();
    }

    #[test]
    fn none_fields_and_all_none_face_indices_are_omitted() {
        let config = FontConfig {
            xiao_biao_song: PathBuf::from("a.ttf"),
            fang_song: PathBuf::from("b.ttf"),
            hei_ti: PathBuf::from("c.ttf"),
            kai_ti: PathBuf::from("d.ttf"),
            song_ti: PathBuf::from("e.ttc"),
            ext_b: None,
            face_indices: FontFaceIndices::default(),
        };
        let path = temp_font_path("omit-none");
        save_font_config(&path, &config).expect("写入应成功");
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(!text.contains("ext_b"), "ext_b 为 None 不应写: {text}");
        assert!(
            !text.contains("[fonts.face_indices]"),
            "全 None 的 face_indices 不应写该表: {text}"
        );
        assert_eq!(load_font_config(&path).unwrap(), config);
        std::fs::remove_dir_all(path.parent().unwrap().parent().unwrap()).ok();
    }

    #[test]
    fn save_does_not_require_font_files_to_exist_and_overwrites_atomically() {
        let path = temp_font_path("nonexistent-fonts");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "旧内容").unwrap();
        let config = FontConfig {
            xiao_biao_song: PathBuf::from(r"Z:\不存在的目录\1.ttf"),
            fang_song: PathBuf::from(r"Z:\不存在的目录\2.ttf"),
            hei_ti: PathBuf::from(r"Z:\不存在的目录\3.ttf"),
            kai_ti: PathBuf::from(r"Z:\不存在的目录\4.ttf"),
            song_ti: PathBuf::from(r"Z:\不存在的目录\5.ttc"),
            ext_b: None,
            face_indices: FontFaceIndices::default(),
        };
        save_font_config(&path, &config).expect("不存在的字体路径也应写盘成功");
        assert_eq!(load_font_config(&path).unwrap(), config);
        std::fs::remove_dir_all(path.parent().unwrap().parent().unwrap()).ok();
    }
}
