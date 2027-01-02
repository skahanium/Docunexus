//! 已安装检测：问操作系统"这个名字在不在**注册显示名**里"（V-08、C-62）。
//!
//! **判据是注册显示名，不是 GDI 的字体映射器**（D-02，2026-12-24 实测）：
//! - GDI 映射器对字体文件 name ID 1 的**任意语言记录**都原样返回——
//!   `CreateFontIndirectW("FangSong_GB2312")` 之后 `GetTextFaceW` 给的就是 `FangSong_GB2312`；
//! - Word 的字体表（1481 条）与 GDI+ 的 `InstalledFontCollection`（368 族）**只有注册显示名**——
//!   `仿宋_GB2312` 在、`FangSong_GB2312` 不在。
//!
//! 两者口径不同：按 GDI 口径写进 docx 的名字，Word 打开后显示的是**另一个名字**（实测写
//! `FangSong_GB2312`、Word 显示 `仿宋_GB2312`），名字与 docx 对不上，正是 C-62 要防的那一类。
//! 所以判据取 [`registered_names`]，它同时也是 Word 认得的那个名字。
//!
//! **为什么不用"扫目录 + 解析 family name 建缓存"**：系统字体目录实测 716 个文件、
//! 937 MB，照那个方案做会把性能策略 §2 的冷启动 ≤1.5 秒与常驻内存 ≤200 MB 两条都破掉。
//! GDI 枚举是 O(系统字体数)、不读文件，而且测的正是 C-62 要防的那个失败模式——
//! **Word 会不会静默替换**。
//!
//! **全 crate 唯一的 unsafe（GDI 已安装检测 + S5.9 字体注册表读取）**：`windows` crate 里 `CreateFontIndirectW` / `GetDC` /
//! `SelectObject` / `GetTextFaceW` / `GetFontData` / `EnumFontFamiliesExW` / `DeleteObject`
//! 都是 `pub unsafe fn`，所以 crate 根用 `#![deny(unsafe_code)]` 而不是 `forbid`——
//! `forbid` 不能被 `allow` 覆盖。这里只做字体名解析与字形数据读取，不涉及任何绘制
//! （ADR-0002 的取向）。

#![allow(unsafe_code)]

use windows::Win32::Foundation::{
    ERROR_FILE_NOT_FOUND, ERROR_NO_MORE_ITEMS, ERROR_SUCCESS, LPARAM,
};
use windows::Win32::Graphics::Gdi::{
    CreateFontIndirectW, DeleteObject, EnumFontFamiliesExW, GetDC, GetFontData, GetTextFaceW,
    ReleaseDC, SelectObject, TEXTMETRICW, DEFAULT_CHARSET, GDI_ERROR, HGDIOBJ, LOGFONTW,
    LF_FACESIZE,
};
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, REG_SZ, RegCloseKey, RegEnumValueW,
    RegOpenKeyExW,
};
use windows::core::{PCWSTR, PWSTR};

use crate::error::FontError;

/// `lfFaceName` 最多能放多少个 UTF-16 码元：`LF_FACESIZE` 含结尾的 NUL。
const FACE_NAME_LIMIT: usize = LF_FACESIZE as usize - 1;

