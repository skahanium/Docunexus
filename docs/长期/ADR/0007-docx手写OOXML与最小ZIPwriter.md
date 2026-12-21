# ADR-0007 docx 手写 OOXML 与最小 ZIP writer

> 类型：长期
> 状态：已采纳
> 创建：2026-12-21
> 最后更新：2026-12-21
> 关联：[需求与约束总册.md](../需求与约束总册.md) C-41、[ADR-0005](0005-docx走语义路径由Word排版.md)

## 背景

docx 是 zip 压缩的 OOXML。我们需要生成它，两件事要定：XML 怎么产出，zip 怎么写。

## 备选（XML）

**A. 用现成的 docx 库（如 `docx-rs`）**
- 优点：不用自己拼 XML
- 缺点：API 面向通用文档，公文版式的控制力弱（`docGrid`、`pgNumType`、奇偶页脚、分节）；公文版式要求细到 twips 级别

**B. 手写 OOXML**
- 优点：完全控制
- 缺点：元素顺序写错 Word 会报文件损坏，需要严格对照 schema

## 备选（ZIP）

**A. `zip` crate 9.10.0**
- 优点：成熟
- 缺点：**默认特性开了一大堆**：`aes-crypto`、`bzip2`、`deflate64`、`lzma`、`ppmd`、`time`、`zstd`、`xz`；deflate 默认走 `zlib-rs` + `zopfli`。对涉密环境的依赖审计太宽

**B. 手写最小 ZIP writer**
- 优点：只做需要的事（CRC32 + 本地头 + 中央目录 + EOCD），`miniz_oxide` 压缩；依赖面极小
- 缺点：要自己写对

## 决定

**XML 手写，ZIP 手写。**

docx 只需要 store 或 deflate，不需要加密、不需要 bzip2/lzma/zstd/xz。`zip` crate 的默认特性树远超需求。

## 后果

**得到**
- 依赖面极小，纯 Rust
- 公文版式参数完全可控到 twips 级别

**失去**
- OOXML 元素顺序必须自己保证——`w:pPr` / `w:rPr` / `w:sectPr` 都有固定子元素顺序，写错 Word 报文件损坏
- ZIP 格式细节要自己处理（CRC32、尺寸、数据描述符）

**需要注意**
- 生成后必须用 Word 实际打开验证，不能只看"文件生成了"
- 已调研确认的关键参数（2026-12-21）：

| 项 | 值 |
|---|---|
| `w:pgSz` | `w:w="11906" w:h="16838"` |
| `w:pgMar` | 上 2098 / 右 1474 / 下 1984 / 左 1587 twips |
| 版心 | 8845 × 12756 twips = 156.02 × 225.01 mm |
| `w:docGrid` | `w:type="linesAndChars" w:linePitch="579" w:charSpace="-848"` |
| 固定行距 | `w:spacing w:line="578" w:lineRule="exact"`（28.9 磅） |
| 字号 | `w:sz` 单位是半磅：16pt → `w:val="32"` |
| 奇偶页码 | `settings.xml` 的 `w:evenAndOddHeaders`（`CT_Settings` 第 48 个子元素，顺序敏感）+ 每节两个 `w:footerReference`（`default`=奇数页、`even`=偶数页） |
| 连续编页 | 省略 `w:pgNumType`；重新编页用 `w:pgNumType w:start="1"` |
| 分节 | `w:sectPr` 放在该节**最后一个段落**的 `w:pPr` 里；最后一节的 `w:sectPr` 是 `w:body` 的最后一个子元素；每节 `sectPr` 必须完整（页面设置不继承，页眉页脚才继承） |
| 页码域 | 复杂域：`begin` → `instrText(" PAGE ")` → `separate` → 缓存结果 → `end`，**必须闭合**；`w:instrText` 需要 `xml:space="preserve"` |
| 版记（**不做**，[ADR-0014](0014-只做正文版式不做版头版记.md)） | 无专用元素，用普通段落 + `w:pBdr` 上下边框（`w:sz` 单位是 1/8 磅）；保留备查 |

**待实测（V-06 / V-07）**：`linePitch=579` + `charSpace=-848` 能否真让 Word 显示每页 22 行每行 28 字；Word 对负 `charSpace` 的接受度。

2026-12-21 修订：版头版记不再生成（ADR-0014），上表"版记"一行保留备查。
