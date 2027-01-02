//! 单个字体文件：字节所有权、family name、字形覆盖与度量。
//!
//! **生命周期**：`skrifa::FontRef<'a>` 借用 `&'a [u8]`，不能自引用存进结构体。
//! 所以 [`LoadedFont`] 只持有字节，family name 在加载时读成 `String` 存好；
//! 覆盖与度量查询在方法内现场构造 `FontRef`——它只解析表目录，代价可忽略。
//!
//! **family name 有多条**：OpenType 的 name ID 1（`FAMILY_NAME`）按语言可以有好几条
//! 记录——实测 `simfang.ttf` 同时有 `FangSong`（en）与 `仿宋`（zh-Hans）。系统注册的
//! 是其中一条，所以 [`LoadedFont::family_names`] 把全部候选都留着，由
//! [`crate::FontSet::families`] 挑系统能原样解析的那一条写进 docx。name ID 16
//! （`TYPOGRAPHIC_FAMILY_NAME`）只读来供诊断，**不作为候选**。

use std::collections::HashSet;
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use skrifa::instance::{LocationRef, Size};
use skrifa::string::StringId;
use skrifa::{FontRef, MetadataProvider};

use crate::error::FontError;

/// 一个已加载的字体。
///
/// 底层字节由 `Arc<[u8]>` 共享：按角色覆盖模板字体时可以零拷贝复用未改动角色；
/// 仍**不派生 `PartialEq` / `Eq`**（逐字节比较几 MB 字体是误用），`Debug` 手写。
#[derive(Clone)]
pub struct LoadedFont {
    /// 文件原始字节。`FontRef` 每次查询时从这里构造。
    bytes: Arc<[u8]>,
    /// 加载时用的路径或来源标签，错误消息里要用。
    path: PathBuf,
    /// 这个 face 在文件里的索引；集合文件（TTC）大于 0。
    index: u32,
    /// name ID 1 的家族名（英文记录，没有英文就取第一条）。
    family: String,
    /// name ID 1 的全部家族名记录，按字体文件里的顺序、去重。
    family_names: Vec<String>,
    /// name ID 16 的排版家族名；很多字体没有这一条。
    typographic_family: Option<String>,
}

/// 某个字号下的行度量，单位是磅。
///
/// 72 DPI 下 1 逻辑像素 = 1 磅（ADR-0008），所以 `Size::new(size_pt)` 拿到的就是磅。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FontMetrics {
    /// 每 em 的设计单位数。
    pub units_per_em: u16,
    /// 基线到对齐盒顶部的距离。
    pub ascent_pt: f64,
    /// 基线到对齐盒底部的距离。
    pub descent_pt: f64,
    /// 建议的行间额外间距。
    pub leading_pt: f64,
}

impl fmt::Debug for LoadedFont {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LoadedFont")
            .field("path", &self.path)
            .field("index", &self.index)
            .field("family", &self.family)
            .field("family_names", &self.family_names)
            .field("typographic_family", &self.typographic_family)
            .finish_non_exhaustive()
    }
}

impl LoadedFont {
    /// 按路径加载字体；集合文件（TTC）取第 0 个 face。
    pub fn open(path: &Path) -> Result<Self, FontError> {
        Self::open_index(path, 0)
    }

    /// 按路径加载集合文件里第 `index` 个 face。
    ///
    /// 单字体文件只能取 0；越界时错误里带上文件里实际有哪些家族名。
    pub fn open_index(path: &Path, index: u32) -> Result<Self, FontError> {
        let bytes = read_bytes(path)?;
        Self::from_bytes_index(path.to_path_buf(), bytes, index)
    }

    /// 从原始 sfnt / TTC 字节流加载字体（供 GDI `GetFontData` 读出的已安装字体用）。
    ///
    /// 若字节流是 `.ttc` 集合，按 `family`（忽略 ASCII 大小写）匹配对应的 face 索引，
    /// 避免集合里的次要字体（如 `simsun.ttc` 中的 `新宋体`）误取第 0 个 face。
    pub fn from_bytes_for_family(
        label: impl Into<PathBuf>,
        bytes: Vec<u8>,
        family: &str,
    ) -> Result<Self, FontError> {
        let path = label.into();
        let matched_index = FontRef::fonts(&bytes)
            .enumerate()
            .find_map(|(idx, face)| {
                let font = face.ok()?;
                let names = read_names(&font, StringId::FAMILY_NAME);
                names
                    .iter()
                    .any(|n| n.eq_ignore_ascii_case(family))
                    .then_some(idx as u32)
            })
            .unwrap_or(0);
        Self::from_bytes_index(path, bytes, matched_index)
    }

