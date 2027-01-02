//! 本机公文字体探测（S5.9 §3.1）。
//!
//! 只负责“找候选”：按注册表显示名 / 文件 stem 筛出候选文件后，只打开候选文件读取 face
//! 家族名并按候选表匹配严格 / 替代口径；不写 `fonts.toml`、不修改 [`crate::FontConfig`]。
//! 系统字体目录通过环境信息解析；测试可显式注入目录与注册表读取结果。

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use crate::error::FontError;
use crate::font::LoadedFont;
use crate::installed::RegistryRead;

/// 公文六个字体槽（与 `dnx-app` 的 `Slot` 一一对应；本 crate 不依赖界面层）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum FontTarget {
    /// 小标宋（公文标题）。
    XiaoBiaoSong,
    /// 仿宋（正文与落款）。
    FangSong,
    /// 黑体（一级标题）。
    HeiTi,
    /// 楷体（二级标题）。
    KaiTi,
    /// 宋体（页码）。
    SongTi,
    /// CJK 扩展 B 补充字体（可选，只查缺字）。
    ExtB,
}

impl FontTarget {
    /// 固定顺序的全部六个槽。
    pub const ALL: [FontTarget; 6] = [
        Self::XiaoBiaoSong,
        Self::FangSong,
        Self::HeiTi,
        Self::KaiTi,
        Self::SongTi,
        Self::ExtB,
    ];

    fn rank(self) -> usize {
        Self::ALL
            .iter()
            .position(|target| *target == self)
            .unwrap_or(usize::MAX)
    }
}

/// 一个探测到的候选字体。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DetectedFont {
    /// 对应槽位。
    pub target: FontTarget,
    /// 字体文件里解析出的家族名。
    pub family: String,
    /// 字体文件路径。
    pub path: PathBuf,
    /// 集合文件里的 face 索引（单 face 为 0）。
    pub face_index: u32,
    /// 是否严格口径（`false` 表示替代字体）。
    pub strict: bool,
}

/// 一次本机字体探测的结果。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DetectionReport {
    /// 按槽位顺序、严格优先排序的候选（同一槽位可含严格与替代）。
    pub matches: Vec<DetectedFont>,
    /// 非致命说明（个别文件打不开、注册表个别键读取失败等）。
    pub notes: Vec<String>,
}

/// 候选表的一条：(别名，是否严格口径)。
type Alias = (&'static str, bool);

const XIAO_BIAO_SONG: &[Alias] = &[
    ("方正小标宋简体", true),
    ("FZXiaoBiaoSong-B05S", true),
    ("FZXiaoBiaoSong-B05", true),
    ("FZXBSJW", true),
];

const FANG_SONG: &[Alias] = &[
    ("仿宋_GB2312", true),
    ("FangSong_GB2312", true),
    ("仿宋-GB2312", true),
    ("FangSong-GB2312", true),
    ("仿宋", false),
    ("FangSong", false),
    ("方正仿宋简体", false),
    ("FZFANGSONG", false),
];

const HEI_TI: &[Alias] = &[
    ("黑体", true),
    ("SimHei", true),
    ("方正黑体简体", false),
    ("FZHei", false),
];

const KAI_TI: &[Alias] = &[
    ("楷体_GB2312", true),
    ("KaiTi_GB2312", true),
    ("楷体-GB2312", true),
    ("KaiTi-GB2312", true),
    ("楷体", false),
    ("KaiTi", false),
    ("方正楷体简体", false),
    ("FZKAI", false),
];

const SONG_TI: &[Alias] = &[
    ("宋体", true),
    ("SimSun", true),
    ("新宋体", false),
    ("NSimSun", false),
    ("方正书宋简体", false),
    ("FZShuSong", false),
];

const EXT_B: &[Alias] = &[
    ("SimSun-ExtB", true),
    ("MingLiU-ExtB", true),
    ("PMingLiU-ExtB", true),
    ("MingLiU_HKSCS-ExtB", true),
    ("SimSun-ExtG", true),
];

fn candidate_aliases(target: FontTarget) -> &'static [Alias] {
    match target {
        FontTarget::XiaoBiaoSong => XIAO_BIAO_SONG,
        FontTarget::FangSong => FANG_SONG,
        FontTarget::HeiTi => HEI_TI,
        FontTarget::KaiTi => KAI_TI,
        FontTarget::SongTi => SONG_TI,
        FontTarget::ExtB => EXT_B,
    }
}

