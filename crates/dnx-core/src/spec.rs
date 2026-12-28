//! 版式参数表（`Spec`）。
//!
//! 只存 `docs/长期/公文版式规范.md` 里的**源值**；派生量一律用方法算出来，不写死。
//! 字段级说明见 `docs/长期/核心管线.md` §5.1。
//!
//! **没有字符网格**（[ADR-0016]）：不设每行字数、不做字距压缩，排版引擎按字形实际宽度
//! 断行并做两端对齐。每页行数由固定行距与版心高共同决定。
//!
//! [ADR-0016]: ../../../docs/长期/ADR/0016-正文不强制每行28字采用自然字宽与固定行距.md

use crate::font::FontRole;
use crate::units::{mm_to_pt, mm_to_twips, pt_to_twips, round_to_i32};

/// 页面几何。源值单位是毫米（与 C-28 一致）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PageGeom {
    /// 页宽（A4 = 210）。
    pub width_mm: f64,
    /// 页高（A4 = 297）。
    pub height_mm: f64,
    /// 上边距（37）。
    pub margin_top_mm: f64,
    /// 下边距（35）。
    pub margin_bottom_mm: f64,
    /// 左边距 / 订口（28）。
    pub margin_left_mm: f64,
    /// 右边距（26）。
    pub margin_right_mm: f64,
    /// 页眉距页边的距离（15）。不使用页眉，这个值只是 `w:pgMar` 必填属性的占位。
    pub header_mm: f64,
    /// 页脚距页边的距离（24）。页码在页脚里。
    pub footer_mm: f64,
    /// 装订线（0，不做）。
    pub gutter_mm: f64,
}

/// 段落对齐。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Align {
    /// 左对齐（顶格）。
    Left,
    /// 居中。
    Center,
    /// 右对齐。
    Right,
    /// 两端对齐。
    Justify,
}

/// 行距规则（`w:lineRule`）。
///
/// 规则与行距**值**分开：值统一取 [`Spec::line_pt`]，规则按要素给。
/// `Spec::standard()` 里只有标题用 [`LineRule::AtLeast`]（二号小标宋自然行高 32.9 磅
/// > 28.8 磅），其余要素用 [`LineRule::Exact`]——依据见公文版式规范 §6。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineRule {
    /// 单倍行距（由字形决定）。
    Auto,
    /// 固定值：行框恰好是给定高度。
    Exact,
    /// 最小值：至少给定高度，字形更高则撑开。
    AtLeast,
}

impl LineRule {
    /// `w:lineRule` 的属性值。
    pub fn as_str(self) -> &'static str {
        match self {
            LineRule::Auto => "auto",
            LineRule::Exact => "exact",
            LineRule::AtLeast => "atLeast",
        }
    }
}

/// 单个公文要素的样式。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ElementStyle {
    /// 字体角色。
    pub font: FontRole,
    /// 字号（磅）。
    pub size_pt: f64,
    /// 是否加粗。
    pub bold: bool,
    /// 对齐。
    pub align: Align,
    /// 首行缩进，单位是字符数。
    pub first_line_indent_chars: f64,
    /// 行距规则。行距值不在这里，统一取 [`Spec::line_pt`]。
    pub line_rule: LineRule,
}

/// 九个公文要素各一份样式。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ElementStyles {
    /// 公文标题（取自属性，C-26）。
    pub title: ElementStyle,
    /// 正文。
    pub body: ElementStyle,
    /// 一级标题 `#`。
    pub heading1: ElementStyle,
    /// 二级标题 `##`。
    pub heading2: ElementStyle,
    /// 三级标题 `###`。
    pub heading3: ElementStyle,
    /// 四级标题 `####`。
    pub heading4: ElementStyle,
    /// 落款署名。
    pub signature: ElementStyle,
    /// 落款成文日期。
    pub date: ElementStyle,
    /// 页码。奇偶对齐由 [`PageNumber`] 决定，这里的 `align` 只是奇数页的默认值。
    pub page_number: ElementStyle,
}

