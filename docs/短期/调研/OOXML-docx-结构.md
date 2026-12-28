# OOXML docx 结构调研

> 类型：短期
> 状态：生效
> 创建：2026-12-21
> 最后更新：2026-12-25
> **服务阶段**：docx 后端实现（**未结束**）
> 关联：[ADR-0005](../../长期/ADR/0005-docx走语义路径由Word排版.md)、[ADR-0007](../../长期/ADR/0007-docx手写OOXML与最小ZIPwriter.md)、[公文版式规范.md](../../长期/公文版式规范.md)

## 1. 本文档的寿命

**服务阶段未结束，结束后本文档即删除。** 阶段关闭的条件：

- `dnx-docx` 实现完成，生成的 docx 用 Word 打开验证通过
- ~~S1.1 探针通过：Word 可正常打开、每页 22 行、22 磅标题是否被裁切有结论~~ **已满足（2026-12-21）**；**真实字体复测已完成（2026-12-24）**：22 磅标题在 `exact` 下会裁切，标题段改 `atLeast`（见 §5 与 [阶段 1 S1.1 探针报告](../验证/阶段1-S1.1-探针报告.md) §9）。**2026-12-25 目视复核：未观察到字形裁切**（墨迹 19.9–20.7 磅 < 28.8 磅行框），"会裁切"是行高推断、缺字形证据；`atLeast` 现行决策未改动，处置待裁决（探针报告 §9.5、[技术债务.md](../../长期/技术债务.md) D-21）

> 2026-12-21 提示：版头（红头、发文字号、密级、紧急程度）、主送、抄送、印发机关与印发日期、版记**不再生成**（[ADR-0014](../../长期/ADR/0014-只做正文版式不做版头版记.md)）。本文档中这些要素的 OOXML 写法（尤其 §11 版记）保留备查，实现时不要照做。
>
> 2026-12-21 提示：字符网格与字距压缩**不再使用**（[ADR-0016](../../长期/ADR/0016-正文不强制每行28字采用自然字宽与固定行距.md)）——§4 整体不用，行距改为 28.8 磅 / 576 twips（§5）。

阶段结束时，先把结论提炼进 ADR-0007、[公文版式规范.md](../../长期/公文版式规范.md) 或代码注释，再删除本文档。

**调研日期：2026-12-21。** 本文数值来自 OOXML schema / ISO 文本与算术推导。

**2026-12-21 补充**：S1.1 已用 Word 16.0 实测回读，并只读检视了一份真实公文对照件（WPS 产出）。经实测确认或修正的条目在正文与 §13 中标注；其余仍只有算术与 schema 依据。

## 2. 单位

所有 `w:pgSz` / `w:pgMar` 值是 **twips**（二十分之一磅；1 英寸 = 1440 twips；1 毫米 = 56.6929 twips）。

- `w:ST_TwipsMeasure` = "Twentieths of a Point"
- `w:sz` 是 `ST_HpsMeasure` = **半磅**
- `w:pBdr` 的 `w:sz` 是 **1/8 磅**

## 3. 页面设置

| 项 | 毫米 | twips（精确） | 采用 |
|---|---|---|---|
| 页宽 | 210 | 11905.5 | **11906** |
| 页高 | 297 | 16838.6 | **16838** |
| 上边距（天头） | 37 | 2097.6 | **2098** |
| 下边距 | 35 | 1984.3 | **1984** |
| 左边距（订口） | 28 | 1587.4 | **1587** |
| 右边距 | 26 | 1474.0 | **1474** |

版心：11906 − 1587 − 1474 = **8845 twips = 156.02 mm**；16838 − 2098 − 1984 = **12756 twips = 225.01 mm**。与 156×225 mm 误差 0.02 mm（标准对页边距容差 ±1 mm）。

```xml
<w:sectPr>
  <w:pgSz w:w="11906" w:h="16838"/>
  <w:pgMar w:top="2098" w:right="1474" w:bottom="1984" w:left="1587"
           w:header="850" w:footer="1361" w:gutter="0"/>
  <w:cols w:space="425"/>
  <w:docGrid w:type="linesAndChars" w:linePitch="579" w:charSpace="-848"/>
</w:sectPr>
```