    fn from_bytes_index(path: PathBuf, bytes: Vec<u8>, index: u32) -> Result<Self, FontError> {
        let font = match FontRef::from_index(&bytes, index) {
            Ok(font) => font,
            Err(_) => {
                // 只在失败时才枚举文件里有什么——成功路径上白解析一遍全部 face 是浪费。
                return Err(FontError::NoSuchFace {
                    faces: faces_in(&bytes, &path)?,
                    path,
                    index,
                });
            }
        };
        let family = read_name(&font, StringId::FAMILY_NAME)
            .ok_or_else(|| FontError::NoFamilyName { path: path.clone() })?;
        Ok(LoadedFont {
            path,
            index,
            typographic_family: read_name(&font, StringId::TYPOGRAPHIC_FAMILY_NAME),
            family_names: read_names(&font, StringId::FAMILY_NAME),
            family,
            bytes: Arc::from(bytes),
        })
    }

    /// 列出文件里所有 face 的家族名，按索引顺序。
    ///
    /// 集合文件（TTC）里有多于一个 face；`simsun.ttc` 就是。索引对不上的 face 用
    /// 「（无家族名）」占位，保证返回的下标与 `open_index` 的 `index` 一致。
    pub fn faces(path: &Path) -> Result<Vec<String>, FontError> {
        let bytes = read_bytes(path)?;
        faces_in(&bytes, path)
    }

    /// 读文件里每个 face 的全部 name ID 1 家族名（按 face 索引顺序）。
    ///
    /// 与 [`LoadedFont::faces`] 不同：保留每个 face 的所有语言记录（如 `FangSong` 与 `仿宋`），
    /// 供本机字体探测按候选别名定位正确 face（S5.9 §3.1）；只读一次文件字节。
    pub fn all_face_family_names(path: &Path) -> Result<Vec<Vec<String>>, FontError> {
        let bytes = read_bytes(path)?;
        let faces: Vec<Vec<String>> = FontRef::fonts(&bytes)
            .map(|face| match face {
                Ok(font) => read_names(&font, StringId::FAMILY_NAME),
                Err(_) => Vec::new(),
            })
            .collect();
        if faces.is_empty() {
            return Err(FontError::Unparsable {
                path: path.to_path_buf(),
            });
        }
        if faces.iter().all(Vec::is_empty) {
            return Err(FontError::NoFamilyName {
                path: path.to_path_buf(),
            });
        }
        Ok(faces)
    }

    /// name ID 1 的家族名（英文记录，没有英文就取第一条）。
    ///
    /// **不一定能写进 docx**：系统注册的可能是不在这一条里的另一个语言版本
    /// （`simfang.ttf` 的英文叫 `FangSong`，系统注册的是 `仿宋`）。要写进 docx 的名字
    /// 用 [`LoadedFont::family_names`] 的候选交给 [`crate::FontSet::families`] 去挑。
    pub fn family_name(&self) -> &str {
        &self.family
    }

    /// name ID 1 的全部家族名记录，按字体文件里的顺序、去重。
    ///
    /// 候选只含 name ID 1；name ID 16 不作为候选（公文用不到"ID 1 解析不到而 ID 16
    /// 能解析"的字体，凭空加一层回退是给没出现过的需求写代码）。
    pub fn family_names(&self) -> &[String] {
        &self.family_names
    }

    /// name ID 16 的排版家族名；很多字体没有这一条。
    ///
    /// **不用于写 docx**——写的是 name ID 1。这一条留给诊断消息：ID 1 解析不到时
    /// 把它一起报出来，用户能看出配的文件对不对。
    pub fn typographic_family_name(&self) -> Option<&str> {
        self.typographic_family.as_deref()
    }

    /// 加载时用的路径。
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// 这个字体自己的 cmap 里有没有 `ch`。
    ///
    /// **不走回退链**（ADR-0002）：回退链不覆盖 CJK 扩展 B 区，靠它判定缺字会漏。
    pub fn covers(&self, ch: char) -> bool {
        self.font_ref().charmap().map(ch).is_some()
    }

