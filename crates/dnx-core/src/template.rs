//! 导出模板（`Template`）。
//!
//! **模板是 `Spec` 的另一种来源，不是第二套参数**（[ADR-0018]）：转换 `Template` →
//! (`Spec`, `FontFamilies`) 在 `dnx-doc` 完成，`dnx-docx` 只吃转换结果、不知道模板存在。
//! 这里只有数据结构——`dnx-core` 零依赖，没有 `toml`，加载与校验都在 `dnx-doc`。
//!
//! **字段名与 TOML 键同形**（公文版式规范 §11.1 的键名表是唯一出处）：`[styles.body] size_pt`
//! 对应 `Template::styles.body.size_pt`，不在两处各写一份键名。
//!
//! **全部字段是 `Option`**：`None` 表示"模板里没写这一项"，转换时回落 `Spec::standard()`
//! （版式参数）或 `FontSet::families()`（字体 family name）。缺字段不报错——手写模板不该被
//! 逼着填全（ADR-0018「需要注意」）。
//!
//! **字体按五个角色给，不按九要素给**：`FontFamilies` 只有五个角色字段，按要素给会引入
//! `Spec` 表达不了的语义（同一角色的两个要素用不同 family name）。所以这里只有
//! [`TemplateFonts`]，没有"每个要素一个字体字段"。
//!
//! **派生 `Default`（全 `None`）**：它表达"未填"，不是取值默认值——与 `Spec` 绝不能有
//! `Default` 是两回事（`Spec::default()` 会凭空造一套版式参数）。
//!
//! [ADR-0018]: ../../../docs/长期/ADR/0018-导出模板全局库只影响docx.md

use crate::spec::Align;

/// 一份导出模板。四节各自可选，整节没写就是 `None`。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Template {
    /// `[page]`：页面与行距（全局）。
    pub page: Option<TemplatePage>,
    /// `[fonts]`：五个角色的 family name。
    pub fonts: Option<TemplateFonts>,
    /// `[styles.*]`：八个要素的字号与对齐（页码在 [`Template::page_number`]）。
    pub styles: Option<TemplateStyles>,
    /// `[page_number]`：页码的字号、奇偶对齐、空一字与格式。
    pub page_number: Option<TemplatePageNumber>,
}

/// `[page]` 一节：四边页边距、页脚距与固定行距。
///
/// **不含**页宽页高（A4 不可调）、页眉距（不使用页眉，仅为 `w:pgMar` 必填属性占位）、
/// 装订线（不做）——白名单之外的 `Spec` 字段清单见公文版式规范 §11.5。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TemplatePage {
    /// 上边距（毫米）。
    pub margin_top_mm: Option<f64>,
    /// 下边距（毫米）。
    pub margin_bottom_mm: Option<f64>,
    /// 左边距 / 订口（毫米）。
    pub margin_left_mm: Option<f64>,
    /// 右边距（毫米）。
    pub margin_right_mm: Option<f64>,
    /// 页脚距页边的距离（毫米）。必须小于下边距。
    pub footer_mm: Option<f64>,
    /// 固定行距（磅），标题与正文共用。
    ///
    /// 对应 `Spec::line_pt`（不是 `PageGeom` 的字段），归在 `[page]` 下是为了避开
    /// "顶层键与表混排"的 TOML 顺序坑。
    pub line_pt: Option<f64>,
}

/// `[fonts]` 一节：五个角色各一个 family name（字符串）。
///
/// 写进 docx 的就是这个字符串——用户看得到、填得出的东西；`Spec` 那边的字体字段是
/// [`crate::FontRole`] 枚举，两者靠 [`crate::FontFamilies`] 衔接。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TemplateFonts {
    /// 小标宋：公文标题。
    pub xiao_biao_song: Option<String>,
    /// 仿宋：正文、四级标题、署名、成文日期。
    pub fang_song: Option<String>,
    /// 黑体：一级标题。
    pub hei_ti: Option<String>,
    /// 楷体：二级标题。
    pub kai_ti: Option<String>,
    /// 宋体：页码。
    pub song_ti: Option<String>,
}

/// `[styles.*]` 一节：某个要素的字号、对齐与（仅正文）首行缩进。
///
/// **加粗不可调**——三级标题的加粗是版式规范定的，不是模板参数；`indent_chars` 只有
/// `[styles.body]` 允许出现，写在别的要素下即视为白名单外的键（`dnx-doc` 加载时拦）。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TemplateStyle {
    /// 字号（磅）。
    pub size_pt: Option<f64>,
    /// 对齐。
    pub align: Option<Align>,
    /// 首行缩进（字符数）。**只有正文有这一项。**
    pub indent_chars: Option<f64>,
}

/// `[styles.*]` 八个要素各一节（页码不在这里，见 [`TemplatePageNumber`]）。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TemplateStyles {
    /// 公文标题（取自属性，C-26）。
    pub title: Option<TemplateStyle>,
    /// 正文。
    pub body: Option<TemplateStyle>,
    /// 一级标题 `#`。
    pub heading1: Option<TemplateStyle>,
    /// 二级标题 `##`。
    pub heading2: Option<TemplateStyle>,
    /// 三级标题 `###`。
    pub heading3: Option<TemplateStyle>,
    /// 四级标题 `####`。
    pub heading4: Option<TemplateStyle>,
    /// 落款署名。
    pub signature: Option<TemplateStyle>,
    /// 落款成文日期。
    pub date: Option<TemplateStyle>,
}

/// `[page_number]` 一节：页码的字号、奇偶对齐、空一字与格式。
///
/// 字号落在 `Spec::styles.page_number.size_pt`，其余落在 `Spec::page_number`；
/// **`styles.page_number.align` 不可调**——页码对齐由奇偶对齐决定。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TemplatePageNumber {
    /// 页码字号（磅）。
    pub size_pt: Option<f64>,
    /// 奇数页对齐。
    pub odd_align: Option<Align>,
    /// 偶数页对齐。
    pub even_align: Option<Align>,
    /// 与版心边缘的空距（字符数，"空一字"）。
    pub inset_chars: Option<f64>,
    /// 格式，`{n}` 替换为页码数字；必须恰好含一个 `{n}`。
    pub format: Option<String>,
    /// 分节时页码是否从 1 重新编页（C-32）。
    pub restart_per_section: Option<bool>,
}