**未核实**：真实公文模板里见过 `w:top="2098" w:right="1474" w:bottom="1985" w:left="1588"`（向上取整变体），版心 8844×12755 twips = 156.00×224.99 mm。两套都行，**选定一套并保持版心精确**即可。

## 4. 文档网格（28 字 × 22 行）

> **2026-12-21：本节整体不用**（[ADR-0016](../../长期/ADR/0016-正文不强制每行28字采用自然字宽与固定行距.md)）。不写 `w:docGrid`，每行字数由自然字宽决定。以下内容保留备查。

元素：`w:sectPr` 的 `w:docGrid`。

### 4.1 属性语义

- `w:type` — `ST_DocGrid`：`default`（无网格）、`lines`（仅行网格）、`linesAndChars`（行与字符网格）、`snapToChars`（仅字符网格）。要"指定行和字符网格"用 **`linesAndChars`**
- `w:linePitch` — **twips**，"specifies the number of lines to be allowed on the document grid … in twentieths of a point, and defines the pitch for each line"
- `w:charSpace` — ECMA 原文："This attribute's value shall be specified by **multiplying the difference between the desired character pitch and the character pitch for that character in the font size of the Normal font by 4096**"。ISO 示例：Normal 11 磅、期望 pitch 21 磅 → `w:charSpace="40960"`（= 10 磅 × 4096），即**单位是 1/4096 磅**

### 4.2 推导

```
行：linePitch = 12756 / 22 = 579.8  →  579 twips（29.0 磅）
    22 × 579 = 12738 ≤ 12756  ✓
    22 × 580 = 12760 > 12756  ✗（差 5 twips，避免）

字符：pitch = 156mm / 28 = 5.5714mm = 15.793 磅 = 315.9 twips
     Normal 字体 = 3 号 = 16 磅
     charSpace = 4096 × (15.793 − 16) = 4096 × (−0.207) = −848
```

```xml
<w:docGrid w:type="linesAndChars" w:linePitch="579" w:charSpace="-848"/>
```

### 4.3 关键陷阱

**`charSpace` 锚定在 Normal 样式的字号上，不是 run 的字号。** 必须把 `w:docDefaults` / `Normal` 样式设成 `w:sz w:val="32"`（16 磅），否则网格算错。

### 4.4 `w:snapToGrid` 的两个层级

这是**两个不同的元素**：

- **段落级**（`w:pPr/w:snapToGrid`）：文档网格的**行距**是否加到每一行。如果样式层级里从未设置，段落**默认使用**网格
- **run 级**（`w:rPr/w:snapToGrid`）：文档网格的**字符间距**是否应用于该 run。默认（从未设置）= 对齐网格。拉丁文本占两个网格单位，"placed in the center of those two units"

按 ECMA，段落如果设置 `w:spacing w:lineRule="exact"`，或设置 `w:snapToGrid w:val="0"`，则**覆盖**网格行距。

```xml
<!-- 让拉丁/数字 run 不受字符网格约束 -->
<w:r><w:rPr><w:snapToGrid w:val="0"/></w:rPr><w:t>ABC</w:t></w:r>
```

## 5. 固定行距（28.8 磅）

`w:spacing` 属性：`w:before`、`w:beforeLines`、`w:beforeAutospacing`、`w:after`、`w:afterLines`、`w:afterAutospacing`、`w:line`（`ST_SignedTwipsMeasure`，twips）、`w:lineRule`。

`w:lineRule` 取值：**`auto` / `exact` / `atLeast`**

28.8 磅 × 20 = **576 twips**（ADR-0016）：

```xml
<w:pPr>
  <w:spacing w:line="576" w:lineRule="exact"/>
  <w:ind w:firstLineChars="200"/>
  <w:jc w:val="both"/>
</w:pPr>
```

22 行 × 576 = 12672 twips ≤ 12756 可用高度 → **恰好 22 行**（第 23 行需要 13248）。

