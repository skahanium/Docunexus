//! 字体角色、字体名契约与字体 ID。

/// 公文用到的五种字体角色，对应 `docs/长期/公文版式规范.md` §5。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FontRole {
    /// 小标宋：公文标题。
    XiaoBiaoSong,
    /// 仿宋：正文、四级标题、落款。
    FangSong,
    /// 黑体：一级标题。
    HeiTi,
    /// 楷体：二级标题。
    KaiTi,
    /// 宋体：页码。
    SongTi,
}

impl FontRole {
    /// 全部角色。
    ///
    /// 遍历处用它而不是手写数组：角色增删时这里改一处，不会漏掉某个角色的检测——
    /// C-62 要防的正是"漏检一个角色 → Word 静默替换"。
    pub const ALL: [FontRole; 5] = [
        FontRole::XiaoBiaoSong,
        FontRole::FangSong,
        FontRole::HeiTi,
        FontRole::KaiTi,
        FontRole::SongTi,
    ];

    /// 角色在公文里的叫法，诊断消息用。
    pub fn label(self) -> &'static str {
        match self {
            FontRole::XiaoBiaoSong => "小标宋",
            FontRole::FangSong => "仿宋",
            FontRole::HeiTi => "黑体",
            FontRole::KaiTi => "楷体",
            FontRole::SongTi => "宋体",
        }
    }
}

/// 角色 → family name。名字从字体文件读出（C-62），不是配置里手写的。
///
/// 由 `dnx-font` 产出、`dnx-docx` 消费；`dnx-docx` 因此仍只依赖 `dnx-core`，
/// 它的 XML 单测也可以直接喂假字体名，不需要真实字体文件。
///
/// 用显式字段而不是 map：零依赖、顺序确定，角色增删时编译器强制同步。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FontFamilies {
    /// 小标宋的 family name。
    pub xiao_biao_song: String,
    /// 仿宋的 family name。
    pub fang_song: String,
    /// 黑体的 family name。
    pub hei_ti: String,
    /// 楷体的 family name。
    pub kai_ti: String,
    /// 宋体的 family name。
    pub song_ti: String,
}

impl FontFamilies {
    /// 取某个角色的 family name。
    pub fn get(&self, role: FontRole) -> &str {
        match role {
            FontRole::XiaoBiaoSong => &self.xiao_biao_song,
            FontRole::FangSong => &self.fang_song,
            FontRole::HeiTi => &self.hei_ti,
            FontRole::KaiTi => &self.kai_ti,
            FontRole::SongTi => &self.song_ti,
        }
    }
}

/// `dnx-font` 的 `FontSet` 索引；`DisplayList` 用它引用字体。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct FontId(pub u16);
