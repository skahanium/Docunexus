//! 已安装检测：问操作系统"这个名字能不能解析到一个字体"（V-08、C-62）。
//!
//! **为什么不用"扫目录 + 解析 family name 建缓存"**：系统字体目录实测 716 个文件、
//! 937 MB，照那个方案做会把性能策略 §2 的冷启动 ≤1.5 秒与常驻内存 ≤200 MB 两条都破掉。
//! GDI 解析是 O(1)，而且测的正是 C-62 要防的那个失败模式——**Word 会不会静默替换**。
//!
//! **全 crate 唯一的 unsafe**：`windows` crate 里 `CreateFontIndirectW` / `GetDC` /
//! `SelectObject` / `GetTextFaceW` / `DeleteObject` 都是 `pub unsafe fn`，所以 crate 根用
//! `#![deny(unsafe_code)]` 而不是 `forbid`——`forbid` 不能被 `allow` 覆盖。
//! 这里只做字体名解析，不涉及任何绘制（ADR-0002 的取向）。

#![allow(unsafe_code)]

use windows::Win32::Graphics::Gdi::{
    CreateFontIndirectW, DeleteObject, GetDC, GetFontData, GetTextFaceW, ReleaseDC, SelectObject,
    DEFAULT_CHARSET, GDI_ERROR, HGDIOBJ, LOGFONTW, LF_FACESIZE,
};

use crate::error::FontError;

/// `lfFaceName` 最多能放多少个 UTF-16 码元：`LF_FACESIZE` 含结尾的 NUL。
const FACE_NAME_LIMIT: usize = LF_FACESIZE as usize - 1;

/// 问操作系统：把 `family` 当家族名请求一个字体，它实际给的是哪个字面名。
///
/// GDI 的字体映射器**永远会给某个字体**——名字不存在时它会悄悄换成最接近的。
/// 所以这个函数几乎总是成功；判定"未安装"要靠 [`is_resolvable`] 比较给的名字与要的名字。
pub fn resolve_face(family: &str) -> Result<String, FontError> {
    let face_name = encode_face_name(family)?;

    // SAFETY：这一段只碰 GDI 句柄，顺序固定——取 DC、建字体、选入、读名字、
    // 还原、删字体、放 DC。每一步失败都提前返回并释放已持有的句柄。
    unsafe {
        let hdc = GetDC(None);
        if hdc.is_invalid() {
            return Err(FontError::Gdi { call: "GetDC" });
        }

        let logfont = LOGFONTW {
            // 让映射器按名字匹配，不带字符集偏见。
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
            // 屏幕 DC 的默认字体永远有效，所以 previous 无效就是选入失败。
            // 不查的话 GetTextFaceW 会读到 DC 的默认字体，给出一个错的答案——
            // 而错的方向是"把装着的字体判成未安装"，同样不能接受。
            let _ = DeleteObject(HGDIOBJ::from(hfont));
            ReleaseDC(None, hdc);
            return Err(FontError::Gdi {
                call: "SelectObject",
            });
        }
        let mut buffer = [0u16; LF_FACESIZE as usize];
        let copied = GetTextFaceW(hdc, Some(&mut buffer));
        SelectObject(hdc, previous);
        let _ = DeleteObject(HGDIOBJ::from(hfont));
        ReleaseDC(None, hdc);

        if copied <= 0 {
            return Err(FontError::Gdi {
                call: "GetTextFaceW",
            });
        }
        let len = (copied as usize).min(buffer.len());
        // 返回值可能含结尾 NUL；截断时也可能没写 NUL，两种都靠 trim 收口。
        Ok(String::from_utf16_lossy(&buffer[..len])
            .trim_end_matches('\0')
            .to_string())
    }
}

/// 操作系统能不能把 `family` 原样解析到一个字体。
///
/// **比较时忽略大小写**：Windows 的字体名大小写不敏感，要 `simsun` 而系统注册的是
/// `SimSun` 时 GDI 会正常解析，精确比较会把装着的字体误判成未安装。
/// 忽略大小写不会引入假阳性——真被替换时给的名字差的不只是大小写。
pub fn is_resolvable(family: &str) -> Result<bool, FontError> {
    Ok(resolve_face(family)?.eq_ignore_ascii_case(family))
}

/// 从操作系统读取已安装字体 `family` 的原始 sfnt 字节流（供 `skrifa` 做缺字校验）。
///
/// 先用 `GetTextFaceW` 确认没有发生 GDI 静默替换（C-62），再调 `GetFontData(hdc, 0, 0, ...)`
/// 读取当前 face 的完整 sfnt 数据——对 `.ttc` 集合也直接拿到当前选中的单个 face，不需要
/// 猜文件路径或查注册表（消除模板覆盖字体后的 C-20 缺字盲区）。
pub fn load_installed_font_bytes(family: &str) -> Result<Vec<u8>, FontError> {
    let face_name = encode_face_name(family)?;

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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn installed_family_resolves_to_itself() {
        assert!(is_resolvable("仿宋").expect("GDI 应可用"), "本机装了仿宋");
        assert!(is_resolvable("黑体").expect("GDI 应可用"), "本机装了黑体");
    }

    #[test]
    fn unknown_family_is_substituted() {
        // GDI 永远会给某个字体，所以"给的名字 ≠ 要的名字"才是未安装的判据。
        let wanted = "这个字体名一定不存在XYZ";
        let actual = resolve_face(wanted).expect("GDI 永远会给某个字体");
        assert_ne!(actual, wanted, "GDI 竟然原样返回了不存在的名字");
        assert!(!is_resolvable(wanted).expect("GDI 应可用"));
    }

    #[test]
    fn comparison_ignores_case_like_windows_does() {
        // Windows 的字体名大小写不敏感：要 "arial"、系统给 "Arial" 也算解析成功。
        // 精确比较会把装着的字体误判成未安装，进而错误地拒绝导出。
        assert!(is_resolvable("Arial").expect("GDI 应可用"));
        assert!(is_resolvable("arial").expect("GDI 应可用"));
    }

    #[test]
    fn overlong_name_is_rejected_not_truncated() {
        // 截断会拿到半个名字去问 GDI，得到一个假的"能解析"——C-62 要防的正是假阳性。
        let long = "字".repeat(FACE_NAME_LIMIT + 1);
        let err = resolve_face(&long).unwrap_err();
        assert!(matches!(err, FontError::FaceNameTooLong { .. }), "{err}");
    }

    #[test]
    fn name_at_the_limit_is_accepted() {
        let exact = "字".repeat(FACE_NAME_LIMIT);
        // 不要求它解析成功，只要求不因为长度被拒。
        assert!(!matches!(
            resolve_face(&exact),
            Err(FontError::FaceNameTooLong { .. })
        ));
    }

    #[test]
    fn installed_font_bytes_parse_for_ttf_and_ttc_faces() {
        for family in ["仿宋", "宋体", "新宋体", "Arial"] {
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
