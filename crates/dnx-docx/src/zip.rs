//! 最小 ZIP writer 与 reader。
//!
//! 只支持 deflate（docx 用不到加密、bzip2/lzma/zstd/xz，见 ADR-0007）。
//! 写入时**固定时间戳**，保证同一输入生成字节完全相同的 docx。
//!
//! reader 供两处使用：测试里读回自己写出的包，以及 `--inspect` 检视外部 docx。

use miniz_oxide::deflate::compress_to_vec;
use miniz_oxide::inflate::{decompress_to_vec_with_limit, TINFLStatus};

/// 本地文件头签名。
const LOCAL_HEADER_SIG: u32 = 0x0403_4b50;
/// 中央目录头签名。
const CENTRAL_HEADER_SIG: u32 = 0x0201_4b50;
/// 中央目录结束记录（EOCD）签名。
const EOCD_SIG: u32 = 0x0605_4b50;
/// 压缩方式：deflate。
const METHOD_DEFLATE: u16 = 8;
/// 通用标志位 bit 11：文件名是 UTF-8。
const FLAG_UTF8: u16 = 0x0800;
/// 固定修改时间（DOS 格式）：00:00:00。
const FIXED_TIME: u16 = 0;
/// 固定修改日期（DOS 格式）：1980-01-01。
const FIXED_DATE: u16 = 0x0021;
/// 解压上限，防止构造过的包把内存撑爆。
const MAX_UNCOMPRESSED: u32 = 64 * 1024 * 1024;
/// 压缩级别。
const DEFLATE_LEVEL: u8 = 6;

/// 待写入的一个条目。
#[derive(Debug, Clone, Copy)]
pub struct ZipEntry<'a> {
    /// 条目路径（包内相对路径，用 `/` 分隔）。
    pub name: &'a str,
    /// 未压缩内容。
    pub data: &'a [u8],
}

/// 读出的一个条目。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadEntry {
    /// 条目路径。
    pub name: String,
    /// 解压后的内容。
    pub data: Vec<u8>,
}

/// 读取失败的原因。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ZipError {
    /// 找不到中央目录结束记录。
    NoEocd,
    /// 结构损坏。
    Malformed(&'static str),
    /// 不支持的压缩方式。
    UnsupportedMethod(u16),
    /// 解压失败。
    Inflate,
    /// CRC32 不匹配。
    CrcMismatch {
        /// 条目名。
        name: String,
    },
    /// 解压后大小超过上限。
    TooLarge {
        /// 条目名。
        name: String,
    },
}

impl std::fmt::Display for ZipError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ZipError::NoEocd => write!(f, "找不到 ZIP 中央目录结束记录（不是 ZIP，或被截断）"),
            ZipError::Malformed(what) => write!(f, "ZIP 结构损坏：{what}"),
            ZipError::UnsupportedMethod(method) => {
                write!(f, "不支持的压缩方式 {method}（只支持 store 与 deflate）")
            }
            ZipError::Inflate => write!(f, "deflate 解压失败"),
            ZipError::CrcMismatch { name } => write!(f, "条目 {name} 的 CRC32 不匹配（内容损坏）"),
            ZipError::TooLarge { name } => {
                write!(f, "条目 {name} 解压后超过 {} MiB 上限", MAX_UNCOMPRESSED / (1024 * 1024))
            }
        }
    }
}

impl std::error::Error for ZipError {}

/// CRC32（IEEE 802.3，多项式 `0xEDB88320`）。
pub fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &byte in data {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            let mask = if crc & 1 == 1 { 0xEDB8_8320 } else { 0 };
            crc = (crc >> 1) ^ mask;
        }
    }
    !crc
}