/// 页码规则（C-32、C-33）。
///
/// **不含纵向位置**：页码行顶 = 下边距 − 页脚距 − 页脚行高，由 [`PageGeom::footer_mm`]
/// 与页码字体的行高派生（见公文版式规范 §7）。存一份数值会在改页脚距或换页码字体时漂移。
#[derive(Debug, Clone, PartialEq)]
pub struct PageNumber {
    /// 奇数页对齐（居右）。
    pub odd_align: Align,
    /// 偶数页对齐（居左）。
    pub even_align: Align,
    /// 与版心边缘的空距，单位是字符数（"空一字"）。
    pub inset_chars: f64,
    /// 格式模板，`{n}` 替换为页码数字。形如 `— 1 —`（待核实，V-04）。
    pub format: String,
    /// 分节时页码是否从 1 重新编页；默认 `false`（连续编页，C-32）。
    pub restart_per_section: bool,
}

/// docx 的 `w:pgMar` 四边（twips）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TwipsMargins {
    /// 上边距。
    pub top: i32,
    /// 右边距。
    pub right: i32,
    /// 下边距。
    pub bottom: i32,
    /// 左边距。
    pub left: i32,
}

/// 版式参数表。所有后端从这里取参数，不得在代码里另写一份。
#[derive(Debug, Clone, PartialEq)]
pub struct Spec {
    /// 页面几何（毫米）。
    pub page: PageGeom,
    /// 每页行数（22）。
    pub rows_per_page: u32,
    /// 正文固定行距（磅）。
    pub line_pt: f64,
    /// 要素样式表。
    pub styles: ElementStyles,
    /// 页码规则。
    pub page_number: PageNumber,
}

impl Spec {
    /// 当前实践值。数值来源与待核实项见 `docs/长期/公文版式规范.md`。
    pub fn standard() -> Self {
        let fang_song = |align: Align, indent: f64| ElementStyle {
            font: FontRole::FangSong,
            size_pt: 16.0,
            bold: false,
            align,
            first_line_indent_chars: indent,
            line_rule: LineRule::Exact,
        };
        Spec {
            page: PageGeom {
                width_mm: 210.0,
                height_mm: 297.0,
                margin_top_mm: 37.0,
                margin_bottom_mm: 35.0,
                margin_left_mm: 28.0,
                margin_right_mm: 26.0,
                header_mm: 15.0,
                footer_mm: 24.0,
                gutter_mm: 0.0,
            },
            rows_per_page: 22,
            line_pt: 28.8,
            styles: ElementStyles {
                title: ElementStyle {
                    font: FontRole::XiaoBiaoSong,
                    size_pt: 22.0,
                    bold: false,
                    align: Align::Center,
                    first_line_indent_chars: 0.0,
                    line_rule: LineRule::AtLeast,
                },
                body: fang_song(Align::Justify, 2.0),
                heading1: ElementStyle {
                    font: FontRole::HeiTi,
                    size_pt: 16.0,
                    bold: false,
                    align: Align::Left,
                    first_line_indent_chars: 0.0,
                    line_rule: LineRule::Exact,
                },
                heading2: ElementStyle {
                    font: FontRole::KaiTi,
                    size_pt: 16.0,
                    bold: false,
                    align: Align::Left,
                    first_line_indent_chars: 0.0,
                    line_rule: LineRule::Exact,
                },
                heading3: ElementStyle {
                    font: FontRole::FangSong,
                    size_pt: 16.0,
                    bold: true,
                    align: Align::Left,
                    first_line_indent_chars: 0.0,
                    line_rule: LineRule::Exact,
                },
                heading4: fang_song(Align::Left, 0.0),
                signature: fang_song(Align::Right, 0.0),
                date: fang_song(Align::Right, 0.0),
                page_number: ElementStyle {
                    font: FontRole::SongTi,
                    size_pt: 14.0,
                    bold: false,
                    align: Align::Right,
                    first_line_indent_chars: 0.0,
                    line_rule: LineRule::Exact,
                },
            },
            page_number: PageNumber {
                odd_align: Align::Right,
                even_align: Align::Left,
                inset_chars: 1.0,
                format: "— {n} —".to_string(),
                restart_per_section: false,
            },
        }
    }

