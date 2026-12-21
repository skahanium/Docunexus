//! 显示列表：排版结果，供 PDF 后端与界面预览共用（ADR-0004）。
//!
//! 坐标约定：页左上角为原点，72 DPI（1 逻辑像素 = 1 磅）；`Glyph` 的 `(x, y)` 是
//! **基线原点**。预览后端用 `Frame::text` 按基线绘制；`Painter::text` 的坐标是行左上角，
//! 转换在 `dnx-app` 里做。
//!
//! 修订号（revision）不属于 `DisplayList`——那是 `dnx-app` 的 `PreviewState` 概念。

use crate::font::FontId;

/// 颜色，`0xAARRGGBB`（与 cpui 像素格式一致，预览后端零转换）。
///
/// 后端不假设黑色：颜色是绘制契约的一部分。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Color(pub u32);

/// 绘制项。
#[derive(Debug, Clone, PartialEq)]
pub enum Item {
    /// 单个字形。
    Glyph {
        /// 基线原点 x（磅）。
        x: f64,
        /// 基线原点 y（磅）。
        y: f64,
        /// 字体。
        font: FontId,
        /// 字号（磅）。
        size: f64,
        /// 颜色。
        color: Color,
        /// 字符。
        ch: char,
    },
    /// 线条。
    Line {
        /// 起点 x。
        x1: f64,
        /// 起点 y。
        y1: f64,
        /// 终点 x。
        x2: f64,
        /// 终点 y。
        y2: f64,
        /// 线宽（磅）。
        width: f64,
        /// 颜色。
        color: Color,
    },
    /// 矩形。
    Rect {
        /// 左上角 x。
        x: f64,
        /// 左上角 y。
        y: f64,
        /// 宽。
        w: f64,
        /// 高。
        h: f64,
        /// 颜色。
        color: Color,
    },
    /// 图片。阶段 1 不产出；字段在图片输出实现时复核。
    Image {
        /// 左上角 x。
        x: f64,
        /// 左上角 y。
        y: f64,
        /// 宽。
        w: f64,
        /// 高。
        h: f64,
        /// 资源相对路径。
        asset: String,
    },
}

/// 一页。
#[derive(Debug, Clone, PartialEq)]
pub struct Page {
    /// 页码。
    pub number: u32,
    /// 所属节的索引。
    pub section: usize,
    /// 页宽（磅）。
    pub width: f64,
    /// 页高（磅）。
    pub height: f64,
    /// 绘制项。
    pub items: Vec<Item>,
}

/// 整篇文档的排版结果。
#[derive(Debug, Clone, PartialEq)]
pub struct DisplayList {
    /// 页面序列。
    pub pages: Vec<Page>,
}
