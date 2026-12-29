//! 端到端测试的公共部分：动态挑系统字体、临时工作区、跑 `dnx-cli`。
//!
//! **字体按能力动态挑**（字体测试环境契约，D-15）：不硬编码文件名或中文注册名，
//! 找不到所需类别就明确 panic，不静默跳过——测试不会因为"本机没装 GB/T 那套"而假绿。

use std::path::{Path, PathBuf};
use std::process::Output;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU32, Ordering};

use dnx_font::{LoadedFont, registered_names};

/// 仓库里的样例目录。
pub fn samples_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("samples")
}

#[allow(dead_code)] // 每个集成测试二进制各自编译本模块，用不到的字段不算错误
pub struct Fixtures {
    /// 一个覆盖常用汉字的字体文件路径。
    pub cjk_path: PathBuf,
    /// 它在系统里的注册显示名（写进 docx 的就是这条）。
    pub cjk_name: String,
    /// 一个已安装但不覆盖汉字的字体注册显示名（模板覆盖用）。
    pub non_cjk_name: String,
    /// 覆盖扩展 B 字符的字体路径；没有就 `None`。
    pub ext_b_path: Option<PathBuf>,
}

pub fn fixtures() -> &'static Fixtures {
    static FIXTURES: OnceLock<Fixtures> = OnceLock::new();
    FIXTURES.get_or_init(build)
}

fn font_dir() -> PathBuf {
    let windir = std::env::var("WINDIR").unwrap_or_else(|_| r"C:\Windows".to_string());
    Path::new(&windir).join("Fonts")
}

fn font_files() -> Vec<PathBuf> {
    let dir = font_dir();
    let entries = std::fs::read_dir(&dir)
        .unwrap_or_else(|err| panic!("端到端测试需要可读的系统字体目录 {}：{err}", dir.display()));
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

fn build() -> Fixtures {
    let names = registered_names().unwrap_or_else(|err| panic!("GDI 字体枚举应可用：{err}"));
    let mut cjk: Option<(PathBuf, String)> = None;
    let mut non_cjk: Option<String> = None;
    let mut ext_b: Option<PathBuf> = None;

    for path in font_files() {
        let Ok(font) = LoadedFont::open(&path) else {
            continue;
        };
        let Some(registered) = registered_name(&font, &names) else {
            continue;
        };
        if cjk.is_none() && covers_common_chinese(&font) && !font.covers('𠀀') {
            cjk = Some((path.clone(), registered.clone()));
        }
        if non_cjk.is_none() && !font.covers('通') && font.covers('A') {
            non_cjk = Some(registered.clone());
        }
        if ext_b.is_none() && font.covers('𠀀') {
            ext_b = Some(path.clone());
        }
        if cjk.is_some() && non_cjk.is_some() && ext_b.is_some() {
            break;
        }
    }

    let mut missing = Vec::new();
    if cjk.is_none() {
        missing.push("覆盖常用汉字且不含扩展 B 字符的字体");
    }
    if non_cjk.is_none() {
        missing.push("已安装但不覆盖汉字、覆盖 ASCII 的字体（如 Arial）");
    }
    if !missing.is_empty() {
        panic!(
            "端到端测试需要系统字体目录 {} 中具备以下字体，未找到：{}",
            font_dir().display(),
            missing.join("、")
        );
    }

    let (cjk_path, cjk_name) = cjk.expect("上面已确认存在");
    Fixtures {
        cjk_path,
        cjk_name,
        non_cjk_name: non_cjk.expect("上面已确认存在"),
        ext_b_path: ext_b,
    }
}

/// 每个用例一个临时工作区，用完删掉。
pub struct Workspace {
    dir: PathBuf,
}

impl Workspace {
    pub fn new(tag: &str) -> Self {
        static COUNTER: AtomicU32 = AtomicU32::new(0);
        let dir = std::env::temp_dir().join(format!(
            "dnx-cli-e2e-{}-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed),
            tag
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("临时工作区应能建");
        Workspace { dir }
    }

    pub fn path(&self, name: &str) -> PathBuf {
        self.dir.join(name)
    }

    pub fn write(&self, name: &str, content: &str) -> PathBuf {
        let path = self.path(name);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).expect("子目录应能建");
        }
        std::fs::write(&path, content).expect("写临时文件应成功");
        path
    }

    /// 用动态挑出的字体写一份合法的 `fonts.toml`。
    pub fn fonts_toml(&self) -> PathBuf {
        let fixtures = fixtures();
        let toml = toml_path_value(&fixtures.cjk_path);
        let mut text = format!(
            "[fonts]\nxiao_biao_song = {toml}\nfang_song = {toml}\nhei_ti = {toml}\nkai_ti = {toml}\nsong_ti = {toml}\n"
        );
        if let Some(ext_b) = &fixtures.ext_b_path {
            text.push_str(&format!("ext_b = {}\n", toml_path_value(ext_b)));
        }
        self.write("fonts.toml", &text)
    }

    /// 目录里留下的 `.tmp`（原子写的临时文件）。
    pub fn leftover_temporaries(&self) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(&self.dir)
            .map(|entries| {
                entries
                    .filter_map(|entry| entry.ok())
                    .map(|entry| entry.file_name().to_string_lossy().into_owned())
                    .filter(|name| name.ends_with(".tmp"))
                    .collect()
            })
            .unwrap_or_default();
        names.sort();
        names
    }
}

impl Drop for Workspace {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// TOML 字符串字面量（Windows 路径里的反斜杠要转义）。
fn toml_path_value(path: &Path) -> String {
    format!("\"{}\"", path.display().to_string().replace('\\', "\\\\"))
}

/// 跑一次 `dnx-cli`。
pub fn run(args: &[&str]) -> Output {
    std::process::Command::new(env!("CARGO_BIN_EXE_dnx-cli"))
        .args(args)
        .output()
        .expect("dnx-cli 应能启动")
}

pub fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

pub fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

pub fn exit_code(output: &Output) -> i32 {
    output.status.code().unwrap_or(-1)
}

/// 样例路径的字符串形式（给 `Command::args` 用）。
pub fn sample(name: &str) -> String {
    samples_dir().join(name).display().to_string()
}