`w:lineRule="exact"` 意味着行框恰好 576 twips，与字形高度无关——16 磅仿宋（320 twips em）仍放得下；**22 磅标题必须用 `atLeast`**：2026-12-24 真实字体实测，方正小标宋简体 22 磅的自然行高是 32.9 磅（`atLeast` 下段间步进 32.9 / 32.55 磅），超过 576 twips = 28.8 磅，`exact` 会裁切（S1.1 用回退字体测出的"不裁切"不成立）。含 22 磅标题的页因此是标题 + 21 行正文。

> **2026-12-25 目视复核（口径冲突，处置待裁决）**：Word 16.0 只读打开 `v5`（`exact 576`）/ `v6`（`atLeast 576`）做整窗像素测量，**未观察到字形裁切**——两者字形墨迹高度逐行相同（19.9–20.7 磅），远小于 28.8 磅行框；自然行高 32.9 磅 > 28.8 磅只说明**行距被压紧**。上段"`exact` 会裁切"是**行高推断、缺字形证据**。数据见 [阶段 1 S1.1 探针报告](../验证/阶段1-S1.1-探针报告.md) §9.5 与 [技术债务.md](../../长期/技术债务.md) D-21。**`atLeast` 现行决策未改动**。

### 5.1 `docDefaults` 必须写 `pPrDefault`（实测陷阱）

`w:docDefaults` 的内容模型是 `w:rPrDefault` → `w:pPrDefault`（顺序固定）。只写 `rPrDefault` 时，**Word 套用内置 Normal 默认**：段后 8 磅（`w:after="160"`）、行距 1.08（`w:line="259" w:lineRule="auto"`）。

S1.1 实测：段落 `w:spacing` 只写 `w:line` / `w:lineRule` 时，`w:after` 仍从默认继承 → 每段多 8 磅 → 28.8 磅固定行距下每页只剩 **17 行**（应为 22）。

必须显式写：

```xml
<w:docDefaults>
  <w:rPrDefault><w:rPr>…</w:rPr></w:rPrDefault>
  <w:pPrDefault><w:pPr>
    <w:spacing w:after="0" w:line="240" w:lineRule="auto"/>
  </w:pPr></w:pPrDefault>
</w:docDefaults>
```

实测口径：段落写 `<w:spacing w:line="576" w:lineRule="exact"/>` 而不写 `w:after` 时，Word 报告该段 `SpaceAfter = 8` 磅——未写的属性从默认继承，不会因为同一元素上写了 `w:line` 就清零。

## 6. 奇偶页码

### 6.1 `word/settings.xml`

需要 `<w:evenAndOddHeaders/>`。

ISO 原文："if the val attribute is set to true, then each section shall use an odd page header for all odd numbered pages and an even page header for all even numbered pages (**counting each page in the section starting from one, regardless of the page numbering settings**)"

省略时默认 false，偶数页脚被忽略。

**`CT_Settings` 的子元素顺序敏感。** `w:evenAndOddHeaders` 是 99 个子元素中的**第 48 个**——在 `w:defaultTableStyle`（47）之后、`w:bookFoldRevPrinting`（49）之前。`w:characterSpacingControl` 是 61，`w:compat` 是 81，`w:rsids` 是 83，`w:themeFontLang` 是 87。

```xml
<w:settings xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:zoom w:percent="100"/>
  <w:defaultTabStop w:val="420"/>
  <w:evenAndOddHeaders/>
  <w:characterSpacingControl w:val="compressPunctuation"/>
  <w:compat/>
  <w:themeFontLang w:val="en-US" w:eastAsia="zh-CN"/>
</w:settings>
```

**`w:compat` 与 `compatibilityMode`**：`w:compat`（第 81 位，排在 `w:evenAndOddHeaders` 之后）里放 `w:compatSetting`，三个属性 `w:name` / `w:uri` / `w:val`：

```xml
<w:compat>
  <w:compatSetting w:name="compatibilityMode" w:uri="http://schemas.microsoft.com/office/word" w:val="15"/>
</w:compat>
```

`compatibilityMode` 的 `w:val` 对应 Word 版本（15 = Word 2013 起）。**整个 `w:compat` 缺省时 Word 按旧版兼容行为排版，并在标题栏显示"兼容性模式"**——2026-12-25 实测：只写 `w:evenAndOddHeaders` 的样张在 Word 16.0 打开，标题栏是"s18-sample - 只读 - 兼容性模式"。`w:compat` 里只放 `compatSetting` 时没有子元素顺序风险（`compatSetting*` 是它的最后一组子元素）。