    // ---- 内部坐标（磅，72 DPI）----

    /// 版心宽（毫米）。内部使用：对外只暴露磅与 twips 两种口径。
    fn text_width_mm(&self) -> f64 {
        self.page.width_mm - self.page.margin_left_mm - self.page.margin_right_mm
    }

    /// 版心高（毫米）。内部使用：对外只暴露磅与 twips 两种口径。
    fn text_height_mm(&self) -> f64 {
        self.page.height_mm - self.page.margin_top_mm - self.page.margin_bottom_mm
    }

    /// 版心宽（磅）。
    pub fn text_width_pt(&self) -> f64 {
        mm_to_pt(self.text_width_mm())
    }

    /// 版心高（磅）。
    pub fn text_height_pt(&self) -> f64 {
        mm_to_pt(self.text_height_mm())
    }

    // ---- docx（twips）----

    /// `w:pgSz`：（宽, 高）twips。
    pub fn docx_page_twips(&self) -> (i32, i32) {
        (
            round_to_i32(mm_to_twips(self.page.width_mm)),
            round_to_i32(mm_to_twips(self.page.height_mm)),
        )
    }

    /// `w:pgMar` 四边 twips。
    pub fn docx_margin_twips(&self) -> TwipsMargins {
        TwipsMargins {
            top: round_to_i32(mm_to_twips(self.page.margin_top_mm)),
            right: round_to_i32(mm_to_twips(self.page.margin_right_mm)),
            bottom: round_to_i32(mm_to_twips(self.page.margin_bottom_mm)),
            left: round_to_i32(mm_to_twips(self.page.margin_left_mm)),
        }
    }

    /// `w:pgMar` 的 `w:header`（twips）。不使用页眉，仅为必填属性占位。
    pub fn docx_header_twips(&self) -> i32 {
        round_to_i32(mm_to_twips(self.page.header_mm))
    }

    /// `w:pgMar` 的 `w:footer`（twips）。
    pub fn docx_footer_twips(&self) -> i32 {
        round_to_i32(mm_to_twips(self.page.footer_mm))
    }

    /// `w:pgMar` 的 `w:gutter`（twips）。
    pub fn docx_gutter_twips(&self) -> i32 {
        round_to_i32(mm_to_twips(self.page.gutter_mm))
    }

    /// 版心（twips）：**页 twips − 页边距 twips 的整数运算**。
    ///
    /// 不能由版心毫米数换算：156 毫米换算是 8844.09，而 `11906 − 1587 − 1474 = 8845`。
    /// 磅与 twips 因此各有权威来源，相差约 0.05 磅。
    pub fn docx_text_twips(&self) -> (i32, i32) {
        let (page_w, page_h) = self.docx_page_twips();
        let m = self.docx_margin_twips();
        (page_w - m.left - m.right, page_h - m.top - m.bottom)
    }