    /// `text` 里这个字体覆盖不到的字符，去重后按出现顺序返回。
    ///
    /// C-20 要求"缺字必须报错并列出是哪几个字"，所以这里返回具体字符而不是布尔。
    pub fn missing_chars(&self, text: &str) -> Vec<char> {
        let font = self.font_ref();
        let charmap = font.charmap();
        let mut seen = HashSet::new();
        text.chars()
            .filter(|&ch| charmap.map(ch).is_none() && seen.insert(ch))
            .collect()
    }

    /// 某个字号下的行度量。
    pub fn metrics(&self, size_pt: f64) -> FontMetrics {
        let m = self
            .font_ref()
            .metrics(Size::new(size_pt as f32), LocationRef::default());
        FontMetrics {
            units_per_em: m.units_per_em,
            ascent_pt: f64::from(m.ascent),
            descent_pt: f64::from(m.descent),
            leading_pt: f64::from(m.leading),
        }
    }

    /// 某个字号下 `ch` 的前进宽度（磅）；字体没有这个字时返回 `None`。
    pub fn advance_pt(&self, ch: char, size_pt: f64) -> Option<f64> {
        let font = self.font_ref();
        let glyph = font.charmap().map(ch)?;
        let size = Size::new(size_pt as f32);
        font.glyph_metrics(size, LocationRef::default())
            .advance_width(glyph)
            .map(f64::from)
    }

    /// 现场构造 `FontRef`。
    ///
    /// 加载时已经验证过这个 face 可解析；这里失败只能是内部不变量被破坏，
    /// 按开发与解耦原则 §3.2「内部违反不变量是 bug」直接 panic，不悄悄补救。
    fn font_ref(&self) -> FontRef<'_> {
        FontRef::from_index(&self.bytes, self.index)
            .expect("加载时已验证该 face 可解析")
    }
}

/// 读文件字节；不存在与读不出来分开报错（错误消息带路径）。
fn read_bytes(path: &Path) -> Result<Vec<u8>, FontError> {
    if !path.exists() {
        return Err(FontError::NotFound {
            path: path.to_path_buf(),
        });
    }
    std::fs::read(path).map_err(|err| FontError::Unreadable {
        path: path.to_path_buf(),
        reason: err.to_string(),
    })
}

/// 文件里所有 face 的家族名，按索引顺序。
///
/// `FontRef::fonts` 对不是字体的数据返回空迭代器，所以空列表就是"不是字体"。
fn faces_in(bytes: &[u8], path: &Path) -> Result<Vec<String>, FontError> {
    let faces: Vec<String> = FontRef::fonts(bytes)
        .map(|face| match face {
            Ok(font) => read_name(&font, StringId::FAMILY_NAME)
                .unwrap_or_else(|| "（无家族名）".to_string()),
            Err(_) => "（无法解析）".to_string(),
        })
        .collect();
    if faces.is_empty() {
        return Err(FontError::Unparsable {
            path: path.to_path_buf(),
        });
    }
    Ok(faces)
}

/// 读某条 name ID 的字符串，取英文记录或第一条。
fn read_name(font: &FontRef<'_>, id: StringId) -> Option<String> {
    font.localized_strings(id)
        .english_or_first()
        .map(|name| name.to_string())
}