### 6.2 `w:footerReference`

`w:type` ∈ `default`（奇数页）、`even`、`first`。

ISO：开启 `evenAndOddHeaders` 后，`type="default"` 用于"all subsequent **odd** pages"。

关系类型 URI：`http://schemas.openxmlformats.org/officeDocument/2006/relationships/footer`，TargetMode Internal。

```xml
<w:sectPr>
  <w:footerReference w:type="default" r:id="rId7"/>   <!-- 奇数页 → 右 -->
  <w:footerReference w:type="even"    r:id="rId8"/>   <!-- 偶数页 → 左 -->
  <w:footerReference w:type="first"   r:id="rId9"/>   <!-- 仅当同时有 <w:titlePg/> -->
  <w:pgSz .../>
  ...
</w:sectPr>
```

**不要发 `w:titlePg`**，除非首页要不同（国标把第 1 页当奇数页 → 居右）。

### 6.3 `w:pgNumType`

属性 `w:fmt`（`ST_NumberFormat`，如 `decimal`）、`w:start`、`w:chapStyle`、`w:chapSep`。

- **连续编页：完全省略 `w:pgNumType`**（或发出但不带 `w:start`）
- **重新编页**：`<w:pgNumType w:fmt="decimal" w:start="1"/>`

**未核实**：`w:start` 的 SDK 属性页没有 ISO 备注，无法引用 ECMA 关于"省略即继续"的原句；这是 Word 文档化的行为。

**S1.11 实测（2026-12-25，Word 16.0）**：两种编页都按预期生效——

- **省略 `w:pgNumType`（连续编页）**：5 页样张页脚依次是 `— 1 —`（居右）、`— 2 —`（居左）、`— 3 —`（居右）、`— 4 —`（居左）、`— 5 —`（居右）；附件节从新页开始但页码连续。
- **每节写 `<w:pgNumType w:start="1"/>`（重编页）**：Word 报告两节都是 `RestartNumberingAtSection = True`、`StartingNumber = 1`；附件节首页的页脚显示 `— 1 —`（居右），正文节页码不受影响。
- **奇偶页脚按节内页序**：`w:evenAndOddHeaders` 开启后，附件节重编后的第 1 页用奇数页页脚（居右）——与 ISO 那句"counting each page in the section starting from one, regardless of the page numbering settings"一致。

证据：`out/s111/multipage-restart.docx` 与 `out/s111/restart-p5-full.png`（截图同时可见前三页页脚、落款页与附件页）。

### 6.4 页脚几何

国标通行说法：页码在版心下边缘之下 7 毫米；单页码居右空一字，双页码居左空一字；4 号半角宋体 = 14 磅 → `w:sz w:val="28"`。

**S1.1 实测（Word 16.0）**：Word 把页脚文字的**底边**放在距页底 `w:footer` 处，页脚行高约 6.4 毫米（14 磅宋体单倍行距）。因此

- 页码行顶距页底 = `w:footer` + 行高
- 页码行顶距版心下边缘 = 下边距 − `w:footer` − 行高

代入本项目取值（下边距 35 毫米、`w:footer` 24 毫米 = 1361 twips）：页码行顶在版心下边缘之下 **4.6 毫米**。要落在 7 毫米，`w:footer` 需 21.6 毫米（1224 twips）。

原推导（`w:footer ≈ 1247`）已被实测关系取代，不再使用。

```xml
<!-- word/footer1.xml：奇数页 -->
<w:p>
  <w:pPr>
    <w:spacing w:line="240" w:lineRule="auto"/>
    <w:ind w:rightChars="100"/>
    <w:jc w:val="right"/>
  </w:pPr>
  <w:r><w:rPr><w:rFonts w:ascii="宋体" w:hAnsi="宋体" w:eastAsia="宋体"/><w:sz w:val="28"/><w:szCs w:val="28"/></w:rPr><w:t>—</w:t></w:r>
  <!-- PAGE 域，见第 8 节 -->
</w:p>
```

偶数页页脚相同，把 `w:ind w:rightChars="100"` 换成 `w:ind w:leftChars="100"`、`w:jc` 换成 `left`。