    /// `w:spacing w:line`（twips）：固定行距磅 × 20。
    pub fn docx_line_twips(&self) -> i32 {
        round_to_i32(pt_to_twips(self.line_pt))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec() -> Spec {
        Spec::standard()
    }

    #[test]
    fn page_geometry_twips_match_spec() {
        let s = spec();
        assert_eq!(s.docx_page_twips(), (11906, 16838));
        let m = s.docx_margin_twips();
        assert_eq!((m.top, m.right, m.bottom, m.left), (2098, 1474, 1984, 1587));
        assert_eq!(s.docx_text_twips(), (8845, 12756));
    }

    #[test]
    fn header_footer_and_gutter_twips_match_spec() {
        let s = spec();
        // 页眉 15 毫米、页脚 24 毫米、装订线 0
        assert_eq!(s.docx_header_twips(), 850);
        assert_eq!(s.docx_footer_twips(), 1361);
        assert_eq!(s.docx_gutter_twips(), 0);
    }

    #[test]
    fn footer_fits_inside_the_bottom_margin() {
        // 页脚区域必须在下边距之内，否则会挤压正文版心
        let s = spec();
        assert!(s.docx_footer_twips() < s.docx_margin_twips().bottom);
    }

    #[test]
    fn derived_pt_values_match_spec() {
        let s = spec();
        assert!((s.text_width_pt() - 442.20).abs() < 0.01);
        assert!((s.text_height_pt() - 637.80).abs() < 0.01);
    }

    #[test]
    fn fixed_line_spacing_is_576_twips() {
        assert_eq!(spec().docx_line_twips(), 576);
    }

    #[test]
    fn twenty_two_rows_fit_and_the_next_one_does_not() {
        let s = spec();
        let rows = f64::from(s.rows_per_page);
        assert!(rows * s.line_pt <= s.text_height_pt());
        assert!((rows + 1.0) * s.line_pt > s.text_height_pt());

        let (_, text_h_twips) = s.docx_text_twips();
        let rows_i = s.rows_per_page as i32;
        assert!(rows_i * s.docx_line_twips() <= text_h_twips);
        assert!((rows_i + 1) * s.docx_line_twips() > text_h_twips);
    }

    #[test]
    fn font_sizes_have_zero_quantization_error() {
        // 72 DPI 下字号被量化到 1/4 逻辑像素（ADR-0008），公文字号必须整除
        let s = spec();
        for size in [
            s.styles.title.size_pt,
            s.styles.body.size_pt,
            s.styles.heading1.size_pt,
            s.styles.page_number.size_pt,
        ] {
            assert_eq!(size * 4.0 % 1.0, 0.0, "字号 {size} 不是 1/4 像素的整数倍");
        }
    }

    #[test]
    fn element_styles_match_spec() {
        let s = spec();
        assert_eq!(s.styles.title.font, FontRole::XiaoBiaoSong);
        assert_eq!(s.styles.title.size_pt, 22.0);
        assert_eq!(s.styles.title.align, Align::Center);

        assert_eq!(s.styles.body.font, FontRole::FangSong);
        assert_eq!(s.styles.body.size_pt, 16.0);
        assert_eq!(s.styles.body.align, Align::Justify);
        assert_eq!(s.styles.body.first_line_indent_chars, 2.0);

        assert_eq!(s.styles.heading1.font, FontRole::HeiTi);
        assert_eq!(s.styles.heading2.font, FontRole::KaiTi);
        assert_eq!(s.styles.heading3.font, FontRole::FangSong);
        assert!(s.styles.heading3.bold);
        assert_eq!(s.styles.heading4.font, FontRole::FangSong);
        assert!(!s.styles.heading4.bold);

        assert_eq!(s.styles.signature.align, Align::Right);
        assert_eq!(s.styles.date.align, Align::Right);

        assert_eq!(s.styles.page_number.font, FontRole::SongTi);
        assert_eq!(s.styles.page_number.size_pt, 14.0);
    }

    #[test]
    fn page_number_odd_right_even_left() {
        let s = spec();
        assert_eq!(s.page_number.odd_align, Align::Right);
        assert_eq!(s.page_number.even_align, Align::Left);
    }

    #[test]
    fn only_the_title_uses_at_least_line_rule() {
        // 公文版式规范 §6：22 磅小标宋（标题、附件节标题）用 atLeast，其余用 exact。
        // 规则放契约层而不是写死在 dnx-docx，D-21 口径裁决后只改这里。
        let s = spec();
        assert_eq!(s.styles.title.line_rule, LineRule::AtLeast);
        for style in [
            s.styles.body,
            s.styles.heading1,
            s.styles.heading2,
            s.styles.heading3,
            s.styles.heading4,
            s.styles.signature,
            s.styles.date,
            s.styles.page_number,
        ] {
            assert_eq!(style.line_rule, LineRule::Exact);
        }
        assert_eq!(LineRule::AtLeast.as_str(), "atLeast");
        assert_eq!(LineRule::Exact.as_str(), "exact");
        assert_eq!(LineRule::Auto.as_str(), "auto");
    }
}
