//! 版式参数表（`Spec`）。
//!
//! 只存 `docs/长期/公文版式规范.md` 里的**源值**；派生量一律用方法算出来，不写死。
//! 数值来源与待核实项见该文档；字段级说明见 `docs/长期/核心管线.md` §5.1。

use crate::font::FontRole;
use crate::units::{floor_to_i32, mm_to_pt, mm_to_twips, pt_to_twips, round_to_i32};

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
}

/// 网格：每行字数、每页行数（C-29）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Grid {
    /// 每行字数（28）。
    pub cols: u32,
    /// 每页行数（22）。
    pub rows: u32,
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
#[derive(Debug, Clone, PartialEq)]
pub struct PageNumber {
    /// 奇数页对齐（居右）。
    pub odd_align: Align,
    /// 偶数页对齐（居左）。
    pub even_align: Align,
    /// 与版心边缘的空距，单位是字符数（"空一字"）。
    pub inset_chars: f64,
    /// 页码基线在版心下边缘之下多少毫米（待核实）。
    pub below_text_block_mm: f64,
    /// 格式模板，`{n}` 替换为页码数字。形如 `— 1 —`（待核实，V-04）。
    pub format: String,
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
    /// 网格。
    pub grid: Grid,
    /// 正文固定行距（磅）。
    pub line_pt: f64,
    /// 要素样式表。
    pub styles: ElementStyles,
    /// 页码规则。
    pub page_number: PageNumber,
}

impl Spec {
    /// 当前国标实践值。数值来源与待核实项见 `docs/长期/公文版式规范.md`。
    pub fn standard() -> Self {
        let fang_song = |align: Align, indent: f64| ElementStyle {
            font: FontRole::FangSong,
            size_pt: 16.0,
            bold: false,
            align,
            first_line_indent_chars: indent,
        };
        Spec {
            page: PageGeom {
                width_mm: 210.0,
                height_mm: 297.0,
                margin_top_mm: 37.0,
                margin_bottom_mm: 35.0,
                margin_left_mm: 28.0,
                margin_right_mm: 26.0,
            },
            grid: Grid { cols: 28, rows: 22 },
            line_pt: 28.9,
            styles: ElementStyles {
                title: ElementStyle {
                    font: FontRole::XiaoBiaoSong,
                    size_pt: 22.0,
                    bold: false,
                    align: Align::Center,
                    first_line_indent_chars: 0.0,
                },
                body: fang_song(Align::Justify, 2.0),
                heading1: ElementStyle {
                    font: FontRole::HeiTi,
                    size_pt: 16.0,
                    bold: false,
                    align: Align::Left,
                    first_line_indent_chars: 0.0,
                },
                heading2: ElementStyle {
                    font: FontRole::KaiTi,
                    size_pt: 16.0,
                    bold: false,
                    align: Align::Left,
                    first_line_indent_chars: 0.0,
                },
                heading3: ElementStyle {
                    font: FontRole::FangSong,
                    size_pt: 16.0,
                    bold: true,
                    align: Align::Left,
                    first_line_indent_chars: 0.0,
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
                },
            },
            page_number: PageNumber {
                odd_align: Align::Right,
                even_align: Align::Left,
                inset_chars: 1.0,
                below_text_block_mm: 7.0,
                format: "— {n} —".to_string(),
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

    /// 格宽（磅）：版心宽 ÷ 每行字数。
    pub fn cell_width_pt(&self) -> f64 {
        self.text_width_pt() / f64::from(self.grid.cols)
    }

    /// 格高（磅）：版心高 ÷ 每页行数。
    pub fn cell_height_pt(&self) -> f64 {
        self.text_height_pt() / f64::from(self.grid.rows)
    }

    /// 每字压缩量（磅）：正文字号 − 格宽（C-30）。
    ///
    /// 这是公文标准自身的张力（28 字 × 16 磅 > 版心宽），不是实现瑕疵。
    pub fn squeeze_pt(&self) -> f64 {
        self.styles.body.size_pt - self.cell_width_pt()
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

    /// 版心（twips）：**页 twips − 页边距 twips 的整数运算**。
    ///
    /// 不能由版心毫米数换算：156 毫米换算是 8844.09，而 `11906 − 1587 − 1474 = 8845`。
    /// 磅与 twips 因此各有权威来源，相差约 0.05 磅。
    pub fn docx_text_twips(&self) -> (i32, i32) {
        let (page_w, page_h) = self.docx_page_twips();
        let m = self.docx_margin_twips();
        (page_w - m.left - m.right, page_h - m.top - m.bottom)
    }

    /// `w:docGrid` 的 `w:linePitch`（twips）：版心高 twips ÷ 每页行数，**向下取整**。
    ///
    /// 必须向下取整：12756 ÷ 22 = 579.8，四舍五入成 580 会让 22 行 = 12760 > 12756，
    /// 第 22 行被挤到下一页。
    pub fn docx_line_pitch_twips(&self) -> i32 {
        let (_, text_h) = self.docx_text_twips();
        floor_to_i32(f64::from(text_h) / f64::from(self.grid.rows))
    }

    /// `w:spacing w:line`（twips）：固定行距磅 × 20。
    pub fn docx_line_twips(&self) -> i32 {
        round_to_i32(pt_to_twips(self.line_pt))
    }

    /// `w:docGrid` 的 `w:charSpace`：单位 1/4096 磅，**锚定在 Normal 样式字号上**。
    ///
    /// 因此 `Normal` 必须设成正文 16 磅（`w:sz w:val="32"`），否则网格算错。
    pub fn docx_char_space(&self) -> i32 {
        let extra_pt = self.cell_width_pt() - self.styles.body.size_pt;
        round_to_i32(extra_pt * 4096.0)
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
    fn derived_pt_values_match_spec() {
        let s = spec();
        assert!((s.text_width_pt() - 442.20).abs() < 0.01);
        assert!((s.text_height_pt() - 637.80).abs() < 0.01);
        assert!((s.cell_width_pt() - 15.793).abs() < 0.001);
        assert!((s.cell_height_pt() - 28.991).abs() < 0.001);
        assert!((s.squeeze_pt() - 0.207).abs() < 0.001);
    }

    #[test]
    fn docx_grid_params_match_spec() {
        let s = spec();
        assert_eq!(s.docx_line_pitch_twips(), 579);
        assert_eq!(s.docx_line_twips(), 578);
        assert_eq!(s.docx_char_space(), -848);
    }

    #[test]
    fn every_row_fits_and_the_next_one_does_not() {
        let s = spec();
        let (_, text_h) = s.docx_text_twips();
        let rows = s.grid.rows as i32;
        assert!(rows * s.docx_line_pitch_twips() <= text_h);
        assert!(rows * s.docx_line_twips() <= text_h);
        assert!((rows + 1) * s.docx_line_twips() > text_h);
    }

    #[test]
    fn cells_exactly_fill_the_text_block() {
        let s = spec();
        let cols = f64::from(s.grid.cols);
        let rows = f64::from(s.grid.rows);
        assert!((s.cell_width_pt() * cols - s.text_width_pt()).abs() < 1e-9);
        assert!((s.cell_height_pt() * rows - s.text_height_pt()).abs() < 1e-9);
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
}
