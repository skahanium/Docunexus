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
| `w:pgMar` | 上 2098 / 右 1474 / 下 1984 / 左 1587 / 页眉 850 / 页脚 1361 / 装订线 0 twips（七个属性都是 schema 必填） |
| 版心 | 8845 × 12756 twips = 156.02 × 225.01 mm |
| 固定行距 | `w:spacing w:line="576" w:lineRule="exact"`（28.8 磅） |
| 字号 | `w:sz` 单位是半磅：16pt → `w:val="32"` |
| 奇偶页码 | `settings.xml` 的 `w:evenAndOddHeaders`（`CT_Settings` 第 48 个子元素，顺序敏感）+ 每节两个 `w:footerReference`（`default`=奇数页、`even`=偶数页） |
| 连续编页 | 省略 `w:pgNumType`；重新编页用 `w:pgNumType w:start="1"` |
| 分节 | `w:sectPr` 放在该节**最后一个段落**的 `w:pPr` 里；最后一节的 `w:sectPr` 是 `w:body` 的最后一个子元素；每节 `sectPr` 必须完整（页面设置不继承，页眉页脚才继承） |
| 页码域 | 复杂域：`begin` → `instrText(" PAGE ")` → `separate` → 缓存结果 → `end`，**必须闭合**；`w:instrText` 需要 `xml:space="preserve"` |
| `w:docGrid`（**不写**，[ADR-0016](0016-正文不强制每行28字采用自然字宽与固定行距.md)） | 字符网格整体不需要；每行字数由自然字宽决定 |

**S1.1 实测确认（2026-12-21，Word 16.0）**：

| 项 | 结论 |
|---|---|
| 每页行数 | 固定行距 576 + 现行页边距 → **22 行/页**（66 段不折行 → 3 页）；不设固定行距时 30 行/页 |
| 每行字数 | **27 字**（26、27 不折行，28、29 折行） |
| 22 磅标题 | `exact` 与 `atLeast` 段间步进同为 28.8 磅 → **不裁切**，标题与正文统一用 `exact` |
| `docDefaults` | **必须同时写 `rPrDefault` 与 `pPrDefault`**。只写 `rPrDefault` 时 Word 套用内置 Normal 默认（段后 8 磅、行距 1.08），实测把 22 行/页压到 17 行/页。`pPrDefault` 写 `<w:spacing w:after="0" w:line="240" w:lineRule="auto"/>` |
| 结构部件 | `[Content_Types].xml` 与两个 `.rels` 的**元素之间不得有任何字符**。用原始字符串 `r#"…"#` 拼多行 XML 会把 `\` 与换行原样写进去，Word 报"文件可能已经损坏"。良构性检查抓不到——多余文本仍是良构 XML |
| 奇偶页码 | 奇数页右对齐 + 右缩进、偶数页左对齐 + 左缩进，各含 1 个 PAGE 域 |
| 字符单位缩进 | `w:rightChars="100"` 在 Word 里是 **16 磅**（文档默认字号的一个字宽），不按 run 字号（页脚 run 是 14 磅） |
| 页边距对照件 | 真实公文用下 1985 / 左 1588（向上取整），我们用 1984 / 1587（四舍五入），差 1 twip，**未采纳** |
| 页脚距 | 24 毫米 = 1361 twips（用户口径）；对照件用 1417（25 毫米）。实测 Word 把页脚文字的**底边**放在距页底 24 毫米处，行高约 6.4 毫米（14 磅宋体），页码行顶落在版心下边缘之下 **4.6 毫米**；要落在 7 毫米需页脚距 21.6 毫米 |
| 页眉距 / 装订线 | 不使用页眉，页眉距取 15 毫米（850 twips）占位；装订线 0。三者都从 `Spec` 的 `PageGeom` 取，`dnx-docx` 不写死 |

2026-12-21 修订：版头版记不再生成（ADR-0014）；字符网格不再写、行距 28.9 → 28.8 磅（ADR-0016）。
2026-12-21 修订：S1.1 实测结果并入（见上表）；`docDefaults` 补 `pPrDefault`；结构部件禁止元素间字符。
2026-12-21 修订：页脚距定为 24 毫米（用户口径）、页眉距取 15 毫米占位、装订线 0，三者从 `Spec` 的 `PageGeom` 取，`PageSetup::from_spec` 不再写死数值。
