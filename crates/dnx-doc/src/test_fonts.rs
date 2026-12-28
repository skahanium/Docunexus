//! `dnx-doc` 测试用字体发现：不硬编码文件名与中文注册名。
//!
//! 通过扫描系统字体目录并按能力挑字体（覆盖常用汉字 / 集合文件 / 扩展 B / 非 CJK），
//! 缺任何一类都明确 panic 并说明缺哪一类，不静默跳过。

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use dnx_font::{FontConfig, FontFaceIndices, LoadedFont, registered_names};

pub(crate) struct Fixtures {
    pub(crate) config: FontConfig,
    /// 一个注册显示名，对应 CJK 字体（用来做模板覆盖测试）。
    pub(crate) cjk_name: String,
    /// 一个已安装但不覆盖汉字的字体注册显示名（用来做缺字/覆盖测试）。
    pub(crate) non_cjk_name: String,
    /// 同一个非 CJK 字体的路径（用来占角色位触发缺字）。
    pub(crate) non_cjk_path: PathBuf,
    /// 覆盖扩展 B 字符（如 𠀀）的字体路径。
    pub(crate) ext_b_path: PathBuf,
}

fn font_dir() -> PathBuf {
    let windir = std::env::var("WINDIR").unwrap_or_else(|_| r"C:\Windows".to_string());
    Path::new(&windir).join("Fonts")
}

fn font_files() -> Vec<PathBuf> {
    let dir = font_dir();
    let entries = std::fs::read_dir(&dir).unwrap_or_else(|err| {
        panic!(
            "dnx-doc 测试需要可读的系统字体目录 {}：{err}",
            dir.display()
        )
    });
    let mut files: Vec<PathBuf> = entries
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
    files
}

fn covers_common_chinese(font: &LoadedFont) -> bool {
    "各地区、各部门要认真贯彻执行。"
        .chars()
        .all(|ch| font.covers(ch))
}

fn registered_name(font: &LoadedFont, names: &[String]) -> Option<String> {
    font.family_names()
        .iter()
        .find(|candidate| {
            names
                .iter()
                .any(|name| name.eq_ignore_ascii_case(candidate))
        })
        .cloned()
}

pub(crate) fn fixtures() -> &'static Fixtures {
    static FIXTURES: OnceLock<Fixtures> = OnceLock::new();
    FIXTURES.get_or_init(build)
}

fn build() -> Fixtures {
    let names = registered_names().unwrap_or_else(|err| panic!("GDI 字体枚举应可用：{err}"));
    let mut cjk: Option<(PathBuf, LoadedFont, String)> = None;
    let mut ttc: Option<(PathBuf, LoadedFont)> = None;
    let mut ext_b: Option<(PathBuf, LoadedFont)> = None;
    let mut non_cjk: Option<(PathBuf, LoadedFont, String)> = None;

    for path in font_files() {
        let Ok(font) = LoadedFont::open(&path) else {
            continue;
        };
        let Some(registered) = registered_name(&font, &names) else {
            continue;
        };
        let is_collection = path
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("ttc"));

        if is_collection {
            if ttc.is_none() {
                ttc = Some((path, font));
            }
            continue;
        }
        if cjk.is_none() && covers_common_chinese(&font) && !font.covers('𠀀') {
            cjk = Some((path.clone(), font.clone(), registered.clone()));
        }
        if ext_b.is_none() && font.covers('𠀀') {
            ext_b = Some((path.clone(), font.clone()));
        }
        if non_cjk.is_none() && !font.covers('通') && font.covers('A') {
            non_cjk = Some((path.clone(), font.clone(), registered.clone()));
        }
        if cjk.is_some() && ttc.is_some() && ext_b.is_some() && non_cjk.is_some() {
            break;
        }
    }

    let mut missing = Vec::new();
    if cjk.is_none() {
        missing.push("覆盖常用汉字且不含扩展 B 字符的字体");
    }
    if ttc.is_none() {
        missing.push("集合文件（TTC）");
    }
    if ext_b.is_none() {
        missing.push("覆盖扩展 B 字符（如 𠀀）的字体（如 simsunb.ttf）");
    }
    if non_cjk.is_none() {
        missing.push("已安装但不覆盖汉字、覆盖 ASCII 的字体（如 Arial）");
    }
    if !missing.is_empty() {
        panic!(
            "dnx-doc 测试需要系统字体目录 {} 中具备以下字体，未找到：{}",
            font_dir().display(),
            missing.join("、")
        );
    }

    let (cjk_path, _, cjk_name) = cjk.expect("上面已确认存在");
    let (ttc_path, _) = ttc.expect("上面已确认存在");
    let (ext_b_path, _) = ext_b.expect("上面已确认存在");
    let (non_cjk_path, _, non_cjk_name) = non_cjk.expect("上面已确认存在");
    let non_cjk_path = non_cjk_path.clone();

    Fixtures {
        config: FontConfig {
            xiao_biao_song: cjk_path.clone(),
            fang_song: cjk_path.clone(),
            hei_ti: cjk_path.clone(),
            kai_ti: cjk_path.clone(),
            song_ti: ttc_path,
            ext_b: Some(ext_b_path.clone()),
            face_indices: FontFaceIndices::default(),
        },
        cjk_name,
        non_cjk_name,
        non_cjk_path,
        ext_b_path,
    }
}