/// 读某条 name ID 的全部记录，按字体文件里的顺序、去重、丢掉空串。
///
/// name ID 1 按语言可以有好几条（`FangSong` / `仿宋`）；系统注册的是其中一条，
/// 所以候选要全留着，交给调用方挑系统认得的那一条。
fn read_names(font: &FontRef<'_>, id: StringId) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    for record in font.localized_strings(id) {
        let name = record.to_string();
        if !name.is_empty() && !names.contains(&name) {
            names.push(name);
        }
    }
    names
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_fonts::catalog;

    #[test]
    fn missing_file_is_reported_with_its_path() {
        let path = crate::fixture("这个字体不存在.ttf");
        let err = LoadedFont::open(&path).unwrap_err();
        assert!(matches!(err, FontError::NotFound { .. }), "{err}");
        assert!(err.to_string().contains("这个字体不存在.ttf"));
    }

    #[test]
    fn non_font_file_is_rejected() {
        // 用户字体目录里混着 codicon-charmap-0.0.36.json 这类非字体文件；
        // 判定"已安装"时不能把它们当字体，更不能当成功加载。
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/lib.rs");
        let err = LoadedFont::open(&path).unwrap_err();
        assert!(matches!(err, FontError::Unparsable { .. }), "{err}");
        assert!(err.to_string().contains("lib.rs"), "{err}");
    }

    #[test]
    fn family_name_comes_from_the_file() {
        let font = &catalog().ttf.font;
        assert!(!font.family_name().is_empty());
    }

    #[test]
    fn a_font_file_can_carry_several_family_names() {
        // 系统字体里存在 name ID 1 有多条语言记录的文件（如 simfang.ttf 的 FangSong / 仿宋）。
        // 系统注册的是其中一条，所以候选要全留着，由 FontSet::families 去挑。
        let font = &catalog().multi_name.font;
        assert!(font.family_names().len() > 1, "{:?}", font.family_names());
        assert!(
            font.family_names()
                .iter()
                .any(|name| name == font.family_name()),
            "第一条候选应当就是 family_name：{:?}",
            font.family_names()
        );
    }

    #[test]
    fn single_font_file_has_exactly_one_face() {
        let faces = LoadedFont::faces(&catalog().ttf.path).unwrap();
        assert_eq!(faces.len(), 1, "应找到一个单 face 字体文件：{faces:?}");
    }

    #[test]
    fn collection_file_lists_every_face() {
        // TrueType Collection：FontRef::new 吃不下，必须走 from_index。
        let path = &catalog().ttc.path;
        let faces = LoadedFont::faces(path).unwrap();
        assert!(faces.len() > 1, "应找到含多个 face 的集合文件：{faces:?}");
        let first = LoadedFont::open_index(path, 0).unwrap();
        assert_eq!(first.family_name(), faces[0]);
    }

    #[test]
    fn face_index_beyond_the_collection_lists_what_exists() {
        let path = &catalog().ttc.path;
        let err = LoadedFont::open_index(path, 99).unwrap_err();
        assert!(matches!(err, FontError::NoSuchFace { .. }), "{err}");
        assert!(err.to_string().contains("第 99 个"), "{err}");
    }

    #[test]
    fn ext_b_character_is_missing_from_cjk_font_alone() {
        let font = &catalog().cjk.font;
        assert_eq!(font.missing_chars("𠀀𠀀𠀁"), vec!['𠀀', '𠀁']);
    }

    #[test]
    fn common_characters_are_covered() {
        let font = &catalog().cjk.font;
        assert!(font.missing_chars("各地区、各部门要认真贯彻执行。").is_empty());
    }

    #[test]
    fn metrics_are_the_fonts_own_not_cpui_normalised() {
        // 回归：cpui 探针报告 §3.6 实测四个 CJK 字体的 ascent / descent 完全相同
        // （19.403 / 3.175），判定那是 cpui 的归一化 em 盒、不是字体真实度量。
        // 这里读到的必须是字体文件自己的值。
        //
        // 实测（16 磅）：simfang.ttf → units_per_em 256、ascent 13.75、descent −2.25、
        // leading 2.25。**descent 是负值**——skrifa 的约定是"基线到对齐盒底部的距离"，
        // 盒底在基线之下，所以带负号。动态挑来的字体 ascender + |descender| 不必刚好
        // 等于 1 em（例如很多字体大于 1 em），这里只断言字体自身度量的基本不变量。
        let catalog = catalog();
        for (label, font) in [
            ("ttf", &catalog.ttf.font),
            ("cjk", &catalog.cjk.font),
            ("ttc", &catalog.ttc.font),
        ] {
            let m = font.metrics(16.0);
            let normalised =
                (m.ascent_pt - 19.403).abs() < 0.01 && (m.descent_pt - 3.175).abs() < 0.01;
            assert!(!normalised, "{label} 读到了 cpui 那套归一化度量：{m:?}");
            assert!(m.units_per_em > 0, "{label}：{m:?}");
            assert!(m.ascent_pt > 0.0, "{label}：{m:?}");
            assert!(m.descent_pt < 0.0, "{label}：{m:?}");
            assert!(m.ascent_pt + m.descent_pt > 0.0, "{label}：{m:?}");
        }
    }

    #[test]
    fn advance_width_scales_with_size() {
        let font = &catalog().cjk.font;
        let at_16 = font.advance_pt('各', 16.0).expect("CJK 字体应有「各」");
        let at_32 = font.advance_pt('各', 32.0).expect("CJK 字体应有「各」");
        assert!((at_32 - at_16 * 2.0).abs() < 0.01, "{at_16} → {at_32}");
        assert!(font.advance_pt('𠀀', 16.0).is_none(), "CJK 字体没有 𠀀");
    }
}