**已核实**（S1.1）：`w:rightChars="100"` 在 Word 里报告为 16 磅 = **文档默认字号（16 磅）的一个字宽**，不按 run 字号解析（页脚 run 是 14 磅）。单位是 1/100 字符，确认。

## 7. 分节

**ISO 原文确认**：

> "For any other section the properties are stored as a child element of the paragraph element corresponding to the **last paragraph in the given section**… For the final section, this information is stored as the **last child element of the body element**."

```xml
<w:body>
  <!-- 正文节 -->
  <w:p>…正文…</w:p>
  <w:p>
    <w:pPr>
      <w:sectPr>                      <!-- 分节符：前一个节的属性 -->
        <w:footerReference w:type="default" r:id="rId7"/>
        <w:footerReference w:type="even"    r:id="rId8"/>
        <w:type w:val="nextPage"/>
        <w:pgSz w:w="11906" w:h="16838"/>
        <w:pgMar w:top="2098" w:right="1474" w:bottom="1984" w:left="1587"
                 w:header="850" w:footer="1361" w:gutter="0"/>
        <w:cols w:space="425"/>
        <w:docGrid w:type="linesAndChars" w:linePitch="579" w:charSpace="-848"/>
      </w:sectPr>
    </w:pPr>
  </w:p>

  <!-- 附件节 -->
  <w:p>…附件内容…</w:p>

  <w:sectPr>                          <!-- 最后一节：body 的直接子元素，必须是最后一个 -->
    <w:footerReference w:type="default" r:id="rId7"/>
    <w:footerReference w:type="even"    r:id="rId8"/>
    <w:type w:val="nextPage"/>
    <w:pgSz …/><w:pgMar …/><w:cols …/><w:docGrid …/>
  </w:sectPr>
</w:body>
```

### 7.1 规则

- 携带 `w:sectPr` 的段落**属于它所终结的那个节**，不是下一节的一部分
- 要让附件从新页开始：把分节符放在正文末尾的（空）段落上，和/或给**下一节**的 `sectPr` 设 `<w:type w:val="nextPage"/>`。`ST_SectionMark` 取值：`nextPage`、`nextColumn`、`continuous`、`evenPage`、`oddPage`
- `w:pPr` 里的 `w:sectPr` 必须在 `w:rPr` **之后**、`w:pPrChange` **之前**
- **每节的 `sectPr` 必须完整**——页面尺寸、页边距、网格**不继承**自上一节；页眉页脚在省略 `footerReference` 时**才继承**（这条在 ISO 原文里明确）
- 省略 `w:pgNumType` 则页码跨节连续

## 8. 元素顺序（Word 严格）

### 8.1 `w:document`（`CT_Document`）

`w:background?` 然后 `w:body?`（无属性）

### 8.2 `w:body`（`CT_Body`）

任意数量的块级元素（`w:p`、`w:tbl`、`w:sdt`、`w:customXml`、`w:altChunk`、书签/权限/校对标记、`w:ins`/`w:del`、`m:oMath`），顺序任意，然后 **`w:sectPr?` 作为最后一个子元素**（最多 1 个）

### 8.3 `w:p`（`CT_P`）

`w:pPr?` **在最前**，然后 0..* 个段落内容（`w:r`、`w:fldSimple`、`w:hyperlink`、`w:bookmarkStart/End`、`w:proofErr`、`w:ins`、`w:del`、`w:sdt`、`m:oMath`、…）

### 8.4 `w:r`（`CT_R`）

`w:rPr?` **在最前**，然后 0..* 个 run 内容：`w:br`、`w:t`、`w:delText`、`w:instrText`、`w:fldChar`、`w:tab`、`w:sym`、`w:cr`、`w:drawing`、`w:pict`、`w:object`、`w:ruby`、`w:footnoteReference`、`w:lastRenderedPageBreak`、…

### 8.5 `w:pPr`（`CT_PPr`）— 顺序强制