/// 把一组条目写成一个 ZIP 字节流。
///
/// 仅支持非 ZIP64 范围（条目数 ≤ `u16::MAX`、条目名 ≤ `u16::MAX` 字节、包体 ≤ `u32::MAX` 字节）；
/// 超限时 panic，不靠 `as` 静默截断。
pub fn write_zip(entries: &[ZipEntry<'_>]) -> Vec<u8> {
    let count = u16::try_from(entries.len()).expect("ZIP 条目数超过 u16::MAX（不支持 ZIP64）");
    let mut out = Vec::new();
    let mut central = Vec::new();

    for entry in entries {
        let offset = u32::try_from(out.len()).expect("ZIP 偏移超过 u32::MAX（不支持 ZIP64）");
        let packed = compress_to_vec(entry.data, DEFLATE_LEVEL);
        let packed_len = u32::try_from(packed.len()).expect("ZIP 压缩尺寸超过 u32::MAX");
        let unpacked_len = u32::try_from(entry.data.len()).expect("ZIP 原始尺寸超过 u32::MAX");
        let crc = crc32(entry.data);
        let name = entry.name.as_bytes();
        let name_len = u16::try_from(name.len()).expect("ZIP 条目名超过 u16::MAX 字节");

        // 本地文件头
        push_u32(&mut out, LOCAL_HEADER_SIG);
        push_u16(&mut out, 20); // version needed
        push_u16(&mut out, FLAG_UTF8);
        push_u16(&mut out, METHOD_DEFLATE);
        push_u16(&mut out, FIXED_TIME);
        push_u16(&mut out, FIXED_DATE);
        push_u32(&mut out, crc);
        push_u32(&mut out, packed_len);
        push_u32(&mut out, unpacked_len);
        push_u16(&mut out, name_len);
        push_u16(&mut out, 0); // extra field
        out.extend_from_slice(name);
        out.extend_from_slice(&packed);

        // 中央目录头
        push_u32(&mut central, CENTRAL_HEADER_SIG);
        push_u16(&mut central, 20); // version made by
        push_u16(&mut central, 20); // version needed
        push_u16(&mut central, FLAG_UTF8);
        push_u16(&mut central, METHOD_DEFLATE);
        push_u16(&mut central, FIXED_TIME);
        push_u16(&mut central, FIXED_DATE);
        push_u32(&mut central, crc);
        push_u32(&mut central, packed_len);
        push_u32(&mut central, unpacked_len);
        push_u16(&mut central, name_len);
        push_u16(&mut central, 0); // extra field
        push_u16(&mut central, 0); // comment
        push_u16(&mut central, 0); // disk number
        push_u16(&mut central, 0); // internal attrs
        push_u32(&mut central, 0); // external attrs
        push_u32(&mut central, offset);
        central.extend_from_slice(name);
    }

    let central_offset = u32::try_from(out.len()).expect("ZIP 中央目录偏移超过 u32::MAX");
    let central_size = u32::try_from(central.len()).expect("ZIP 中央目录大小超过 u32::MAX");
    out.extend_from_slice(&central);

    // 中央目录结束记录
    push_u32(&mut out, EOCD_SIG);
    push_u16(&mut out, 0); // disk number
    push_u16(&mut out, 0); // disk with central dir
    push_u16(&mut out, count);
    push_u16(&mut out, count);
    push_u32(&mut out, central_size);
    push_u32(&mut out, central_offset);
    push_u16(&mut out, 0); // comment length

    out
}

/// 读出一个 ZIP 字节流里的全部条目。
pub fn read_zip(bytes: &[u8]) -> Result<Vec<ReadEntry>, ZipError> {
    let eocd = find_eocd(bytes).ok_or(ZipError::NoEocd)?;
    let mut p = eocd + 4;
    skip(bytes, &mut p, 2 + 2 + 2)?; // disk、cd disk、entries on this disk
    let total = read_u16(bytes, &mut p)?;
    skip(bytes, &mut p, 4)?; // central dir size
    let central_offset = read_u32(bytes, &mut p)? as usize;

    let mut out = Vec::with_capacity(usize::from(total));
    let mut q = central_offset;
    for _ in 0..total {
        if read_u32(bytes, &mut q)? != CENTRAL_HEADER_SIG {
            return Err(ZipError::Malformed("中央目录签名不符"));
        }
        skip(bytes, &mut q, 2 + 2 + 2)?; // version made、version needed、flags
        let method = read_u16(bytes, &mut q)?;
        skip(bytes, &mut q, 2 + 2)?; // time、date
        let crc = read_u32(bytes, &mut q)?;
        let packed_size = read_u32(bytes, &mut q)? as usize;
        let unpacked_size = read_u32(bytes, &mut q)?;
        let name_len = usize::from(read_u16(bytes, &mut q)?);
        let extra_len = usize::from(read_u16(bytes, &mut q)?);
        let comment_len = usize::from(read_u16(bytes, &mut q)?);
        skip(bytes, &mut q, 2 + 2 + 4)?; // disk、internal attrs、external attrs
        let local_offset = read_u32(bytes, &mut q)? as usize;
        let name = read_string(bytes, &mut q, name_len)?;
        skip(bytes, &mut q, extra_len + comment_len)?;

        if unpacked_size > MAX_UNCOMPRESSED {
            return Err(ZipError::TooLarge { name });
        }

        // 本地头：签名 + 固定字段 + 名称 + extra
        let mut lp = local_offset;
        if read_u32(bytes, &mut lp)? != LOCAL_HEADER_SIG {
            return Err(ZipError::Malformed("本地文件头签名不符"));
        }
        skip(bytes, &mut lp, 2 + 2 + 2 + 2 + 2 + 4 + 4 + 4)?;
        let local_name_len = usize::from(read_u16(bytes, &mut lp)?);
        let local_extra_len = usize::from(read_u16(bytes, &mut lp)?);
        skip(bytes, &mut lp, local_name_len + local_extra_len)?;

        let packed = read_slice(bytes, &mut lp, packed_size)?;
        let data = match method {
            METHOD_DEFLATE => {
                decompress_to_vec_with_limit(packed, MAX_UNCOMPRESSED as usize).map_err(|err| {
                    if err.status == TINFLStatus::HasMoreOutput {
                        ZipError::TooLarge { name: name.clone() }
                    } else {
                        ZipError::Inflate
                    }
                })?
            }
            0 => packed.to_vec(),
            other => return Err(ZipError::UnsupportedMethod(other)),
        };
        if data.len() != unpacked_size as usize {
            return Err(ZipError::Malformed("解压后长度与中央目录声明不符"));
        }
        if crc32(&data) != crc {
            return Err(ZipError::CrcMismatch { name });
        }
        out.push(ReadEntry { name, data });
    }
    Ok(out)
}

fn find_eocd(bytes: &[u8]) -> Option<usize> {
    // EOCD 至少 22 字节，注释长度通常为 0；不足 22 字节绝不可能含有效 EOCD。
    if bytes.len() < 22 {
        return None;
    }
    let eocd_sig = EOCD_SIG.to_le_bytes();
    let min = bytes.len().saturating_sub(22 + 0xFFFF);
    (min..=bytes.len() - 22)
        .rev()
        .find(|&i| bytes[i..i + 4] == eocd_sig)
}

fn push_u16(out: &mut Vec<u8>, v: u16) {
    out.extend_from_slice(&v.to_le_bytes());
}

fn push_u32(out: &mut Vec<u8>, v: u32) {
    out.extend_from_slice(&v.to_le_bytes());
}

fn read_slice<'a>(bytes: &'a [u8], pos: &mut usize, len: usize) -> Result<&'a [u8], ZipError> {
    let end = pos.checked_add(len).ok_or(ZipError::Malformed("长度溢出"))?;
    let slice = bytes.get(*pos..end).ok_or(ZipError::Malformed("越过文件末尾"))?;
    *pos = end;
    Ok(slice)
}