/// 系统注册的字体显示名（Word 字体表口径），按枚举顺序返回，可能含重复。
///
/// 这是"本机装了哪些字体、叫什么名字"的唯一权威口径：Word 与 GDI+ 的字体表都来自它，
/// 而 GDI 的字体映射器**更宽**（认 name ID 1 的任意语言记录），宽到会放过 Word 不认的名字。
pub fn registered_names() -> Result<Vec<String>, FontError> {
    // SAFETY：只碰 GDI 句柄，顺序固定——取 DC、枚举、还原/释放。回调里只往
    // `names` 里 push，不碰别的；枚举期间 `names` 的可变借用由我们独占持有。
    unsafe {
        let hdc = GetDC(None);
        if hdc.is_invalid() {
            return Err(FontError::Gdi { call: "GetDC" });
        }

        let logfont = LOGFONTW {
            // 让枚举覆盖全部字符集，不带偏见。
            lfCharSet: DEFAULT_CHARSET,
            ..Default::default()
        };
        let mut names: Vec<String> = Vec::new();
        let lparam = LPARAM(&mut names as *mut Vec<String> as isize);
        let result = EnumFontFamiliesExW(hdc, &logfont, Some(collect_face_name), lparam, 0);
        ReleaseDC(None, hdc);

        // 回调一律返回 1（继续），所以正常枚举结束时返回值非零；返回 0 且一个名字都没收到
        // 就是枚举失败——不能把"没枚举到"当成"一个字体都没装"。
        if result == 0 && names.is_empty() {
            return Err(FontError::Gdi {
                call: "EnumFontFamiliesExW",
            });
        }
        Ok(names)
    }
}

/// `EnumFontFamiliesExW` 的回调：把 face name 收进 `lparam` 指向的 `Vec<String>`。
///
/// 返回 1 表示继续枚举。`lpelf` 实际指向 `ENUMLOGFONTEXW`，它的首成员就是 `LOGFONTW`，
/// 所以按 `LOGFONTW` 读 `lfFaceName` 是安全的。
unsafe extern "system" fn collect_face_name(
    lpelf: *const LOGFONTW,
    _lpntm: *const TEXTMETRICW,
    _font_type: u32,
    lparam: LPARAM,
) -> i32 {
    // SAFETY：`lparam` 就是 `registered_names` 里那个 `Vec` 的可变借用，枚举期间没有别人动它；
    // `lpelf` 由 GDI 保证在回调期间有效。
    unsafe {
        let names = &mut *(lparam.0 as *mut Vec<String>);
        let face = (*lpelf).lfFaceName;
        let len = face
            .iter()
            .position(|&unit| unit == 0)
            .unwrap_or(face.len());
        let name = String::from_utf16_lossy(&face[..len]);
        if !name.is_empty() {
            names.push(name);
        }
    }
    1
}

/// 操作系统**注册显示名**里有没有 `family`。
///
/// **比较时忽略大小写**：Windows 的字体名大小写不敏感，要 `arial` 而系统注册的是 `Arial`
/// 时 Word 会正常解析，精确比较会把装着的字体误判成未安装。
pub fn is_installed(family: &str) -> Result<bool, FontError> {
    Ok(registered_names()?
        .iter()
        .any(|name| name.eq_ignore_ascii_case(family)))
}