```
pStyle, keepNext, keepLines, pageBreakBefore, framePr, widowControl, numPr,
suppressLineNumbers, pBdr, shd, tabs, suppressAutoHyphens, kinsoku, wordWrap,
overflowPunct, topLinePunct, autoSpaceDE, autoSpaceDN, bidi, adjustRightInd,
snapToGrid, spacing, ind, contextualSpacing, mirrorIndents, suppressOverlap,
jc, textDirection, textAlignment, textboxTightWrap, outlineLvl, divId, cnfStyle,
rPr, sectPr, pPrChange
```

全部 0..1，**顺序强制**。

### 8.6 `w:rPr`（`CT_RPr`）— 顺序强制

```
rStyle, rFonts, b, bCs, i, iCs, caps, smallCaps, strike, dstrike, outline, shadow,
emboss, imprint, noProof, snapToGrid, vanish, webHidden, color, spacing, w, kern,
position, sz, szCs, highlight, u, effect, bdr, shd, fitText, vertAlign, rtl, cs,
em, lang, eastAsianLayout, specVanish, oMath, rPrChange
```

`w:pPr` 里的 `w:rPr`（`CT_ParaRPr`）是同一份列表，前面加 `w:ins?`、`w:del?`、`w:moveFrom?`、`w:moveTo?`，后面加 `w:rPrChange?`。

### 8.7 `w:sectPr`（`CT_SectPr`）

```
(headerReference | footerReference)*     <!-- choice，最多 6 个，可任意交错 -->
footnotePr, endnotePr, type, pgSz, pgMar, paperSrc, pgBorders, lnNumType,
pgNumType, cols, formProt, vAlign, noEndnote, titlePg, textDirection, bidi,
rtlGutter, docGrid, printerSettings, sectPrChange
```

属性（全部可选）：`w:rsidR`、`w:rsidRPr`、`w:rsidDel`、`w:rsidSect`。

### 8.8 其他

- `w:pBdr` → `top, left, bottom, right, between, bar`
- `w:jc` 取值（ECMA-376 第一版）：`left, center, right, both, distribute, mediumKashida, numTab, highKashida, lowKashida, thaiDistribute`。**`start`/`end` 不在第一版枚举里**

## 9. 字体与字号

`w:rFonts` 属性：`w:ascii`、`w:hAnsi`、`w:eastAsia`、`w:cs`（全部 `ST_String`），加 `w:hint`（`default` / `eastAsia` / `cs`）。

`w:sz` 是**半磅**：3 号（16 磅）→ `w:val="32"`；2 号（22 磅）→ `44`；4 号（14 磅）→ `28`。

```xml
<!-- 正文 3 号仿宋 -->
<w:r>
  <w:rPr>
    <w:rFonts w:ascii="仿宋" w:hAnsi="仿宋" w:eastAsia="仿宋" w:cs="仿宋" w:hint="eastAsia"/>
    <w:sz w:val="32"/>
    <w:szCs w:val="32"/>
  </w:rPr>
  <w:t>各地区、各部门要认真贯彻执行。</w:t>
</w:r>
```

**建议**在 `styles.xml` 的 `w:docDefaults` 里设 `<w:lang w:val="en-US" w:eastAsia="zh-CN" w:bidi="ar-SA"/>`，`Normal` 样式设 `w:sz w:val="32"`（**网格计算需要**，见 4.3）。

**注意**：把 `w:ascii` / `w:hAnsi` 也设成中文字体名，可以防止中文 run 里的拉丁字母和数字回退到 Times New Roman。

## 10. PAGE 域

复杂域：`begin` → `instrText` → `separate` → 结果 → `end`。

`w:fldCharType` 取值是 **`begin` / `separate` / `end`**（ISO 散文里有一处写"start"，但枚举值是 `begin`）。

**未闭合的域会被完全忽略，所以必须闭合。**

