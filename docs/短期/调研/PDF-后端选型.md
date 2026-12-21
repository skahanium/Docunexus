# PDF 后端选型调研

> 类型：短期
> 状态：生效
> 创建：2026-12-21
> 最后更新：2026-12-21
> **服务阶段**：PDF 后端选型（**未结束**）
> 关联：[ADR-0006](../../长期/ADR/0006-PDF后端选krilla.md)、[需求与约束总册.md](../../长期/需求与约束总册.md) C-39 C-40

## 1. 本文档的寿命

**服务阶段未结束，结束后本文档即删除。** 阶段关闭的条件：

- `dnx-pdf` 用 krilla 实现完成并通过验收（PDF 文字可复制检索）
- 或 ADR-0006 的"备选路线保留条件"被触发，本文档转为重新选型的输入

阶段结束时，先把结论提炼进 ADR-0006 或相关长期文档，再删除本文档。

**调研日期：2026-12-21。** 依赖版本会变，重新评估时需重新核对。

## 2. 硬约束

- 纯 Rust，无 C/C++ 依赖，无外部二进制
- 内嵌中文字体：子集化 + CID-keyed Type0 + 正确的 ToUnicode CMap
- 生成的 PDF 文字必须可选中、可复制、可检索
- 绝对定位（我们算好每个字形的位置）
- 固定页面尺寸、分节页码（含奇偶页位置）、内嵌位图、矢量线条与矩形
- 完全离线运行，作为库使用而非命令行

## 3. 候选对比

| Crate | 版本 | 许可 | 最后发布 | 正常依赖 | 结论 |
|---|---|---|---|---|---|
| **krilla** | 0.8.2 | MIT OR Apache-2.0 | 2026-06-04 | ~17（+9 可选） | **选定** |
| **pdf-writer** | 0.16.0 | MIT OR Apache-2.0 | 2026-12-14 | 4 | 备选路线 |
| subsetter | 0.2.6 | MIT OR Apache-2.0 | 2026-06-04 | 1（rustc-hash） | 字体子集化，两条路线都用 |
| skrifa | 0.50.0 | MIT OR Apache-2.0 | 2026-11-10 | fontations | 字体读取，核心层已用 |
| printpdf | 0.14.0 | MIT AND BSD-3-Clause | 2026-12-19 | ~12（+9 可选） | 不推荐 |
| pdf_oxide | 0.3.78 | MIT OR Apache-2.0 | 2026-09-08 | ~35（+25 可选） | 不推荐 |
| lopdf | 0.48.0 | MIT | 2026-12-04 | ~20 | 不推荐 |
| genpdf | 0.2.0 | Apache-2.0 OR MIT | 2021-06-17 | 4 | 已废弃 |
| allsorts | 0.17.0 | Apache-2.0 | 2026-05-13 | ~20（含 libc） | CJK 行为未验证 |
| fontcull | 2.0.1 | MIT | 2026-01-23 | — | WOFF2 需 C++，默认开启 |
| hayro-write | 0.11.0 | Apache-2.0 OR MIT | 2026-12-14 | — | 重写已有 PDF 页面，不是生成器 |

`klippa` **不是字体 crate**——crates.io 上的 `klippa` 0.2.6 是"矩形窗口几何裁剪"。字体子集化的分支是 `fontcull-klippa`。

## 4. krilla 0.8.2 详情

### 4.1 定位

**Typst 的 PDF 后端。** `typst-pdf 0.15.1`（2026-07-17）依赖 `krilla ^0.8.2` + `krilla-svg ^0.8.1`。

- 纯 Rust，krilla 自身无 unsafe
- MSRV **1.92**
- 基于 `pdf-writer ^0.15` + `subsetter ^0.2.6` + `skrifa ^0.42` + `tiny-skia-path` + `xmp-writer` + `flate2`
- 可选：`rayon`、`rustybuzz`、`png` / `zune-jpeg` / `image-webp` / `gif`、`comemo`、`hayro-write`
- 只写不读
- CI 里用 veraPDF 验证；README 称有 90+ 快照测试、210+ 视觉测试，覆盖 Ghostscript / MuPDF / Poppler / PDFBox / PDFium / Quartz

### 4.2 字体嵌入（源码确认，`crates/krilla/src/text/cid.rs`）