/// 从操作系统读取已安装字体 `family` 的原始 sfnt 字节流（供 `skrifa` 做缺字校验）。
///
/// 先确认 `family` 是注册显示名（Word 认得的那个名字），再经 GDI 选中该字体、用
/// `GetFontData` 读出字节流——对 `.ttc` 集合先探测 `ttcf` 标签读整个集合，否则读单字体。
/// 不需要猜文件路径或查注册表（消除模板覆盖字体后的 C-20 缺字盲区）。
pub fn load_installed_font_bytes(family: &str) -> Result<Vec<u8>, FontError> {
    let face_name = encode_face_name(family)?;
    if !is_installed(family)? {
        return Err(FontError::NotInstalled {
            family: family.to_string(),
        });
    }

    // SAFETY：严格按 GetDC → CreateFontIndirectW → SelectObject → GetTextFaceW →
    // GetFontData(size) → GetFontData(read) → 还原/释放 的顺序执行。
    unsafe {
        let hdc = GetDC(None);
        if hdc.is_invalid() {
            return Err(FontError::Gdi { call: "GetDC" });
        }

        let logfont = LOGFONTW {
            lfCharSet: DEFAULT_CHARSET,
            lfFaceName: face_name,
            ..Default::default()
        };
        let hfont = CreateFontIndirectW(&logfont);
        if hfont.is_invalid() {
            ReleaseDC(None, hdc);
            return Err(FontError::Gdi {
                call: "CreateFontIndirectW",
            });
        }

        let previous = SelectObject(hdc, HGDIOBJ::from(hfont));
        if previous.is_invalid() {
            let _ = DeleteObject(HGDIOBJ::from(hfont));
            ReleaseDC(None, hdc);
            return Err(FontError::Gdi {
                call: "SelectObject",
            });
        }

        let result = (|| {
            // 边界检查：注册名选中后 GDI 仍可能给出别的 face（映射器的替换）。名字对不上就
            // 当未安装处理——宁可报错，也不把别的字体的字形数据当成这个字体的。
            let mut buffer = [0u16; LF_FACESIZE as usize];
            let copied = GetTextFaceW(hdc, Some(&mut buffer));
            if copied <= 0 {
                return Err(FontError::Gdi {
                    call: "GetTextFaceW",
                });
            }
            let len = (copied as usize).min(buffer.len());
            let resolved = String::from_utf16_lossy(&buffer[..len])
                .trim_end_matches('\0')
                .to_string();
            if !resolved.eq_ignore_ascii_case(family) {
                return Err(FontError::NotInstalled {
                    family: family.to_string(),
                });
            }

            let gdi_error = GDI_ERROR as u32;
            // 对于 `.ttc` 字体集合，dwTable=0 会返回从当前 face 偏移起截断的视图，表目录里的
            // 偏移量仍相对整个 TTC 文件头，直接喂给 skrifa 会读错表。先探测 `ttcf`（little-endian
            // 0x66637474）：若为 TTC 则读整个集合，再按 family name 匹配具体 face 索引；否则读单字体。
            const TTCF_TAG: u32 = u32::from_le_bytes(*b"ttcf");
            let ttc_size = GetFontData(hdc, TTCF_TAG, 0, None, 0);
            let (table_tag, size) = if ttc_size != gdi_error && ttc_size > 0 {
                (TTCF_TAG, ttc_size)
            } else {
                let single_size = GetFontData(hdc, 0, 0, None, 0);
                if single_size == gdi_error || single_size == 0 {
                    return Err(FontError::Gdi {
                        call: "GetFontData",
                    });
                }
                (0, single_size)
            };
            let mut bytes = vec![0u8; size as usize];
            let read = GetFontData(hdc, table_tag, 0, Some(bytes.as_mut_ptr().cast()), size);
            if read == gdi_error || read != size {
                return Err(FontError::Gdi {
                    call: "GetFontData",
                });
            }
            Ok(bytes)
        })();

        SelectObject(hdc, previous);
        let _ = DeleteObject(HGDIOBJ::from(hfont));
        ReleaseDC(None, hdc);
        result
    }
}

/// 把家族名编码进 `LOGFONTW.lfFaceName`。
///
/// **超长必须报错，不能静默截断**：拿半个名字去问 GDI，会得到一个假的"能解析"，
/// 而 C-62 要防的正是这种假阳性。
fn encode_face_name(family: &str) -> Result<[u16; LF_FACESIZE as usize], FontError> {
    let wide: Vec<u16> = family.encode_utf16().collect();
    if wide.len() > FACE_NAME_LIMIT {
        return Err(FontError::FaceNameTooLong {
            family: family.to_string(),
            limit: FACE_NAME_LIMIT,
        });
    }
    let mut buffer = [0u16; LF_FACESIZE as usize];
    buffer[..wide.len()].copy_from_slice(&wide);
    Ok(buffer)
}

/// 注册表字体项（S5.9 §3.1）：值名为注册显示名（可能带 `(TrueType)` 后缀或用 `&` 连接多个
/// 显示名），值数据为字体文件名或绝对路径。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RegistryFontEntry {
    pub(crate) value_name: String,
    pub(crate) data: String,
}

