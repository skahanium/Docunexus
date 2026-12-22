//! 五个公文角色字体 + 一个扩展 B 补充源。
//!
//! 字段布局照 `dnx-core::FontFamilies` 的样式用**五个显式字段**而不是 map——
//! 契约层的原话是"零依赖、顺序确定，角色增删时编译器强制同步"。
//!
//! **扩展 B 字体不进 `FontFamilies`、不写进 docx**：docx 里一个 run 只有一个
//! `eastAsia` 字体，Word 自己会回退；扩展 B 字体（`simsunb.ttf`，C-21）的唯一作用是
//! 缺字检测时判定"这个字有没有字体能出"。它只在 [`FontSet::missing_chars`] 里参与覆盖率判定。

use dnx_core::{FontFamilies, FontRole};

use crate::font::{FontMetrics, LoadedFont};

/// 一套可用的公文字体。
///
/// 字段全 `pub`，构造用结构体字面量——与契约层一致，不给 `new()` / builder / `Default`。
#[derive(Debug, Clone, PartialEq, Eq)]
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
    /// 取的是 name ID 1；要不要改用 name ID 16 由调用方按已安装检测结果决定，
    /// 见 [`crate::installed`]。
    pub fn families(&self) -> FontFamilies {
        FontFamilies {
            xiao_biao_song: self.xiao_biao_song.family_name().to_string(),
            fang_song: self.fang_song.family_name().to_string(),
            hei_ti: self.hei_ti.family_name().to_string(),
            kai_ti: self.kai_ti.family_name().to_string(),
            song_ti: self.song_ti.family_name().to_string(),
        }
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
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixture;

    /// 测试里不需要真的小标宋（本机没装），角色位复用现有字体即可。
    fn set_with(ext_b: Option<LoadedFont>) -> FontSet {
        FontSet {
            xiao_biao_song: LoadedFont::open(&fixture("simfang.ttf")).unwrap(),
            fang_song: LoadedFont::open(&fixture("simfang.ttf")).unwrap(),
            hei_ti: LoadedFont::open(&fixture("simhei.ttf")).unwrap(),
            kai_ti: LoadedFont::open(&fixture("simkai.ttf")).unwrap(),
            song_ti: LoadedFont::open(&fixture("simsun.ttc")).unwrap(),
            ext_b,
        }
    }

    #[test]
    fn ext_b_font_covers_what_the_role_font_lacks() {
        // C-21：扩展 B 区字体必须显式追加，否则 𠀀 会静默变成豆腐块。
        let text = "𠀀𠀁";
        let without = set_with(None);
        assert_eq!(without.missing_chars(FontRole::FangSong, text), vec!['𠀀', '𠀁']);

        let with = set_with(Some(LoadedFont::open(&fixture("simsunb.ttf")).unwrap()));
        assert!(
            with.missing_chars(FontRole::FangSong, text).is_empty(),
            "加了 simsunb.ttf 之后仍报缺字：{:?}",
            with.missing_chars(FontRole::FangSong, text)
        );
    }

    #[test]
    fn ext_b_font_does_not_hide_real_gaps() {
        // 扩展 B 只补它自己覆盖得到的字；它没有的字仍然要报出来。
        let with = set_with(Some(LoadedFont::open(&fixture("simsunb.ttf")).unwrap()));
        let missing = with.missing_chars(FontRole::FangSong, "\u{10FFFF}");
        assert_eq!(missing, vec!['\u{10FFFF}']);
    }

    #[test]
    fn families_carries_one_name_per_role() {
        let families = set_with(None).families();
        assert_eq!(families.fang_song, set_with(None).font(FontRole::FangSong).family_name());
        assert_eq!(families.hei_ti, set_with(None).font(FontRole::HeiTi).family_name());
        assert_eq!(families.kai_ti, set_with(None).font(FontRole::KaiTi).family_name());
        assert_eq!(families.song_ti, set_with(None).font(FontRole::SongTi).family_name());
        assert_eq!(families.xiao_biao_song, set_with(None).font(FontRole::XiaoBiaoSong).family_name());
    }
}