- 用 `subsetter::subset_with_variations` + `GlyphRemapper` 子集化
- **CID 就是重映射后的字形 ID**（从 0 连续，`.notdef` 始终保留）
- 父字体始终 `Identity-H`
- 后代字体：CFF 用 CIDFontType0（`/FontFile3`），glyf 用 CIDFontType2（`/FontFile2` + 显式 `/CIDToGIDMap /Identity`）
- `/W` 宽度按 1000 单位 em 缩放
- 字体描述符、`CIDSet`（PDF 版本允许时）
- base font 名字带六字母子集标签

### 4.3 ToUnicode（源码确认）

构建 `UnicodeCmap`（Adobe/Identity 系统信息，水平书写模式），对除 `.notdef` 外的每个 CID 发出 `pair_with_multiple(gid, text.chars())`。

**以下情况产生验证错误**：映射缺失、空文本、禁止的控制码点、**私用区字符**。

私用区字符对 CJK 字体是已知隐患——但 krilla 报错而非静默生成错误 PDF，符合"绝不静默降级"。

### 4.4 定位 API

```rust
Surface::draw_text(start: Point, font, font_size, text: &[str], outlined, direction)
Surface::draw_glyphs(start, glyphs: &[impl Glyph], font, text: &[str], font_size, outlined)
```

`Glyph` trait 逐字形控制：

```rust
glyph_id() -> GlyphId
text_range() -> Range<usize>
x_advance(size), x_offset(size), y_offset(size), y_advance(size)
location() -> Option<Location>
```

位置从 `start` 按 advance / offset 累加——**可以表达任意绝对位置**。

**但没有原始内容流逃生口**：`stream_builder()` 只用于 mask / pattern 内容。这是选它的主要代价。

### 4.5 页面

- `PageSettings::new(Size)` / `from_wh(w, h)`
- `with_media_box` / `with_crop_box` / `with_bleed_box` / `with_trim_box` / `with_art_box`
- `with_page_label(PageLabel)`，`page::NumberingStyle`
- **注意**：`PageLabel` 只设置 PDF 的 page-label 字典，**不是可见页码**。可见页码要自己在显示列表里排

### 4.6 PDF/A

`krilla::configure::validate::Archival`：`A1_A, A1_B, A2_A, A2_B, A2_U, A3_A, A3_B, A3_U, A4, A4F, A4E`；`Accessibility`（PDF/UA-1）；`Validator` / `Validators` / `ValidatorsBuilder`。

违规项在 `document.finish()` 时作为错误返回。

**本项目不用 PDF/A**（C-39），但这说明它的输出质量有外部验证。

### 4.7 明确不提供

文字排版、表格、自动分页、页眉页脚、加密、数字签名。**我们自己做排版，这正好。**

## 5. subsetter 与 CJK 的坑

**`subsetter` 已经把 CJK 的经典坑填平了。**

```
subset(data: &[u8], index: u32, mapper: &GlyphRemapper) -> Result<Vec<u8>>
subset_with_variations(...)   // feature: variable-fonts
```

行为：

- **字形 ID 被重编号为连续值**。必须保留 `GlyphRemapper`，用 `GlyphRemapper::get(orig_gid) -> new_gid`
- **`cmap` 表被删除**。PDF 写入器必须自己提供字符映射（即 ToUnicode）
- **CFF**：SID-keyed CFF 被转成 CID-keyed，且**对所有字体强制新 GID → CID 恒等映射**（无论原映射如何）。所以子集化后 CID == 新 GID，`Identity-H` + `/CIDToGIDMap /Identity` 一定正确
- 输出仅供 PDF 使用；丢弃 `OS/2`、`gasp`、`VORG`；保留 `name` / copyright
- 普通 `subset()` 不支持 CFF2（`variable-fonts` 路径会把 CFF2 转成 TrueType）

**手写管线的关键后果**：因为 `cmap` 被删，ToUnicode 必须从**原始**字体的 `cmap`（字符 → 原始 GID）建，再经 `GlyphRemapper` 翻译成新 CID。多字符 cluster 需要 `UnicodeCmap::pair_with_multiple`。私用区码点是实际隐患。

## 6. 备选路线：pdf-writer + subsetter + skrifa

**触发条件**（ADR-0006）：`Glyph` trait 无法表达必需的排版效果；或依赖面在涉密审计中成为问题。