/// 系统与当前用户两个字体注册表项的读取结果（S5.9 §3.1）。
#[derive(Debug, Clone, Default)]
pub(crate) struct RegistryRead {
    pub(crate) entries: Vec<RegistryFontEntry>,
    /// 个别键读取失败的原因（非致命，由探测模块写入 notes）。
    pub(crate) errors: Vec<String>,
    /// 是否至少有一个键可读（用于判断注册表整体是否不可用）。
    pub(crate) ok: bool,
}

const FONTS_KEY: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\Fonts";

/// 读取系统与当前用户的字体注册表项（S5.9 §3.1）。
///
/// 只用 `windows` crate 的 registry API；单个键读不出只记录原因，不影响另一个键。
/// 当前用户没有安装过用户字体时 `HKCU` 键可能不存在，按空处理。
pub(crate) fn read_registry_font_entries() -> RegistryRead {
    let mut read = RegistryRead::default();
    for (label, hive) in [("HKLM", HKEY_LOCAL_MACHINE), ("HKCU", HKEY_CURRENT_USER)] {
        match read_fonts_key(hive) {
            Ok(entries) => {
                read.ok = true;
                read.entries.extend(entries);
            }
            Err(reason) => read
                .errors
                .push(format!("{label} 字体注册表读取失败：{reason}")),
        }
    }
    read
}

