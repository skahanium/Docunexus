//! 测试用字体发现：从系统字体目录动态挑字体，不硬编码文件名与中文注册名。
//!
//! **不做“字体不在就跳过”**：找不到测试所需的字体类别时明确 panic 并说明缺哪一类，
//! 而不是悄悄绿过去。这样非中文 Windows 上也能跑通——只要系统注册了对应能力的字体，
//! 名字是英文还是中文由 [`crate::registered_names`] 决定。

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use crate::{LoadedFont, registered_names};

/// 一个测试字体：路径 + 已加载的第 0 个 face。
pub(crate) struct TestFont {
    pub(crate) path: PathBuf,
    pub(crate) font: LoadedFont,
}

impl TestFont {
    /// 这个字体候选里第一条在系统注册显示名里的名字。
    pub(crate) fn registered_name(&self) -> &str {
        let names = registered_cached();
        self.font
            .family_names()
            .iter()
            .find(|candidate| {
                names
                    .iter()
                    .any(|name| name.eq_ignore_ascii_case(candidate))
            })
            .map(String::as_str)
            .expect("构建 Catalog 时已确认该字体至少有一条候选在注册显示名里")
    }
}

/// 测试需要的字体类别，全部来自系统字体目录。
pub(crate) struct Catalog {
    /// 单 face 字体文件（`open` / `faces` 基本路径）。
    pub(crate) ttf: TestFont,
    /// 带多条 name ID 1 记录的字体（多语言名字候选）。
    pub(crate) multi_name: TestFont,
    /// 集合文件（TTC），至少两个 face。
    pub(crate) ttc: TestFont,
    /// 覆盖常用汉字但不含扩展 B 字符的字体。
    pub(crate) cjk: TestFont,
    /// 覆盖扩展 B 字符的字体（如 `simsunb.ttf`）。
    pub(crate) ext_b: TestFont,
    /// 已安装但不覆盖汉字的字体（用来触发缺字）。
    pub(crate) non_cjk: TestFont,
}

fn is_registered(font: &LoadedFont, names: &[String]) -> bool {
    font.family_names().iter().any(|candidate| {
        names
            .iter()
            .any(|name| name.eq_ignore_ascii_case(candidate))
    })
}

/// 系统注册显示名（进程内缓存一次，避免测试重复枚举）。
pub(crate) fn registered_cached() -> &'static [String] {
    static NAMES: OnceLock<Vec<String>> = OnceLock::new();
    NAMES.get_or_init(|| registered_names().expect("GDI 字体枚举应可用"))
}

fn font_dir() -> PathBuf {
    let windir = std::env::var("WINDIR").unwrap_or_else(|_| r"C:\Windows".to_string());
    Path::new(&windir).join("Fonts")
}

fn font_files() -> Vec<PathBuf> {
    let dir = font_dir();
    let entries = std::fs::read_dir(&dir).unwrap_or_else(|err| {
        panic!(
            "字体层测试需要可读的系统字体目录 {}：{err}",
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

/// 扫描系统字体目录，找出全部类别；缺哪一类就明确失败。
pub(crate) fn catalog() -> &'static Catalog {
    static CATALOG: OnceLock<Catalog> = OnceLock::new();
    CATALOG.get_or_init(build)
}

fn build() -> Catalog {
    let names = registered_cached();
    let mut ttf: Option<TestFont> = None;
    let mut multi_name: Option<TestFont> = None;
    let mut ttc: Option<TestFont> = None;
    let mut cjk: Option<TestFont> = None;
    let mut ext_b: Option<TestFont> = None;
    let mut non_cjk: Option<TestFont> = None;

    for path in font_files() {
        let Ok(font) = LoadedFont::open(&path) else {
            continue;
        };
        if !is_registered(&font, names) {
            // 没有一条候选在注册显示名里，写进 docx 的会是认不出的名字——不能拿来当夹具。
            continue;
        }
        let is_collection = path
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("ttc"));
        let faces = LoadedFont::faces(&path).unwrap_or_default();

        if is_collection {
            if ttc.is_none() && faces.len() > 1 {
                ttc = Some(TestFont { path, font });
            }
            continue;
        }

        if ttf.is_none() && faces.len() == 1 {
            ttf = Some(TestFont {
                path: path.clone(),
                font: font.clone(),
            });
        }
        if multi_name.is_none() && font.family_names().len() > 1 {
            multi_name = Some(TestFont {
                path: path.clone(),
                font: font.clone(),
            });
        }
        if cjk.is_none() && covers_common_chinese(&font) && !font.covers('𠀀') {
            cjk = Some(TestFont {
                path: path.clone(),
                font: font.clone(),
            });
        }
        if ext_b.is_none() && font.covers('𠀀') {
            ext_b = Some(TestFont {
                path: path.clone(),
                font: font.clone(),
            });
        }
        if non_cjk.is_none() && !font.covers('通') && font.covers('A') {
            non_cjk = Some(TestFont { path, font });
        }

        if ttf.is_some()
            && multi_name.is_some()
            && ttc.is_some()
            && cjk.is_some()
            && ext_b.is_some()
            && non_cjk.is_some()
        {
            break;
        }
    }

    let mut missing = Vec::new();
    if ttf.is_none() {
        missing.push("单 face 字体文件（TTF/OTF）");
    }
    if multi_name.is_none() {
        missing.push("带多条 name ID 1 记录的字体");
    }
    if ttc.is_none() {
        missing.push("至少两个 face 的集合文件（TTC）");
    }
    if cjk.is_none() {
        missing.push("覆盖常用汉字且不含扩展 B 字符的字体");
    }
    if ext_b.is_none() {
        missing.push("覆盖扩展 B 字符（如 𠀀）的字体（如 simsunb.ttf）");
    }
    if non_cjk.is_none() {
        missing.push("已安装但不覆盖汉字、覆盖 ASCII 的字体（如 Arial）");
    }
    if !missing.is_empty() {
        panic!(
            "字体层测试需要系统字体目录 {} 中具备以下字体，未找到：{}",
            font_dir().display(),
            missing.join("、")
        );
    }

    Catalog {
        ttf: ttf.expect("上面已确认存在"),
        multi_name: multi_name.expect("上面已确认存在"),
        ttc: ttc.expect("上面已确认存在"),
        cjk: cjk.expect("上面已确认存在"),
        ext_b: ext_b.expect("上面已确认存在"),
        non_cjk: non_cjk.expect("上面已确认存在"),
    }
}
