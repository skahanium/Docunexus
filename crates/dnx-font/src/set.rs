//! 五个公文角色字体 + 一个扩展 B 补充源。
//!
//! 字段布局照 `dnx-core::FontFamilies` 的样式用**五个显式字段**而不是 map——
//! 契约层的原话是"零依赖、顺序确定，角色增删时编译器强制同步"。
//!
//! **扩展 B 字体不进 `FontFamilies`、不写进 docx**：docx 里一个 run 只有一个
//! `eastAsia` 字体，Word 自己会回退；扩展 B 字体（`simsunb.ttf`，C-21）的唯一作用是
//! 缺字检测时判定"这个字有没有字体能出"。它只在 [`FontSet::missing_chars`] 里参与覆盖率判定。

use std::path::{Path, PathBuf};

use dnx_core::{FontFamilies, FontRole};

use crate::error::FontError;
use crate::font::{FontMetrics, LoadedFont};

/// 六个字体槽各自的 face 索引（集合文件 TTC 才需要）。
///
/// 每个字段 `None` 明确表示取该文件第 0 个 face；`Some(i)` 用于非 0 face
/// （如 `simsun.ttc` 的次要 face）。`faces(path)` 能列出集合里有哪些家族名。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct FontFaceIndices {
    /// 小标宋在集合文件里的 face 索引。
    pub xiao_biao_song: Option<u32>,
    /// 仿宋在集合文件里的 face 索引。
    pub fang_song: Option<u32>,
    /// 黑体在集合文件里的 face 索引。
    pub hei_ti: Option<u32>,
    /// 楷体在集合文件里的 face 索引。
    pub kai_ti: Option<u32>,
    /// 宋体在集合文件里的 face 索引。
    pub song_ti: Option<u32>,
    /// 扩展 B 补充字体在集合文件里的 face 索引。
    pub ext_b: Option<u32>,
}

/// 字体配置：五个角色的文件路径 + 可选的扩展 B 补充源（C-18、C-21）。
///
/// 字段全 `pub`、结构体字面量构造——与契约层一致，不给 `new()` / builder / `Default`。
/// 集合文件（TTC）默认取第 0 个 face；非 0 face 由 [`FontFaceIndices`] 指定。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FontConfig {
    /// 小标宋：公文标题。
    pub xiao_biao_song: PathBuf,
    /// 仿宋：正文、四级标题、落款。
    pub fang_song: PathBuf,
    /// 黑体：一级标题。
    pub hei_ti: PathBuf,
    /// 楷体：二级标题。
    pub kai_ti: PathBuf,
    /// 宋体：页码。
    pub song_ti: PathBuf,
    /// CJK 扩展 B 区补充字体；只在缺字判定里参与，不产出 family name。
    pub ext_b: Option<PathBuf>,
    /// 各字体槽的 face 索引；`Default` 即全为 `None`（都取第 0 个 face）。
    pub face_indices: FontFaceIndices,
}

/// 一套可用的公文字体。
///
/// 字段全 `pub`，构造用结构体字面量——与契约层一致，不给 `new()` / builder / `Default`。
///
/// **不派生 `Clone` / `PartialEq` / `Eq`**：六个 [`LoadedFont`] 就是六份字体字节
/// （几十 MB），克隆与逐字节比较都是误用。
#[derive(Debug)]
pub struct FontSet {
    /// 小标宋：公文标题。
    pub xiao_biao_song: LoadedFont,
    /// 仿宋：正文、四级标题、落款。
    pub fang_song: LoadedFont,
    /// 黑体：一级标题。
    pub hei_ti: LoadedFont,
    /// 楷体：二级标题。
    pub kai_ti: LoadedFont,
    /// 宋体：页码。
    pub song_ti: LoadedFont,
    /// CJK 扩展 B 区补充字体（C-21）。只在缺字判定里参与，不产出 family name。
    pub ext_b: Option<LoadedFont>,
}