`pdf-writer 0.16.0`：纯 Rust，只有 4 个依赖（bitflags、itoa、memchr、ryu），只写不读，**不校验**（"required fields and reference IDs are not validated"），**不做压缩**（无 flate2 依赖）。

### 6.1 已提供的原语

```rust
Chunk::type0_font  -> Type0Font { base_font, encoding_predefined/encoding_cmap, descendant_font, to_unicode }
Chunk::cid_font    -> CidFont { subtype, base_font, system_info, font_descriptor, default_width, widths(), cid_to_gid_map_predefined/cid_to_gid_map_stream }
pdf_writer::types::UnicodeCmap::new(name, SystemInfo).with_writing_mode(..).pair(glyph, char).pair_with_multiple(glyph, chars).finish()
```

内容流算子齐全：`BT`/`ET`、`Tf`、`Tm`、`Td`、`TD`、`T*`、`Tj`、`'`、**`show_positioned()` → TJ 数组**、路径算子（`move_to` / `line_to` / `cubic_to` / `rect`）、`stroke` / `fill_*`、`q`/`Q`、`cm`、`Do`。

`writers::ImageXObject`、`FormXObject`、`ExtGraphicsState`、`Page`、`Pages`、`Catalog`。

**文档明确说明 `/CIDToGIDMap` 对 PDF/A 是必需的。**

### 6.2 需要自己写的

1. 字体嵌入：`Type0Font`（`Identity-H`）→ `CidFont`（CFF 用 CIDFontType0 + `/FontFile3`，glyf 用 CIDFontType2 + `/FontFile2`；`/CIDSystemInfo` Adobe-Identity-0；`/CIDToGIDMap /Identity`；`/W` 从 skrifa advance 按 1000/em 缩放；`/DW`；可选 `CIDSet`）→ `FontDescriptor`（flags、FontBBox、ItalicAngle、Ascent/Descent/CapHeight/StemV）→ 子集流加 `Filter::FlateDecode`
2. 子集化驱动：收集用到的原始 GID → `GlyphRemapper` → `subsetter::subset(data, index, &remapper)`；保留 orig→new 映射
3. ToUnicode：从**原始** cmap 经 remapper 翻译；处理连字、多字符 cluster、PUA
4. 流压缩（pdf-writer 不做）；对象流与 xref 设置（`Settings { pretty }` 是唯一的旋钮）
5. PDF/A（如果将来需要）：XMP 元数据（`xmp-writer` 0.3）、OutputIntent + sRGB ICC profile、`/ID`、A-1 的透明度限制、`/MarkInfo` + `/StructTreeRoot`、不加密
6. 图像 XObject（DCTDecode 直通 vs Flate 原始）、矢量算子、页字典、page label、分节编号

## 7. 不推荐的理由

**printpdf 0.14**：
- PDF/A 的 a 和 u 级别被**静默降级为 b**（无标签与 Unicode 校验）
- 子集化被 `text_layout` 特性把持，而该特性拉 azul-layout + rust-fontconfig + allsorts；文档说明没有它"cannot shape text or subset fonts"
- API 变动频繁：0.12.9 → 0.13.4 → 0.14.0 全在 2026 年 11–12 月

**pdf_oxide 0.3.78**：
- 依赖面约 10 倍
- **写入侧 ToUnicode 未文档化、未验证**——`fonts::cmap` 里的项是解析侧的；README 对可选中/可检索、字体内嵌、子集化没有任何声明
- 可选依赖含原生库：`lcms2`、`ort`（ONNX）、**`pdfium-render`**、`aws-lc-rs`、`pyo3`；还带 C `ffi` 模块和 19 种语言绑定

**lopdf 0.48.0**：对象模型 + 解析 + 写入，但**无字体嵌入、无子集化、无 ToUnicode 辅助、无 PDF/A**。纯生成场景比 pdf-writer 开销更大。

**genpdf 0.2.0**：2021-06-17 后无更新，依赖 `printpdf ^0.3.4` + `rusttype 0.8`，无 CJK 子集化。

**allsorts 0.17.0**：有 `subset` 和 `cff` 模块，但文档**未说明** CID-keyed CFF 子集化语义与 GID 重映射；拉 `libc`、`brotli-decompressor`、`ouroboros`、`pathfinder_geometry`。

**fontcull 2.0.1**：WOFF2 需要 C++ 且默认开启，必须 `default-features = false`；CID/CJK 行为未文档化。