/// 单个名字（家族名或文件 stem）对单个槽位候选表的匹配：返回 `(是否严格, 表内序号)`。
///
/// 匹配忽略 ASCII 大小写；严格候选排在替代候选之前。
fn match_alias(target: FontTarget, text: &str) -> Option<(bool, usize)> {
    let needle = text.trim();
    if needle.is_empty() {
        return None;
    }
    candidate_aliases(target)
        .iter()
        .enumerate()
        .find(|(_, (alias, _))| alias.eq_ignore_ascii_case(needle))
        .map(|(idx, (_, strict))| (*strict, idx))
}

/// 优先级键：严格在前，其次表内序号，最后槽位顺序（只用于确定性择优）。
fn priority(strict: bool, alias_index: usize, target: FontTarget) -> (u8, usize, usize) {
    (u8::from(!strict), alias_index, target.rank())
}

/// 在一组名字里为目标槽找最优先的候选别名。
fn best_name_match_for_target(names: &[String], target: FontTarget) -> Option<(bool, String)> {
    let mut best: Option<((u8, usize), bool, String)> = None;
    for name in names {
        if let Some((strict, idx)) = match_alias(target, name) {
            let key = (u8::from(!strict), idx);
            if best.as_ref().is_none_or(|(best_key, ..)| key < *best_key) {
                best = Some((key, strict, name.clone()));
            }
        }
    }
    best.map(|(_, strict, name)| (strict, name))
}

/// 在一组提示名（注册显示名 + 文件 stem）里找最优先的槽位匹配。
fn best_hint_match(hints: &[String]) -> Option<(FontTarget, bool)> {
    let mut best: Option<((u8, usize, usize), FontTarget, bool)> = None;
    for hint in hints {
        for target in FontTarget::ALL {
            if let Some((strict, idx)) = match_alias(target, hint) {
                let key = priority(strict, idx, target);
                if best.as_ref().is_none_or(|(best_key, ..)| key < *best_key) {
                    best = Some((key, target, strict));
                }
            }
        }
    }
    best.map(|(_, target, strict)| (target, strict))
}

/// 提示名对该槽位的最佳口径（只要有一条提示命中严格即算严格）。
fn hint_match_for_target(hints: &[String], target: FontTarget) -> Option<bool> {
    let mut matched: Option<bool> = None;
    for hint in hints {
        if let Some((strict, _)) = match_alias(target, hint) {
            if strict {
                return Some(true);
            }
            matched = Some(false);
        }
    }
    matched
}

struct SourceFile {
    path: PathBuf,
    display_names: Vec<String>,
}

fn path_key(path: &Path) -> String {
    path.to_string_lossy().to_lowercase()
}

fn font_dir_files(dir: &Path) -> Result<Vec<PathBuf>, std::io::Error> {
    let mut files = Vec::new();
    for entry in std::fs::read_dir(dir)? {
        let Ok(entry) = entry else {
            continue;
        };
        let path = entry.path();
        let is_font = path
            .extension()
            .and_then(|ext| ext.to_str())
            .map(|ext| {
                matches!(
                    ext.to_ascii_lowercase().as_str(),
                    "ttf" | "ttc" | "otf" | "otc"
                )
            })
            .unwrap_or(false);
        if is_font && path.is_file() {
            files.push(path);
        }
    }
    Ok(files)
}

/// 去掉注册表值名结尾的类型后缀，如 `(TrueType)` / `(OpenType)` / `(All res)`。
fn strip_type_suffix(value_name: &str) -> &str {
    let trimmed = value_name.trim_end();
    if let Some(open) = trimmed.rfind('(')
        && trimmed.ends_with(')')
    {
        let inner = trimmed[open + 1..trimmed.len() - 1]
            .trim()
            .to_ascii_lowercase();
        if matches!(
            inner.as_str(),
            "truetype" | "opentype" | "all res" | "truetype collection"
        ) {
            return trimmed[..open].trim_end();
        }
    }
    trimmed
}

/// 解析注册表值名：去掉类型后缀，按 `&` 拆分多个注册显示名。
fn parse_registry_display_names(value_name: &str) -> Vec<String> {
    strip_type_suffix(value_name)
        .split('&')
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(str::to_owned)
        .collect()
}