impl FontSet {
    /// 按配置加载六个字体。
    ///
    /// **任一失败即整体失败**，但**每个坏掉的文件都带回来**——用户一次看到所有缺的
    /// 文件，不是修一个报一个。整体失败是必须的：缺字判定要五个角色齐全才有意义，
    /// 少一个角色就没法判断"这个字有没有字体能出"。
    pub fn load(config: &FontConfig) -> Result<FontSet, Vec<FontError>> {
        let mut errors = Vec::new();
        let mut open = |path: &Path, index: Option<u32>| {
            let result = match index {
                Some(index) => LoadedFont::open_index(path, index),
                None => LoadedFont::open(path),
            };
            match result {
                Ok(font) => Some(font),
                Err(err) => {
                    errors.push(err);
                    None
                }
            }
        };
        let xiao_biao_song = open(
            &config.xiao_biao_song,
            config.face_indices.xiao_biao_song,
        );
        let fang_song = open(&config.fang_song, config.face_indices.fang_song);
        let hei_ti = open(&config.hei_ti, config.face_indices.hei_ti);
        let kai_ti = open(&config.kai_ti, config.face_indices.kai_ti);
        let song_ti = open(&config.song_ti, config.face_indices.song_ti);
        let ext_b = match config.ext_b.as_deref() {
            Some(path) => open(path, config.face_indices.ext_b),
            None => None,
        };

        if !errors.is_empty() {
            return Err(errors);
        }
        match (xiao_biao_song, fang_song, hei_ti, kai_ti, song_ti) {
            (Some(xiao_biao_song), Some(fang_song), Some(hei_ti), Some(kai_ti), Some(song_ti)) => {
                Ok(FontSet {
                    xiao_biao_song,
                    fang_song,
                    hei_ti,
                    kai_ti,
                    song_ti,
                    ext_b,
                })
            }
            _ => unreachable!("上面已确保 errors 为空，五个必选字体不可能缺"),
        }
    }

    /// 某个角色对应的字体。
    pub fn font(&self, role: FontRole) -> &LoadedFont {
        match role {
            FontRole::XiaoBiaoSong => &self.xiao_biao_song,
            FontRole::FangSong => &self.fang_song,
            FontRole::HeiTi => &self.hei_ti,
            FontRole::KaiTi => &self.kai_ti,
            FontRole::SongTi => &self.song_ti,
        }
    }

    /// 产出契约层的 `FontFamilies`，供 `dnx-docx` 写 `w:rFonts`。
    ///
    /// 每个角色写的是**系统注册显示名**（Word 字体表口径）。字体文件的 name ID 1 可能有好几条
    /// 记录（`仿宋_GB2312.ttf` 同时有 `FangSong_GB2312` 与 `仿宋_GB2312`），GDI 的字体映射器
    /// 对两条都原样返回，但 **Word 只认注册显示名**——写英文那条，Word 打开后显示的是另一个
    /// 名字（D-02 实测）。所以逐条比对注册显示名，取第一条命中的。
    ///
    /// 一条都不命中时退回第一条（不猜），由 `dnx-doc` 的已安装检测报未安装（C-62）——
    /// 这里只负责挑名字，不做判定。枚举失败时同样退回第一条：宁可让 C-62 报未安装，
    /// 也不写一个 Word 认不出的名字。
    pub fn families(&self) -> FontFamilies {
        // 枚举一次、五个角色共用：枚举要过一遍系统全部字体，逐角色重做是白花时间。
        let registered = crate::registered_names().unwrap_or_default();
        FontFamilies {
            xiao_biao_song: self.registered_name(FontRole::XiaoBiaoSong, &registered),
            fang_song: self.registered_name(FontRole::FangSong, &registered),
            hei_ti: self.registered_name(FontRole::HeiTi, &registered),
            kai_ti: self.registered_name(FontRole::KaiTi, &registered),
            song_ti: self.registered_name(FontRole::SongTi, &registered),
        }
    }

    /// 一个角色写进 docx 的名字：候选里第一条在注册显示名里的。
    fn registered_name(&self, role: FontRole, registered: &[String]) -> String {
        let font = self.font(role);
        font.family_names()
            .iter()
            .find(|candidate| {
                registered
                    .iter()
                    .any(|name| name.eq_ignore_ascii_case(candidate))
            })
            .cloned()
            .unwrap_or_else(|| font.family_name().to_string())
    }

    /// 用某个角色排 `text` 时缺哪些字，去重后按出现顺序返回。
    ///
    /// 角色主字体与扩展 B 补充源都覆盖不到才算缺字。
    pub fn missing_chars(&self, role: FontRole, text: &str) -> Vec<char> {
        let mut missing = self.font(role).missing_chars(text);
        if let Some(ext_b) = &self.ext_b {
            missing.retain(|&ch| !ext_b.covers(ch));
        }
        missing
    }

    /// 某个角色在某个字号下的行度量。
    pub fn metrics(&self, role: FontRole, size_pt: f64) -> FontMetrics {
        self.font(role).metrics(size_pt)
    }

