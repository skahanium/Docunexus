# ADR-0006 PDF 后端选 krilla

> 类型：长期
> 状态：已废弃
> 创建：2026-12-21
> 最后更新：2026-12-21
> 关联：[需求与约束总册.md](../需求与约束总册.md) C-39 C-40、[ADR-0004](0004-排版引擎产出显示列表多后端共用.md)、[ADR-0017](0017-只输出docx砍掉预览与PDF.md)

> **2026-12-21 已废弃**：PDF 不做（[ADR-0017](0017-只输出docx砍掉预览与PDF.md)），krilla 不引入依赖，`dnx-pdf` 不建。本文档正文保留作决策沿革——将来若重启 PDF，这套选型依据仍然可用。

## 背景

PDF 输出必须纯 Rust（无 C/C++ 依赖、无外部二进制），必须内嵌中文字体并保证文字可复制可检索。

CJK 是这条路上的经典坑：字体子集化会删掉 `cmap` 表，CID 映射容易错，ToUnicode 写错会导致文字无法复制——而且**这个错误不容易自己发现**。

## 备选

调研于 2026-12-21，结论如下：

| 候选 | 版本 | 结论 |
|---|---|---|
| **krilla** | 0.8.2 | Typst 的 PDF 后端（`typst-pdf 0.15.1` 依赖它）。子集化 → CID-keyed Type0 → Identity-H → `/CIDToGIDMap` → ToUnicode 全链路做对，CI 里用 veraPDF 验证 |
| **pdf-writer** + subsetter + skrifa | 0.16 / 0.2.6 / 0.50 | 依赖极少（pdf-writer 只有 4 个依赖）、内容流完全可控，但字体嵌入要全部自己写 |
| printpdf | 0.14.0 | PDF/A 的 a/u 级别被静默降级为 b；子集化功能被 `text_layout` 特性（azul-layout）把持；API 变动频繁 |
| pdf_oxide | 0.3.78 | 依赖面约 10 倍；写入侧 ToUnicode 未验证；可选依赖含 `pdfium-render` 等原生库 |
| genpdf | 0.2.0 | 2021 年后无更新，已废弃 |
| lopdf | 0.48.0 | 只有对象模型，无字体嵌入与子集化 |

## 决定

**采用 krilla 0.8.2。**

关键理由：

1. **"文字能否复制检索"是公文 PDF 的硬需求**（C-40）。krilla 把它做对了且有 Typst 的生产验证；自己写则只能靠人工验证
2. 用户已定"普通 PDF 就行，不追 PDF/A"（C-39），krilla 最大的优势（PDF/A 验证）用不上，但它把最隐蔽的坑填了
3. 依赖面约 17 个纯 Rust crate，对比 cpui 的 108 个不算负担
4. 位置控制通过 `Glyph` trait 表达（`x_advance` / `x_offset` / `y_offset` / `y_advance`），够我们逐字形定位

**关键事实：`subsetter` 已经把 CJK 的坑填平。** 它会删掉 `cmap` 表，但强制新 GID → CID 的恒等映射，所以 `Identity-H` + `/CIDToGIDMap /Identity` 一定正确。

## 后果

**得到**
- 字体嵌入、子集化、CID 映射、ToUnicode 全链路正确且有生产验证
- 位置由 `Glyph` trait 表达，够用
- 纯 Rust，无 C 依赖，无网络依赖

**失去**
- **krilla 没有原始内容流逃生口**（`stream_builder()` 只用于 mask/pattern 内容）。如果将来发现 `Glyph` 表达力不够，就得换到 pdf-writer 路线
- MSRV 1.92（当前工具链 1.94.1，可接受）
- 比 pdf-writer 路线多约 12 个依赖

**需要注意**
- 换到 pdf-writer 路线时，ToUnicode 必须从**原始**字体的 cmap 建，再经 `GlyphRemapper` 翻译成新 CID；多字符 cluster 要用 `pair_with_multiple`；私用区字符是已知隐患
- krilla 对私用区字符会**报验证错误**而非静默生成错误 PDF——这符合"绝不静默降级"的原则
- 页码、页眉页脚 krilla 不提供，由我们自己在显示列表里排

## 备选路线的保留条件

如果出现以下任一情况，重新评估换到 pdf-writer + subsetter + skrifa：
- `Glyph` trait 无法表达某些必需的排版效果
- 依赖面在涉密环境审计中成为问题