/// 把注册表值数据解析成字体文件路径：绝对路径直接用；文件名在注入的字体目录里找。
fn resolve_registry_path(data: &str, dirs: &[PathBuf]) -> Option<PathBuf> {
    let raw = data.trim().trim_matches('"').trim();
    if raw.is_empty() {
        return None;
    }
    let direct = PathBuf::from(raw);
    if direct.is_absolute() {
        return direct.is_file().then_some(direct);
    }
    for dir in dirs {
        let joined = dir.join(raw);
        if joined.is_file() {
            return Some(joined);
        }
    }
    None
}

fn add_source_file(
    files: &mut Vec<SourceFile>,
    index: &mut HashMap<String, usize>,
    path: PathBuf,
    display_name: Option<&str>,
) {
    let key = path_key(&path);
    if let Some(&existing) = index.get(&key) {
        if let Some(name) = display_name
            && !files[existing].display_names.iter().any(|n| n == name)
        {
            files[existing].display_names.push(name.to_owned());
        }
        return;
    }
    let mut display_names = Vec::new();
    if let Some(name) = display_name {
        display_names.push(name.to_owned());
    }
    let idx = files.len();
    files.push(SourceFile {
        path,
        display_names,
    });
    index.insert(key, idx);
}

fn file_hints(file: &SourceFile) -> Vec<String> {
    let mut hints = file.display_names.clone();
    if let Some(stem) = file.path.file_stem().and_then(|stem| stem.to_str())
        && !stem.is_empty()
    {
        hints.push(stem.to_owned());
    }
    hints
}

/// 探测入口使用的字体目录：系统字体目录与用户字体目录（由环境信息解析，不写死路径）。
fn detect_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(windir) = std::env::var_os("WINDIR").or_else(|| std::env::var_os("SystemRoot")) {
        dirs.push(PathBuf::from(windir).join("Fonts"));
    }
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        dirs.push(
            PathBuf::from(local)
                .join("Microsoft")
                .join("Windows")
                .join("Fonts"),
        );
    }
    dirs
}

/// 探测本机公文字体（S5.9 §3.1）：返回严格 / 替代候选与说明；不写任何文件。
///
/// 只会打开通过注册表显示名或文件 stem 筛出的候选字体文件；注册表与字体目录都不可用时
/// 才返回 `Err`，单个候选打不开或回调失败只写入 `notes`。
pub fn detect_fonts() -> Result<DetectionReport, FontError> {
    let dirs = detect_dirs();
    let registry = crate::installed::read_registry_font_entries();
    detect_with_sources(&registry, &dirs)
}