    /// 按目标 `families` 构造一份用于校验的有效 `FontSet`（C-20 闭环）。
    ///
    /// 模板覆盖了某些角色的 family name 时，仅对发生变动的角色通过 GDI `GetFontData`
    /// 读取已安装字体的原始 sfnt 字节流并替换对应 [`LoadedFont`]；未覆盖角色零拷贝复用
    /// （底层字节 `Arc<[u8]>` 共享），`ext_b` 保持不变。任一覆盖角色加载失败时收集全部错误返回。
    pub fn with_family_overrides(&self, families: &FontFamilies) -> Result<Self, Vec<FontError>> {
        let base = self.families();
        let mut errors = Vec::new();
        let mut pick = |role: FontRole| -> Option<LoadedFont> {
            let wanted = families.get(role);
            if wanted.eq_ignore_ascii_case(base.get(role)) {
                return Some(self.font(role).clone());
            }
            match crate::load_installed_font_bytes(wanted).and_then(|bytes| {
                LoadedFont::from_bytes_for_family(format!("system:{wanted}"), bytes, wanted)
            }) {
                Ok(font) => Some(font),
                Err(err) => {
                    errors.push(err);
                    None
                }
            }
        };

        let xiao_biao_song = pick(FontRole::XiaoBiaoSong);
        let fang_song = pick(FontRole::FangSong);
        let hei_ti = pick(FontRole::HeiTi);
        let kai_ti = pick(FontRole::KaiTi);
        let song_ti = pick(FontRole::SongTi);

        if !errors.is_empty() {
            return Err(errors);
        }
        Ok(FontSet {
            xiao_biao_song: xiao_biao_song.expect("errors 为空时必有值"),
            fang_song: fang_song.expect("errors 为空时必有值"),
            hei_ti: hei_ti.expect("errors 为空时必有值"),
            kai_ti: kai_ti.expect("errors 为空时必有值"),
            song_ti: song_ti.expect("errors 为空时必有值"),
            ext_b: self.ext_b.clone(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_fonts::catalog;

    /// 测试里不需要真的小标宋（本机不一定装），角色位复用现有字体即可。
    fn set_with(ext_b: Option<LoadedFont>) -> FontSet {
        let catalog = catalog();
        FontSet {
            xiao_biao_song: catalog.cjk.font.clone(),
            fang_song: catalog.cjk.font.clone(),
            hei_ti: catalog.cjk.font.clone(),
            kai_ti: catalog.cjk.font.clone(),
            song_ti: catalog.ttc.font.clone(),
            ext_b,
        }
    }

    /// 与 [`set_with`] 同样取巧的配置，给 [`FontSet::load`] 用。
    fn config_with(ext_b: Option<&Path>) -> FontConfig {
        let catalog = catalog();
        FontConfig {
            xiao_biao_song: catalog.cjk.path.clone(),
            fang_song: catalog.cjk.path.clone(),
            hei_ti: catalog.cjk.path.clone(),
            kai_ti: catalog.cjk.path.clone(),
            song_ti: catalog.ttc.path.clone(),
            ext_b: ext_b.map(Path::to_path_buf),
            face_indices: FontFaceIndices::default(),
        }
    }

    #[test]
    fn loading_a_full_config_yields_a_usable_set() {
        let catalog = catalog();
        let set = FontSet::load(&config_with(Some(&catalog.ext_b.path))).unwrap();
        assert!(set.ext_b.is_some(), "扩展 B 字体应加载进来");
        assert_eq!(
            set.font(FontRole::HeiTi).family_name(),
            catalog.cjk.font.family_name()
        );
    }

    #[test]
    fn one_missing_font_fails_the_whole_load_and_names_the_path() {
        let mut config = config_with(None);
        config.hei_ti = crate::fixture("这个字体不存在.ttf");
        let errors = FontSet::load(&config).unwrap_err();
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert!(
            errors[0].to_string().contains("这个字体不存在.ttf"),
            "{}",
            errors[0]
        );
    }

    #[test]
    fn every_broken_font_is_reported_not_just_the_first() {
        let mut config = config_with(None);
        config.hei_ti = crate::fixture("缺一.ttf");
        config.kai_ti = crate::fixture("缺二.ttf");
        let errors = FontSet::load(&config).unwrap_err();
        assert_eq!(errors.len(), 2, "{errors:?}");
        let text = errors
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join("\n");
        assert!(text.contains("缺一.ttf"), "{text}");
        assert!(text.contains("缺二.ttf"), "{text}");
    }

    #[test]
    fn missing_ext_b_font_fails_the_whole_load() {
        // C-19 / C-21：即使五个主角色齐全，配置了损坏/缺失的扩展 B 也不得静默丢掉错误。
        let config = config_with(Some(Path::new("不存在的扩展B.ttf")));
        let errors = FontSet::load(&config).unwrap_err();
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert!(
            errors[0].to_string().contains("不存在的扩展B.ttf"),
            "{}",
            errors[0]
        );
    }

    #[test]
    fn ext_b_font_covers_what_the_role_font_lacks() {
        // C-21：扩展 B 区字体必须显式追加，否则 𠀀 会静默变成豆腐块。
        let text = "𠀀𠀁";
        let without = set_with(None);
        assert_eq!(without.missing_chars(FontRole::FangSong, text), vec!['𠀀', '𠀁']);

        let with = set_with(Some(catalog().ext_b.font.clone()));
        assert!(
            with.missing_chars(FontRole::FangSong, text).is_empty(),
            "加了扩展 B 字体之后仍报缺字：{:?}",
            with.missing_chars(FontRole::FangSong, text)
        );
    }

    #[test]
    fn ext_b_font_does_not_hide_real_gaps() {
        // 扩展 B 只补它自己覆盖得到的字；它没有的字仍然要报出来。
        let with = set_with(Some(catalog().ext_b.font.clone()));
        let missing = with.missing_chars(FontRole::FangSong, "\u{10FFFF}");
        assert_eq!(missing, vec!['\u{10FFFF}']);
    }

    #[test]
    fn families_carry_a_registered_name() {
        let set = set_with(None);
        let families = set.families();
        for role in FontRole::ALL {
            let name = families.get(role);
            assert!(
                crate::is_installed(name).expect("GDI 枚举应可用"),
                "{role:?} 写进 docx 的名字不在注册显示名里（Word 认不出）：{name}"
            );
            // 写进去的名字必须是这个字体文件自己带的候选之一，不能是凭空来的。
            assert!(
                set.font(role).family_names().iter().any(|candidate| candidate == name),
                "{role:?} 的 {name} 不在该字体的候选里：{:?}",
                set.font(role).family_names()
            );
        }
    }

    #[test]
    fn family_overrides_load_system_glyphs_for_changed_roles() {
        let base = set_with(None);
        assert!(base.missing_chars(FontRole::FangSong, "通知").is_empty());

        let mut families = base.families();
        families.fang_song = catalog().non_cjk.registered_name().to_string();
        let overridden = base.with_family_overrides(&families).unwrap();
        // 覆盖字体不覆盖中文：证明缺字检查确实走的是模板覆盖后的真实字形表。
        assert_eq!(
            overridden.missing_chars(FontRole::FangSong, "通知"),
            vec!['通', '知']
        );
        // 未覆盖角色保持可用
        assert!(overridden.missing_chars(FontRole::HeiTi, "通知").is_empty());
    }

    #[test]
    fn face_index_selects_non_zero_face_in_a_collection() {
        // D-14：集合文件可以通过 FontFaceIndices 指定非 0 的 face。
        let catalog = catalog();
        let face_one = LoadedFont::open_index(&catalog.ttc.path, 1).unwrap();
        let mut config = config_with(None);
        config.song_ti = catalog.ttc.path.clone();
        config.face_indices.song_ti = Some(1);
        let loaded = FontSet::load(&config).expect("face 1 应可加载");
        assert_eq!(
            loaded.font(FontRole::SongTi).family_name(),
            face_one.family_name()
        );
    }

    #[test]
    fn absent_face_index_still_selects_face_zero() {
        let catalog = catalog();
        let config = config_with(None);
        let loaded = FontSet::load(&config).expect("默认配置应可加载");
        assert_eq!(
            loaded.font(FontRole::SongTi).family_name(),
            catalog.ttc.font.family_name()
        );
    }

    #[test]
    fn out_of_range_face_index_is_reported() {
        let catalog = catalog();
        let mut config = config_with(None);
        config.song_ti = catalog.ttc.path.clone();
        config.face_indices.song_ti = Some(99);
        let errors = FontSet::load(&config).unwrap_err();
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert!(
            matches!(&errors[0], FontError::NoSuchFace { index, .. } if *index == 99),
            "{}",
            errors[0]
        );
        assert!(errors[0].to_string().contains("第 99 个"), "{}", errors[0]);
    }
}