fn skip(bytes: &[u8], pos: &mut usize, len: usize) -> Result<(), ZipError> {
    read_slice(bytes, pos, len).map(|_| ())
}

fn read_u16(bytes: &[u8], pos: &mut usize) -> Result<u16, ZipError> {
    let slice = read_slice(bytes, pos, 2)?;
    Ok(u16::from_le_bytes([slice[0], slice[1]]))
}

fn read_u32(bytes: &[u8], pos: &mut usize) -> Result<u32, ZipError> {
    let slice = read_slice(bytes, pos, 4)?;
    Ok(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

fn read_string(bytes: &[u8], pos: &mut usize, len: usize) -> Result<String, ZipError> {
    let slice = read_slice(bytes, pos, len)?;
    String::from_utf8(slice.to_vec()).map_err(|_| ZipError::Malformed("条目名不是 UTF-8"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crc32_matches_the_standard_check_value() {
        // CRC32 的标准校验值
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
        assert_eq!(crc32(b""), 0);
    }

    #[test]
    fn round_trip_preserves_names_order_and_bytes() {
        let entries = [
            ZipEntry { name: "[Content_Types].xml", data: b"<Types/>" },
            ZipEntry { name: "word/document.xml", data: "正文内容".as_bytes() },
            ZipEntry { name: "word/empty.xml", data: b"" },
        ];
        let bytes = write_zip(&entries);
        let read = read_zip(&bytes).expect("应能读回");
        assert_eq!(read.len(), 3);
        assert_eq!(read[0].name, "[Content_Types].xml");
        assert_eq!(read[0].data, b"<Types/>");
        assert_eq!(read[1].name, "word/document.xml");
        assert_eq!(read[1].data, "正文内容".as_bytes());
        assert_eq!(read[2].data, b"");
    }

    #[test]
    fn writing_twice_gives_identical_bytes() {
        // 固定时间戳保证可复现：同一输入必须生成字节完全相同的包
        let entries = [ZipEntry { name: "a.xml", data: b"hello hello hello" }];
        assert_eq!(write_zip(&entries), write_zip(&entries));
    }

    #[test]
    fn eocd_points_at_the_central_directory() {
        let entries = [ZipEntry { name: "a.xml", data: b"x" }];
        let bytes = write_zip(&entries);
        let eocd = find_eocd(&bytes).expect("应有 EOCD");
        let mut p = eocd + 4;
        skip(&bytes, &mut p, 2 + 2 + 2).unwrap();
        let total = read_u16(&bytes, &mut p).unwrap();
        let central_size = read_u32(&bytes, &mut p).unwrap();
        let central_offset = read_u32(&bytes, &mut p).unwrap();
        assert_eq!(total, 1);
        assert_eq!(central_offset as usize + central_size as usize, eocd);
    }

    #[test]
    fn corrupted_data_is_rejected() {
        let entries = [ZipEntry { name: "a.xml", data: b"hello hello hello hello" }];
        let mut bytes = write_zip(&entries);
        // 破坏压缩数据中部的一个字节
        let mid = bytes.len() / 3;
        bytes[mid] ^= 0xFF;
        assert!(read_zip(&bytes).is_err());
    }

    #[test]
    fn tiny_inputs_return_no_eocd_instead_of_panicking() {
        for input in [&b""[..], &b"PK"[..], &b"1234"[..], &[0u8; 21][..]] {
            assert_eq!(read_zip(input), Err(ZipError::NoEocd));
        }
    }

    #[test]
    fn mismatched_unpacked_size_is_rejected() {
        let entries = [ZipEntry { name: "a.xml", data: b"hello world" }];
        let mut bytes = write_zip(&entries);
        let eocd = find_eocd(&bytes).unwrap();
        let mut p = eocd + 16;
        let cd_offset = read_u32(&bytes, &mut p).unwrap() as usize;
        // 中央目录第 24..28 字节是 unpacked_size；把它篡改小（不改变压缩流本身）。
        bytes[cd_offset + 24..cd_offset + 28].copy_from_slice(&3u32.to_le_bytes());
        assert_eq!(
            read_zip(&bytes),
            Err(ZipError::Malformed("解压后长度与中央目录声明不符"))
        );
    }
}