```xml
<w:p>
  <w:pPr><w:ind w:rightChars="100"/><w:jc w:val="right"/></w:pPr>

  <w:r><w:rPr><w:rFonts w:ascii="宋体" w:hAnsi="宋体" w:eastAsia="宋体"/><w:sz w:val="28"/></w:rPr>
    <w:t>—</w:t></w:r>

  <w:r><w:rPr><w:rFonts w:ascii="宋体" w:hAnsi="宋体" w:eastAsia="宋体"/><w:sz w:val="28"/></w:rPr>
    <w:fldChar w:fldCharType="begin"/></w:r>
  <w:r><w:rPr><w:rFonts w:ascii="宋体" w:hAnsi="宋体" w:eastAsia="宋体"/><w:sz w:val="28"/></w:rPr>
    <w:instrText xml:space="preserve"> PAGE </w:instrText></w:r>
  <w:r><w:rPr><w:rFonts w:ascii="宋体" w:hAnsi="宋体" w:eastAsia="宋体"/><w:sz w:val="28"/></w:rPr>
    <w:fldChar w:fldCharType="separate"/></w:r>
  <w:r><w:rPr><w:rFonts w:ascii="宋体" w:hAnsi="宋体" w:eastAsia="宋体"/><w:sz w:val="28"/></w:rPr>
    <w:t>1</w:t></w:r>                              <!-- 缓存结果，Word 会重算 -->
  <w:r><w:rPr><w:rFonts w:ascii="宋体" w:hAnsi="宋体" w:eastAsia="宋体"/><w:sz w:val="28"/></w:rPr>
    <w:fldChar w:fldCharType="end"/></w:r>

  <w:r><w:rPr><w:rFonts w:ascii="宋体" w:hAnsi="宋体" w:eastAsia="宋体"/><w:sz w:val="28"/></w:rPr>
    <w:t>—</w:t></w:r>
</w:p>
```

`w:instrText` 需要 `xml:space="preserve"` 以保留前后空格；`w:t` 如果有前后空格也需要。

数字两侧的"一字线"通常是宋体里的字面 `—`（U+2014）；也可以用全角 `－`（U+FF0D），或用带下边框的空 run。

## 11. 版记

**OOXML 没有"版记"元素**，它是普通段落（或表格）加上横跨版心宽度的分隔线。

用段落边框的稳妥做法：

```xml
<w:p>
  <w:pPr>
    <w:pBdr>
      <w:top w:val="single" w:sz="6" w:space="1" w:color="000000"/>
    </w:pBdr>
    <w:spacing w:line="312" w:lineRule="exact"/>
    <w:ind w:firstLineChars="200"/>
    <w:rPr><w:rFonts w:ascii="宋体" w:hAnsi="宋体" w:eastAsia="宋体"/><w:sz w:val="28"/></w:rPr>
  </w:pPr>
  <w:r><w:rPr><w:rFonts w:ascii="宋体" w:hAnsi="宋体" w:eastAsia="宋体"/><w:sz w:val="28"/></w:rPr>
    <w:t>抄送：各省、自治区、直辖市人民政府，国务院各部委、各直属机构。</w:t></w:r>
</w:p>

<w:p>
  <w:pPr>
    <w:pBdr>
      <w:top w:val="single" w:sz="6" w:space="1" w:color="000000"/>
      <w:bottom w:val="single" w:sz="6" w:space="1" w:color="000000"/>
    </w:pBdr>
    <w:tabs><w:tab w:val="right" w:pos="8845"/></w:tabs>
    <w:spacing w:line="312" w:lineRule="exact"/>
    <w:ind w:firstLineChars="100" w:rightChars="100"/>
    <w:rPr><w:rFonts w:ascii="宋体" w:hAnsi="宋体" w:eastAsia="宋体"/><w:sz w:val="28"/></w:rPr>
  </w:pPr>
  <w:r><w:rPr><w:rFonts w:ascii="宋体" w:hAnsi="宋体" w:eastAsia="宋体"/><w:sz w:val="28"/></w:rPr>
    <w:t>××省人民政府办公厅</w:t></w:r>
  <w:r><w:rPr><w:rFonts w:ascii="宋体" w:hAnsi="宋体" w:eastAsia="宋体"/><w:sz w:val="28"/></w:rPr>
    <w:tab/><w:t>2012年4月16日印发</w:t></w:r>
</w:p>
```

## 11.5 正文列表、行内格式、换行与超链接（C-75，S1.8 落点）

