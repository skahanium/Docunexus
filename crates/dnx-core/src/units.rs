//! 单位换算。
//!
//! 内部坐标用 72 DPI，1 逻辑像素 = 1 磅（C-31、ADR-0008）；twips 只给 `dnx-docx` 用。
//! 页面几何的源值用毫米，磅与 twips 都由这里换算，不在别处另写系数。

/// 1 毫米 = 72 / 25.4 磅。
pub const PT_PER_MM: f64 = 72.0 / 25.4;

/// 1 磅 = 20 twips。
pub const TWIPS_PER_PT: f64 = 20.0;

/// 1 毫米 = 1440 / 25.4 twips。
pub const TWIPS_PER_MM: f64 = 1440.0 / 25.4;

/// 毫米 → 磅。
pub fn mm_to_pt(mm: f64) -> f64 {
    mm * PT_PER_MM
}

/// 磅 → 毫米。
pub fn pt_to_mm(pt: f64) -> f64 {
    pt / PT_PER_MM
}

/// 磅 → twips（未取整）。
pub fn pt_to_twips(pt: f64) -> f64 {
    pt * TWIPS_PER_PT
}

/// twips → 磅。
pub fn twips_to_pt(twips: f64) -> f64 {
    twips / TWIPS_PER_PT
}

/// 毫米 → twips（未取整）。
pub fn mm_to_twips(mm: f64) -> f64 {
    mm * TWIPS_PER_MM
}

/// 四舍五入到整数。docx 的 twips 必须是整数。
pub fn round_to_i32(v: f64) -> i32 {
    v.round() as i32
}

/// 向下取整到整数。
///
/// 网格行距必须用它而不是四舍五入：见 [`crate::spec::Spec::docx_line_pitch_twips`]。
pub fn floor_to_i32(v: f64) -> i32 {
    v.floor() as i32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_inch_is_72pt_and_1440_twips() {
        assert!((mm_to_pt(25.4) - 72.0).abs() < 1e-9);
        assert!((mm_to_twips(25.4) - 1440.0).abs() < 1e-9);
        assert!((pt_to_twips(1.0) - 20.0).abs() < 1e-9);
    }

    #[test]
    fn rounding_helpers() {
        assert_eq!(round_to_i32(579.8), 580);
        assert_eq!(floor_to_i32(579.8), 579);
        assert_eq!(round_to_i32(-847.76), -848);
    }
}