/// 用注入的注册表读取结果与字体目录执行探测（供单元测试与 `detect_fonts` 共用）。
pub(crate) fn detect_with_sources(
    registry: &RegistryRead,
    dirs: &[PathBuf],
) -> Result<DetectionReport, FontError> {
    let mut notes = registry.errors.clone();
    let mut dir_ok = false;
    let mut source_files: Vec<SourceFile> = Vec::new();
    let mut file_index: HashMap<String, usize> = HashMap::new();

    for entry in &registry.entries {
        let Some(path) = resolve_registry_path(&entry.data, dirs) else {
            let mut hints = parse_registry_display_names(&entry.value_name);
            let raw = entry.data.trim().trim_matches('"').trim();
            if let Some(stem) = Path::new(raw).file_stem().and_then(|stem| stem.to_str()) {
                hints.push(stem.to_owned());
            }
            if best_hint_match(&hints).is_some() {
                notes.push(format!("注册表字体文件不存在：{raw}"));
            }
            continue;
        };
        let names = parse_registry_display_names(&entry.value_name);
        if names.is_empty() {
            add_source_file(&mut source_files, &mut file_index, path, None);
        } else {
            for name in names {
                add_source_file(&mut source_files, &mut file_index, path.clone(), Some(&name));
            }
        }
    }

    for dir in dirs {
        match font_dir_files(dir) {
            Ok(files) => {
                dir_ok = true;
                for path in files {
                    add_source_file(&mut source_files, &mut file_index, path, None);
                }
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                // 用户字体目录不存在是正常情形（没装过用户字体），静默跳过。
            }
            Err(err) => notes.push(format!("无法读取字体目录 {}：{err}", dir.display())),
        }
    }

    if !registry.ok && !dir_ok {
        let reason = if notes.is_empty() {
            "系统字体目录与字体注册表均不可用".to_owned()
        } else {
            notes.join("；")
        };
        return Err(FontError::DetectUnavailable { reason });
    }

    let mut matches: Vec<DetectedFont> = Vec::new();
    for file in &source_files {
        let hints = file_hints(file);
        if best_hint_match(&hints).is_none() {
            // 不是候选文件：不打开、不解析。
            continue;
        }
        let faces = match LoadedFont::all_face_family_names(&file.path) {
            Ok(faces) => faces,
            Err(err) => {
                notes.push(format!("无法读取字体文件 {}：{err}", file.path.display()));
                continue;
            }
        };
        let mut matched_any = false;
        for (face_idx, names) in faces.iter().enumerate() {
            let face_index = u32::try_from(face_idx).unwrap_or(u32::MAX);
            for target in FontTarget::ALL {
                if let Some((strict, family)) = best_name_match_for_target(names, target) {
                    matched_any = true;
                    matches.push(DetectedFont {
                        target,
                        family,
                        path: file.path.clone(),
                        face_index,
                        strict,
                    });
                }
            }
        }
        if !matched_any {
            // 文件是按注册显示名 / 文件 stem 选中的候选，但家族名不在候选表内（例如按 stem
            // 别名的方正字体）：单 face 取 0；多 face 只接受家族名与注册显示名一致的 face。
            for target in FontTarget::ALL {
                let Some(strict) = hint_match_for_target(&hints, target) else {
                    continue;
                };
                let face_idx = if faces.len() == 1 {
                    Some(0usize)
                } else {
                    faces.iter().position(|names| {
                        names.iter().any(|name| {
                            file.display_names
                                .iter()
                                .any(|display| display.eq_ignore_ascii_case(name))
                        })
                    })
                };
                let Some(face_idx) = face_idx else {
                    notes.push(format!(
                        "无法确定 {} 的 face 索引（家族名不在候选表内）",
                        file.path.display()
                    ));
                    continue;
                };
                let family = faces[face_idx]
                    .first()
                    .cloned()
                    .unwrap_or_else(|| "（无家族名）".to_owned());
                matches.push(DetectedFont {
                    target,
                    family,
                    path: file.path.clone(),
                    face_index: u32::try_from(face_idx).unwrap_or(u32::MAX),
                    strict,
                });
            }
        }
    }

    let mut seen: HashSet<(FontTarget, String, u32, bool)> = HashSet::new();
    matches.retain(|m| seen.insert((m.target, path_key(&m.path), m.face_index, m.strict)));
    matches.sort_by(|a, b| {
        (
            a.target.rank(),
            u8::from(!a.strict),
            path_key(&a.path),
            a.face_index,
        )
            .cmp(&(
                b.target.rank(),
                u8::from(!b.strict),
                path_key(&b.path),
                b.face_index,
            ))
    });

    Ok(DetectionReport { matches, notes })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::installed::{RegistryFontEntry, RegistryRead};
    use crate::test_fonts::catalog;
    use std::sync::atomic::{AtomicU64, Ordering};

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(tag: &str) -> Self {
            static SEQ: AtomicU64 = AtomicU64::new(0);
            let seq = SEQ.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!(
                "dnx-detect-{}-{seq}-{tag}",
                std::process::id()
            ));
            std::fs::create_dir_all(&dir).expect("建临时目录");
            Self(dir)
        }

        fn join(&self, name: &str) -> PathBuf {
            self.0.join(name)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            std::fs::remove_dir_all(&self.0).ok();
        }
    }

    fn registry_ok(entries: Vec<(&str, &str)>) -> RegistryRead {
        RegistryRead {
            entries: entries
                .into_iter()
                .map(|(value_name, data)| RegistryFontEntry {
                    value_name: value_name.to_owned(),
                    data: data.to_owned(),
                })
                .collect(),
            errors: Vec::new(),
            ok: true,
        }
    }

    fn dir_entries(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .filter_map(|entry| entry.ok())
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn candidate_table_prefers_strict_marks_alternatives_and_missing_is_not_error() {
        assert_eq!(match_alias(FontTarget::FangSong, "仿宋_GB2312"), Some((true, 0)));
        assert_eq!(
            match_alias(FontTarget::FangSong, "fangsong_gb2312"),
            Some((true, 1)),
            "大小写不敏感"
        );
        assert_eq!(match_alias(FontTarget::FangSong, "仿宋"), Some((false, 4)));
        assert_eq!(match_alias(FontTarget::HeiTi, "SimHei"), Some((true, 1)));
        assert_eq!(match_alias(FontTarget::HeiTi, "FZHei"), Some((false, 3)));
        assert_eq!(match_alias(FontTarget::XiaoBiaoSong, "仿宋"), None);
        assert_eq!(match_alias(FontTarget::ExtB, "Arial"), None);

        // 同一 face 家族名同时含严格与替代时，严格候选优先。
        let names = vec!["仿宋".to_owned(), "FangSong_GB2312".to_owned()];
        let (strict, family) = best_name_match_for_target(&names, FontTarget::FangSong).expect("应有匹配");
        assert!(strict, "严格候选应优先于替代候选");
        assert_eq!(family, "FangSong_GB2312");

        // 没有任何候选时返回空结果，而不是把“未找到”误报成探测失败。
        let dir = TempDir::new("empty");
        let report = detect_with_sources(&registry_ok(vec![]), std::slice::from_ref(&dir.0))
            .expect("空目录与空注册表不应返回 Err");
        assert!(report.matches.is_empty());
    }

    #[test]
    fn registry_value_name_parsing_and_path_resolution_cover_suffix_ampersand_and_fallback() {
        assert_eq!(
            parse_registry_display_names("仿宋_GB2312 (TrueType)"),
            vec!["仿宋_GB2312"]
        );
        assert_eq!(
            parse_registry_display_names("宋体 & 新宋体 (TrueType)"),
            vec!["宋体", "新宋体"]
        );
        assert_eq!(
            parse_registry_display_names(
                "MingLiU-ExtB & PMingLiU-ExtB & MingLiU_HKSCS-ExtB (TrueType)"
            ),
            vec!["MingLiU-ExtB", "PMingLiU-ExtB", "MingLiU_HKSCS-ExtB"]
        );

        let dir = TempDir::new("paths");
        let file = dir.join("simfang.ttf");
        std::fs::write(&file, b"x").unwrap();
        assert_eq!(
            resolve_registry_path("simfang.ttf", std::slice::from_ref(&dir.0)),
            Some(file.clone()),
            "相对文件名应能在字体目录里解析"
        );
        assert_eq!(
            resolve_registry_path(&file.to_string_lossy(), &[]),
            Some(file.clone()),
            "绝对路径应直接采用"
        );
        assert_eq!(resolve_registry_path("missing.ttf", std::slice::from_ref(&dir.0)), None);

        // 注册表缺失时目录文件名 fallback 生效：复制一个家族名不在候选表内的单 face 字体，
        // 以候选 stem 命名，按文件名命中严格候选。
        let dir = TempDir::new("dir-fallback");
        let candidate = dir.join("FangSong_GB2312.ttf");
        std::fs::copy(&catalog().non_cjk.path, &candidate).unwrap();
        let registry = RegistryRead {
            ok: false,
            errors: vec!["HKLM 字体注册表读取失败：模拟不可用".to_owned()],
            ..RegistryRead::default()
        };
        let report = detect_with_sources(&registry, std::slice::from_ref(&dir.0))
            .expect("注册表不可用但目录可读时应降级成功");
        let matched = report
            .matches
            .iter()
            .find(|m| m.target == FontTarget::FangSong)
            .expect("应按文件 stem 找到仿宋候选");
        assert!(matched.strict, "FangSong_GB2312 属于严格口径");
        assert_eq!(matched.path, candidate);
        assert_eq!(matched.face_index, 0);
        assert!(
            report.notes.iter().any(|n| n.contains("注册表")),
            "注册表失败应写入 notes：{:?}",
            report.notes
        );
    }

    #[test]
    fn ttc_face_selection_picks_matching_face_not_face_zero() {
        // 按能力动态挑一个多 face TTC，且某个 index > 0 的 face 家族名落在候选表内；
        // 找不到时明确报告缺哪一类能力，不静默通过。
        let mut found: Option<(PathBuf, u32, String, FontTarget, bool)> = None;
        'outer: for dir in detect_dirs() {
            let Ok(files) = font_dir_files(&dir) else {
                continue;
            };
            let mut ttc_files: Vec<PathBuf> = files
                .into_iter()
                .filter(|path| {
                    path.extension()
                        .and_then(|ext| ext.to_str())
                        .is_some_and(|ext| ext.eq_ignore_ascii_case("ttc"))
                })
                .collect();
            ttc_files.sort();
            for path in ttc_files {
                let Ok(faces) = LoadedFont::all_face_family_names(&path) else {
                    continue;
                };
                if faces.len() < 2 {
                    continue;
                }
                for (idx, names) in faces.iter().enumerate().skip(1) {
                    for target in FontTarget::ALL {
                        if let Some((strict, family)) = best_name_match_for_target(names, target) {
                            found = Some((path.clone(), idx as u32, family, target, strict));
                            break 'outer;
                        }
                    }
                }
            }
        }
        let Some((source_path, expected_index, family, target, strict)) = found else {
            panic!(
                "字体探测 TTC 能力测试缺少夹具：系统字体目录中没有 index>0 的 face 家族名落在公文候选表内的多 face .ttc 字体（如宋体集合的 NSimSun/新宋体 或扩展 B 集合）"
            );
        };

        let dir = TempDir::new("ttc-face");
        let copied = dir.join("detect-ttc-fixture.ttc");
        std::fs::copy(&source_path, &copied).unwrap();
        // 中性文件名不会按 stem 命中；用注册显示名把文件选为候选，再靠家族名定位 face。
        let display_name = format!("{family} (TrueType)");
        let registry = registry_ok(vec![(display_name.as_str(), "detect-ttc-fixture.ttc")]);
        let report = detect_with_sources(&registry, std::slice::from_ref(&dir.0)).expect("探测应成功");
        let matched = report
            .matches
            .iter()
            .find(|m| {
                m.path == copied
                    && m.target == target
                    && m.face_index == expected_index
                    && m.family.eq_ignore_ascii_case(&family)
            })
            .unwrap_or_else(|| {
                panic!(
                    "应在 face {expected_index} 命中 {family}（{target:?}）：{:?}",
                    report.matches
                )
            });
        assert_ne!(matched.face_index, 0, "应按家族名选中对应 face，不默认取第 0 个");
        assert_eq!(matched.strict, strict);
    }

    #[test]
    fn only_candidate_files_are_opened_and_detection_writes_nothing() {
        let dir = TempDir::new("only-candidates");
        let candidate = dir.join("FZHei.ttf");
        std::fs::copy(&catalog().non_cjk.path, &candidate).unwrap();
        std::fs::write(dir.join("unrelated.ttf"), b"not a font").unwrap();
        std::fs::write(dir.join("arial.ttf"), b"not a font").unwrap();
        std::fs::write(dir.join("notes.txt"), b"ignored").unwrap();
        let before = dir_entries(&dir.0);

        let report = detect_with_sources(&registry_ok(vec![]), std::slice::from_ref(&dir.0))
            .expect("探测应成功");
        let matched = report
            .matches
            .iter()
            .find(|m| m.target == FontTarget::HeiTi && m.path == candidate)
            .unwrap_or_else(|| {
                panic!("FZHei stem 应命中黑体替代候选：{:?}", report.matches)
            });
        assert!(!matched.strict, "FZHei 是替代候选");
        assert!(
            report.notes.is_empty(),
            "无关字体文件不应被打开（读取失败会出现在 notes）：{:?}",
            report.notes
        );
        assert_eq!(before, dir_entries(&dir.0), "探测不得写出任何文件（如 fonts.toml）");
    }

    #[test]
    fn broken_candidate_goes_to_notes_and_unavailable_entry_returns_err() {
        let dir = TempDir::new("broken-candidate");
        std::fs::write(dir.join("FZHei.ttf"), b"broken font data").unwrap();
        let good = dir.join("SimHei.ttf");
        std::fs::copy(&catalog().non_cjk.path, &good).unwrap();

        let report = detect_with_sources(&registry_ok(vec![]), std::slice::from_ref(&dir.0))
            .expect("单个候选打开失败不应让整个探测失败");
        assert!(
            report.notes.iter().any(|n| n.contains("FZHei.ttf")),
            "坏候选应写入 notes：{:?}",
            report.notes
        );
        let matched = report
            .matches
            .iter()
            .find(|m| m.target == FontTarget::HeiTi && m.path == good)
            .unwrap_or_else(|| panic!("其他候选应照常探测：{:?}", report.matches));
        assert!(matched.strict, "SimHei 属于严格口径");

        // 整体探测入口不可用：注册表失败且字体目录不存在 → Err。
        let missing = dir.join("不存在的字体目录");
        let registry = RegistryRead {
            ok: false,
            errors: vec!["HKLM 字体注册表读取失败：模拟不可用".to_owned()],
            ..RegistryRead::default()
        };
        let err = detect_with_sources(&registry, &[missing])
            .expect_err("整体探测入口不可用应返回 Err");
        assert!(matches!(err, FontError::DetectUnavailable { .. }), "{err}");
        assert!(err.to_string().contains("本机字体检测不可用"), "{err}");
    }
}
