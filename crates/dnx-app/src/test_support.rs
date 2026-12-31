//! 测试支撑：字体测试环境契约（《测试与验收策略》§4）——按能力动态挑系统字体，
//! 不硬编码文件名与中文注册名；找不到时明确 panic，不静默跳过。
//!
//! 只给本 crate 的单元测试用（`#[cfg(test)]`），离屏集成测试各自带一份同样的发现逻辑。

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use dnx_font::{FontConfig, FontFaceIndices, LoadedFont, registered_names};

/// 一个覆盖常用汉字、且家族名在系统注册显示名里的字体文件。
pub(crate) fn cjk_font_path() -> &'static Path {
    static PATH: OnceLock<PathBuf> = OnceLock::new();
    PATH.get_or_init(|| {
        let windir = std::env::var("WINDIR").unwrap_or_else(|_| r"C:\Windows".to_string());
        let dir = Path::new(&windir).join("Fonts");
        let registered = registered_names().expect("GDI 字体枚举应可用");
        let mut files: Vec<PathBuf> = std::fs::read_dir(&dir)
            .unwrap_or_else(|err| panic!("读不到系统字体目录 {}：{err}", dir.display()))
            .filter_map(|entry| entry.ok().map(|entry| entry.path()))
            .filter(|path| {
                matches!(
                    path.extension()
                        .and_then(|ext| ext.to_str())
                        .map(str::to_ascii_lowercase)
                        .as_deref(),
                    Some("ttf" | "ttc" | "otf")
                )
            })
            .collect();
        files.sort();
        for path in files {
            let Ok(font) = LoadedFont::open(&path) else {
                continue;
            };
            if !"公文标题正文".chars().all(|ch| font.covers(ch)) {
                continue;
            }
            let has_registered = font.family_names().iter().any(|candidate| {
                registered
                    .iter()
                    .any(|name| name.eq_ignore_ascii_case(candidate))
            });
            if has_registered {
                return path;
            }
        }
        panic!("系统字体目录中找不到覆盖中文且注册名匹配的字体（字体测试环境契约要求明确失败）");
    })
}

/// 五个角色都指向 [`cjk_font_path`] 的字体配置。
pub(crate) fn font_config() -> FontConfig {
    let path = cjk_font_path().to_path_buf();
    FontConfig {
        xiao_biao_song: path.clone(),
        fang_song: path.clone(),
        hei_ti: path.clone(),
        kai_ti: path.clone(),
        song_ti: path,
        ext_b: None,
        face_indices: FontFaceIndices::default(),
    }
}

/// 在 `dir` 里写一份 `fonts.toml` 并返回它的路径。
pub(crate) fn write_fonts_toml(dir: &Path) -> PathBuf {
    let path = dir.join("fonts.toml");
    dnx_doc::save_font_config(&path, &font_config()).expect("写 fonts.toml");
    path
}