- **单层列表**：不引入 `word/numbering.xml`（最小依赖与最小包结构）。按正文段落（三号仿宋、固定行距、`firstLineChars="200"`）输出，无序列表首 run 前加 `"● "`（U+25CF 实心圆点，属 GB2312；实测 `simfang`/`simkai`/`simhei` 与真实字体 `仿宋_GB2312`/`楷体_GB2312`/`国标*`/`方正*_GBK` **均无 U+2022**，全部覆盖 U+25CF），有序列表首 run 前加 `"{i}. "`。
- **行内加粗 / 斜体**：在 `w:rPr` 内严格按 `CT_RPr` 顺序：`w:rFonts` → `w:b` → `w:bCs` → `w:i` → `w:iCs` → `w:sz` → `w:szCs`。
- **段内换行**：`Run.text` 按 `\n` 切分，中间插 `<w:br/>`（同一 `<w:r>` 内交替 `<w:t>` 与 `<w:br/>`）。
- **外部超链接**：在 `word/_rels/document.xml.rels` 追加：
  ```xml
  <Relationship Id="rIdN" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/hyperlink" Target="https://..." TargetMode="External"/>
  ```
  正文段落内用 `<w:hyperlink r:id="rIdN"><w:r>...</w:r></w:hyperlink>`，内部 `<w:r>` 沿用正文样式，不加蓝字下划线。
- **附件节标题（两段）**：首段 `附件N` 用 `styles.heading1`（三号黑体左对齐），次段标题文字用 `styles.title`（二号小标宋居中）。
- **落款与正文间距**：正文最后一个块之后插两个空正文段落（占 2 × 行距），再输出署名段落与成文日期段落（三号仿宋右对齐、无首行缩进）。

## 12. 打包

每个页脚需要在 `word/_rels/document.xml.rels` 里有条目：

```xml
<Relationship Id="rId7"
  Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/footer"
  Target="footer1.xml"/>
```

并在 `[Content_Types].xml` 里有 Override：

```xml
<Override PartName="/word/footer1.xml"
  ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.footer+xml"/>
```

## 13. 未能核实的项

调研时明确标注为未核实，**实现时必须实测**：

| # | 内容 |
|---|---|
| 1 | **GB/T 9704-2012 条文**。标准确认存在且现行（国标全文公开系统可查到），但全文在 JS 渲染的查看器后面，搜索引擎与百科全部被挡。**本文所有国标数值（页边距、156×225、28×22、3 号=16 磅、28.9 磅、4 号半角宋体页码、7 毫米偏移、单页码居右双页码居左、版记内容）来自委托方提供的说明与通行实践，不是抓取到的权威来源** |
| 2 | ~~**Word 自己的 twip 取整**~~ **已解决**（S1.1）：对照件用下 1985 / 左 1588（向上取整），我们用 1984 / 1587（四舍五入），差 1 twip，未采纳；`linePitch` 已因 ADR-0016 不再使用 |
| 3 | **`w:header` / `w:footer` 的度量语义**——**已解决**（S1.1）：写入 850 / 1361 后 Word 回读 `HeaderDistance` / `FooterDistance` 正好是 42.5 / 68.05 磅；页脚文字底边在距页底 `w:footer` 处，行高约 6.4 毫米（见 §6.4）。7 毫米页码位置不再是推算：实测页脚距 24 毫米时页码行顶在版心下边缘之下 4.6 毫米 |
| 4 | **`w:pgNumType w:start` 的延续语义**——SDK 页面没有 ISO 备注；"省略即继续"是 Word 文档化的行为，不是引用的条文。**已实测**（S1.11，2026-12-25）：省略时页码连续、每节写 `w:start="1"` 时附件节从 1 重编且奇偶页脚按节内页序，见 §6.3 |
| 5 | ~~**`w:leftChars` / `w:rightChars` / `w:firstLineChars` 的单位**~~ **已解决**（S1.1）：`w:rightChars="100"` 在 Word 里报告为 16 磅 = **文档默认字号（16 磅）的一个字宽**，不是 run 字号（页脚 run 为 14 磅）。1/100 字符的单位确认 |
| 6 | ~~**`linePitch=579` + `charSpace=-848` 是否真让 Word 显示每页 22 行、每行 28 字**~~ **不再适用**（ADR-0016：字符网格不写） |
| 7 | ~~**负 `charSpace` 的接受度**~~ **不再适用**（ADR-0016：字符网格不写） |