fn read_fonts_key(hive: HKEY) -> Result<Vec<RegistryFontEntry>, String> {
    let wide: Vec<u16> = FONTS_KEY
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let mut hkey = HKEY(std::ptr::null_mut());
    // SAFETY：只打开只读句柄；`wide` 以 NUL 结尾且在调用期间存活；失败时不做后续操作。
    let status = unsafe {
        RegOpenKeyExW(hive, PCWSTR(wide.as_ptr()), Some(0), KEY_READ, &mut hkey)
    };
    if status == ERROR_FILE_NOT_FOUND {
        return Ok(Vec::new());
    }
    if status != ERROR_SUCCESS {
        return Err(format!("RegOpenKeyExW 失败（错误码 {}）", status.0));
    }

    let mut entries = Vec::new();
    let mut index = 0u32;
    loop {
        let mut name_buf = vec![0u16; 1024];
        let mut name_len = name_buf.len() as u32;
        let mut data_buf = vec![0u8; 8192];
        let mut data_len = data_buf.len() as u32;
        let mut value_type = 0u32;
        // SAFETY：缓冲区长度与容量一致；仅在返回 ERROR_SUCCESS 时按有效长度切片。
        let status = unsafe {
            RegEnumValueW(
                hkey,
                index,
                Some(PWSTR(name_buf.as_mut_ptr())),
                &mut name_len,
                None,
                Some(&mut value_type),
                Some(data_buf.as_mut_ptr()),
                Some(&mut data_len),
            )
        };
        if status == ERROR_NO_MORE_ITEMS {
            break;
        }
        if status != ERROR_SUCCESS {
            // SAFETY：关闭上面成功打开的句柄后再返回错误。
            unsafe {
                let _ = RegCloseKey(hkey);
            }
            return Err(format!("RegEnumValueW 失败（错误码 {}）", status.0));
        }
        index += 1;
        if value_type != REG_SZ.0 {
            continue;
        }
        let name_end = (name_len as usize).min(name_buf.len());
        let value_name = String::from_utf16_lossy(&name_buf[..name_end]);
        let data_bytes = (data_len as usize).min(data_buf.len());
        let data_units: Vec<u16> = data_buf[..data_bytes - data_bytes % 2]
            .chunks_exact(2)
            .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
            .collect();
        let data = String::from_utf16_lossy(&data_units)
            .trim_end_matches('\0')
            .to_owned();
        if value_name.is_empty() || data.is_empty() {
            continue;
        }
        entries.push(RegistryFontEntry { value_name, data });
    }
    // SAFETY：关闭上面成功打开的句柄。
    unsafe {
        let _ = RegCloseKey(hkey);
    }
    Ok(entries)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_fonts::catalog;

    #[test]
    fn system_fonts_are_registered_under_their_display_names() {
        // 从注册显示名里动态取已安装名字（不硬编码中文名，非中文 Windows 也能跑通）。
        let catalog = catalog();
        for family in [
            catalog.ttf.registered_name(),
            catalog.cjk.registered_name(),
            catalog.ttc.registered_name(),
        ] {
            assert!(
                is_installed(family).expect("GDI 枚举应可用"),
                "本机应已注册 {family}"
            );
        }
    }

    #[test]
    fn unknown_family_is_not_registered() {
        assert!(
            !is_installed("这个字体名一定不存在XYZ").expect("GDI 枚举应可用"),
            "不存在的名字不应在注册显示名里"
        );
    }

    #[test]
    fn comparison_ignores_case_like_windows_does() {
        // Windows 的字体名大小写不敏感：同一个已注册名字换个大小写也算已安装。
        // 精确比较会把装着的字体误判成未安装，进而错误地拒绝导出。
        let family = catalog().ttf.registered_name();
        assert!(is_installed(family).expect("GDI 枚举应可用"));
        assert!(is_installed(&family.to_lowercase()).expect("GDI 枚举应可用"));
        assert!(is_installed(&family.to_uppercase()).expect("GDI 枚举应可用"));
    }

    #[test]
    fn enumeration_lists_the_fonts_it_claims_to() {
        let names = registered_names().expect("GDI 枚举应可用");
        let family = catalog().cjk.registered_name();
        assert!(
            names.iter().any(|name| name.eq_ignore_ascii_case(family)),
            "枚举结果里没有 {family}（共 {} 条）",
            names.len()
        );
    }

    #[test]
    fn overlong_name_is_rejected_not_truncated() {
        // 截断会拿到半个名字去问 GDI，得到一个假的"能解析"——C-62 要防的正是假阳性。
        let long = "字".repeat(FACE_NAME_LIMIT + 1);
        let err = load_installed_font_bytes(&long).unwrap_err();
        assert!(matches!(err, FontError::FaceNameTooLong { .. }), "{err}");
    }

    #[test]
    fn name_at_the_limit_is_accepted() {
        let exact = "字".repeat(FACE_NAME_LIMIT);
        // 不要求它安装成功，只要求不因为长度被拒。
        assert!(!matches!(
            load_installed_font_bytes(&exact),
            Err(FontError::FaceNameTooLong { .. })
        ));
    }

    #[test]
    fn installed_font_bytes_parse_for_ttf_and_ttc_faces() {
        let catalog = catalog();
        for family in [
            catalog.ttf.registered_name(),
            catalog.ttc.registered_name(),
            catalog.cjk.registered_name(),
            catalog.non_cjk.registered_name(),
        ] {
            let bytes = load_installed_font_bytes(family)
                .unwrap_or_else(|err| panic!("应能经 GDI 读出 {family} 字节流：{err}"));
            let font =
                crate::LoadedFont::from_bytes_for_family(format!("system:{family}"), bytes, family)
                    .unwrap_or_else(|err| panic!("{family} 字节流应可被 skrifa 解析：{err}"));
            assert!(
                font.family_names()
                    .iter()
                    .any(|n| n.eq_ignore_ascii_case(family)),
                "匹配到的 face 家族名应含 {family}，实际：{:?}",
                font.family_names()
            );
            assert!(font.covers('A'), "{family} 应覆盖 ASCII 'A'");
        }
    }

    #[test]
    fn uninstalled_font_bytes_return_not_installed() {
        let err = load_installed_font_bytes("这个字体名一定不存在XYZ").unwrap_err();
        assert!(matches!(err, FontError::NotInstalled { .. }), "{err}");
    }
}
