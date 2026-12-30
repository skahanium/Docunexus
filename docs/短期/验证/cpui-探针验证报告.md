# cpui 探针验证报告

> 类型：短期
> 状态：生效
> 创建：2026-12-21
> 最后更新：2026-12-30
> **服务阶段**：界面框架选型（**未结束**）
> 关联：[ADR-0010](../../长期/ADR/0010-界面框架选cpui.md)、[需求与约束总册.md](../../长期/需求与约束总册.md) O-01 O-02

> **2026-12-21 提示**：预览与 PDF 砍掉（[ADR-0017](../../长期/ADR/0017-只输出docx砍掉预览与PDF.md)）后，本报告里为"预览后端逐字形绘制"准备的结论**不再适用**：§3.3 逐字绝对定位、§3.7 线条、§3.8 图片、§3.9 滚动、§3.11 离屏渲染。仍然有效的是服务于编辑器与设置页的部分：§3.2 字体按路径加载、§3.4 中文渲染、§3.5 字号量化、§3.10 缺字与回退、§3.12 IME。

## 1. 本文档的寿命

**服务阶段未结束，结束后本文档即删除。** 阶段关闭的条件是以下三项全部完成：

- O-01 cpui 供应链审查（`DEEIX-AI` 组织背景与维护持续性）——**已完成**（2026-12-23）
- 备选框架对比（egui / iced / ratatui）——**已按"书面接受风险 + 复核触发条件"收口**（2026-12-25，见 [ADR-0010](../../长期/ADR/0010-界面框架选cpui.md) §风险书面接受与复核触发条件），不做原型实测
- 阶段 4 窗口联调用 `cpui-probe --gate-text-input-window` 完成一次真实 `TextInput` 中文 IME 复测——**探针侧已完成（2026-12-30，S4.1；本项原写“人工复测”，本轮由 AI 用 Win32 `SendInput` 真实扫描码注入按键并截屏逐张目视核对，非人手操作；为严谨起见不据此直接删本文档，留待 S4.3 接入编辑区后用 `dnx-app` 做一次人工目视确认再删）**：真实窗口 + 必应输入法（BingIME）+ Win32 `SendInput` 真实按键注入 + 截屏核对，字能上屏 / 候选框跟随光标 / 组合拼音不丢 / Shift 切换中英文 / Ctrl+Space 不被吞 / 上屏后 Ctrl+Z 撤回均 PASS，结论已记入 [ADR-0010](../../长期/ADR/0010-界面框架选cpui.md)「真实窗口中文 IME 复测」；S4.3 接入编辑区后用 `dnx-app` 本身复测一遍

阶段结束时，先把结论提炼进 ADR-0010 或相关长期文档，再删除本文档。

## 2. 探针

**位置**：`spikes/cpui-probe/`

**运行**：
```bash
cargo run --quiet              # 离屏渲染 + 导出 PNG + 打制度量（不弹窗）
cargo run --quiet -- window    # 打开窗口：滚动翻页 + 中文输入法
```

**结构**：单文件 `src/main.rs`。先由我们自己的网格排版算出每个字的位置（`Placed`），再交给 cpui 照着画（`replay`）。验证的核心就是"能不能这样做"。

**依赖**：`cpui 0.4.2`、`cpui-render 0.4.2`（后者只为 PNG 编码与 `FontSystem`）

**环境**：rustc 1.94.1 stable MSVC，Windows

## 3. 验证结果

### 3.1 编译

| 项 | 结果 |
|---|---|
| debug 构建 | 31 秒 |
| release 构建 | 38 秒 |
| 二进制体积 | 5.17 MB |
| 正常依赖数 | 108（`Cargo.lock` 锁定 311 个包） |
| 网络相关依赖 | **无** |
| C/C++ 编译步骤 | **无** |

关键依赖（纯 Rust）：`read-fonts` / `skrifa`（字体解析）、`harfrust`（HarfBuzz 的 Rust 实现，整形）、`softbuffer`（CPU 呈现）、`winit`、`accesskit`。

### 3.2 字体按文件路径加载

`FontSpec::Path` 加载 `C:\Windows\Fonts\` 下四个字体：

| 字体 | 结果 |
|---|---|
| simfang.ttf（仿宋） | 加载成功 |
| simhei.ttf（黑体） | 加载成功 |
| simkai.ttf（楷体） | 加载成功 |
| simsun.ttc（宋体，TrueType Collection） | 加载成功 |

五种字体（含 `FontKind::Ui` 系统默认）渲染同一字符串，墨迹哈希互不相同，确认**没有回退**。

`FontSet.cjk_language` 可设 `zh-CN`，避免汉字落到日文字形。

### 3.3 逐字绝对定位（核心项）

**通过。**

`Painter::text(font, at, text, color)` 的 `at` 是**文本行左上角（top-left）**，不是基线——坐标为画布本地逻辑像素。`Frame::text` 的坐标才是基线。

探针按「行顶 = 格顶 + (格高 − (ascent + descent)) / 2」计算位置后交给 `Painter::text`。（2026-12-21 更正：此前误记为基线原点，已修正探针与文档。）

scale=2.0（1680×2376 物理像素）下：

| 测试 | 期望 | 实测 | 结论 |
|---|---|---|---|
| 满行 28 格，每格有字且不越界 | 0 空格 0 越界 | 0 空格 0 越界 | 通过 |
| 横向前后两字相隔 10 格 | 445.714 px | 445.000 px | 误差 −0.714px，在整数像素量化范围内 |
| 纵向两字相隔 8 行 | 654.545 px | 654.000 px | 误差 −0.545px，同上 |
| 横向测试中的纵向漂移 | 0 | **0.000 px** | 无累积漂移 |
| 纵向测试中的横向漂移 | 0 | **0.000 px** | 无累积漂移 |

误差来源于墨迹包围盒按整数像素量化，不是定位误差。**无累积漂移是这一项的关键结论。**

### 3.4 中文渲染

全角标点（，。、；：“”‘’（）《》——……·【】）、数字西文混排（`2026年12月21日，GB/T 9704-2012`）均正常。

### 3.5 度量与字号量化

**cpui 把字号量化到 1/4 逻辑像素**（`quantize` 函数，四分之一像素取整）。

在 1mm = 4 逻辑像素的映射下，3 号字 16 磅 = 22.5778 像素，被量化成 22.5，误差 0.35%。

**这是 ADR-0008 选用 72 DPI 的直接原因**：72 DPI 下所有公文字号都是 1/4 像素的整数倍，量化误差归零。

西文数字 advance = 11.25 = 半个汉字宽度。

### 3.6 字体度量的异常

**四个 CJK 字体的 ascent / descent 完全相同**：19.403 / 3.175。

这说明 cpui 对 CJK 用归一化 em 盒度量，不是各字体的真实度量。**垂直定位不能依赖它**，需要用实测墨迹或自行从字体文件读取。

> **2026-12-22 已结（S1.2）**："自行从字体文件读取"这半边做了。`dnx-font` 用 `skrifa` 读到的 16 磅度量是 simfang → units_per_em 256、ascent 13.75、descent **−2.25**、leading 2.25，与 cpui 那套 19.403 / 3.175 完全不是一回事，**证实了本节的判定**。回归测试 `metrics_are_the_fonts_own_not_cpui_normalised` 锁着这一条。
>
> 顺带记一条 skrifa 的约定：`Metrics.descent` 是**负值**（基线到对齐盒底部的距离，盒底在基线之下），ascent 与 |descent| 之和等于 1 em。

### 3.7 线条

版心参考线、网格线、版记分隔线的线宽与位置精确可控（`Painter::line(from, to, width, color)`）。

### 3.8 图片

**`Painter` 没有图片绘制方法。** 图片必须走 `custom_area` + `App::paint` + `Frame::pixels_scaled(rect, w, h, rgba, clip)`。

实测：4×2 纯红块放大到 200×100，落在 (100,100)-(299,199)，**与期望完全一致**。

### 3.9 滚动

10 页放进 `ui.scroll()` 容器（内容高 11880 逻辑像素，视口 1188）：

- 初始偏移 0.0
- `scroll_to_end` 后偏移 10692.0（= 10×1188 − 1188）
- 画面墨迹哈希随滚动改变

### 3.10 缺字与回退（重要发现）

**cpui 的字体回退链不覆盖 CJK 扩展 B 区。**

| 字体栈 | `𠀀` U+20000 | `𠀁` U+20001 | `龘` U+9F98 | `齉` U+9F49 |
|---|---|---|---|---|
| 仿宋单字体 | **无** | **无** | 有 | 有 |
| 仿宋 + simsunb.ttf | 有 | 有 | 有 | 有 |
| simsunb.ttf 单字体 | 有 | 有 | 有 | 有 |
| 黑体单字体 | **无** | **无** | 有 | 有 |
| 空栈（仅系统回退） | **无** | **无** | 有 | 有 |

系统装了 SimSun-ExtB（`simsunb.ttf`）、MingLiU-ExtB、PMingLiU-ExtB 等覆盖扩展 B 的字体，**cpui 自己也能枚举到它们**（`installed_fonts()` 返回 `SimSun-ExtB`），但只有显式写进字体栈才生效。

BMP 内的生僻字（龘、齉）能正常回退，超 BMP 的不行。

**豆腐块不报错，文档看起来是正常的**——这是本项验证最重要的发现，直接导致约束 C-19 / C-20 / C-21。

**检测方法**：`OutlineFonts::glyph(font, c) -> Option<OutlineGlyph>`，返回 `None` 表示无字体可提供该字形。注意不能用"有没有墨迹"判断——豆腐块本身也是深色像素。

### 3.11 离屏渲染

`Offscreen::with_fonts(w, h, scale, &fonts)` + `Context::new(Theme)` + `ctx.frame(&mut target, &mut app)` + `target.snapshot()`。

- 像素格式 `0xAARRGGBB`（alpha 在最高字节）
- PNG 编码用 `cpui_render::png::encode(width, height, rgba)`
- **画布第一帧尺寸为 0**，需要跑多帧才稳定

### 3.12 真实 TextInput 生存门禁与 O-01 供应链实测（2026-12-23 新增）

为解决"原探针仅测预览与画布 IME、未测真实 `TextInput`"的缺口，`spikes/cpui-probe` 新增 `--gate-text-input`（离屏自动化门禁）与 `--gate-text-input-window`（窗口人工 IME 复测），同时将 `Cargo.toml` 锁死为 `=0.4.2`。

| 门禁项 | 实测结果（release） | 判定 |
|---|---|---|
| `Element::highlight` 背景色带（C-45） | 有/无高亮墨迹哈希不同（`dfaff82422831914` vs `efc5f0f6a5a4e049`） | **PASS** |
| 聚焦态快捷键拦截（`Ctrl+B`/`Ctrl+S`/`Ctrl+F`） | `ui.shortcut_pressed` 全部触发，不与编辑键冲突 | **PASS** |
| `ui.replace_text` + 外部保存后 `Ctrl+Z`/`Ctrl+Y`（C-49 / R-06） | 撤销回到初值、重做恢复；并反证直接改写 `String` 确会触发 `History::sync` 清空撤销栈 | **PASS** |
| 30 页（22,521 汉字）`ui.select_text` 跳至文末（C-46） | 耗时 **0.4 ms**，光标自动滚入视野（`caret_y = 602.5`） | **PASS** |
| 30 页大文档连续中文输入 CPU 帧耗时与峰值内存 | 首载 3 帧 **4.4 ms**，平均 **0.6 ms**，P95 **1.1 ms**（目标 ≤30 ms）；峰值工作集 **8.41 MB**（目标 ≤200 MB） | **PASS** |
| O-01 Windows 激活依赖与 `build.rs` 审计 | 87 个激活包，零网络库、零 C/C++ 工具链；8 个 `build.rs` 仅测 `rustc --version` 或输出 `cargo:rustc-cfg` | **PASS** |
| O-01 `cargo vendor` 离线 release 构建 | 隔离目录 `cargo vendor` + `cargo build --offline --release` 一次通过 | **PASS** |

### 3.13 未验证与人工复测

| 项 | 状态 |
|---|---|
| IME（中文输入法上屏） | **已实测通过（2026-12-21 画布窗口；2026-12-30 真实 `TextInput` 窗口）**：画布窗口模式可上屏、候选框位置正常；S4.1 用 `--gate-text-input-window` 在真实 `TextInput` 窗口复测五项全部 PASS（详见 [ADR-0010](../../长期/ADR/0010-界面框架选cpui.md)「真实窗口中文 IME 复测」）；S4.3 接入后用 `dnx-app` 自己再测一遍；升级 cpui 后须重测 |
| 离屏与屏幕渲染一致性 | 未实测。架构上同一 `Renderer`，应一致 |

## 4. 样张

`spikes/cpui-probe/fixtures/`：

| 文件 | 内容 |
|---|---|
| `sample.png` | 公文样张：标题、主送、正文、标点测试、数字西文混排、生僻字、四号宋体对照 |
| `measure.png` | 定位测试：28 格满行、横向前后 10 格、纵向前后 8 行 |
| `fonts.png` | 四个自定义字体 + 系统默认对照 |
| `fallback.png` | 生僻字回退测试：五种字体栈下的 `𠀀𠀁龘齉` |
| `image.png` | 图片定位测试 |

## 5. 结论

**cpui 能满足需求。** 预览与 PDF 砍掉后（ADR-0017），核心项"逐字绝对定位"不再是需求；剩下要处理的是编辑器与设置页用得上的两条：

1. 字号量化到 1/4 像素 → 界面文字按 cpui 的量化台阶选字号（公文字号的零误差动机随预览一起消失，ADR-0008 已注明）
2. 超 BMP 生僻字静默豆腐块 → 字体栈显式追加 Ext-B 字体 + 缺字检测（C-19 ~ C-21）；编辑器里也要能显示

~~3. `Painter` 无图片接口 → 走 `custom_area` + `Frame::pixels_scaled`（C-48）~~ **不再适用**（C-48 已取消）

## 6. 复现

```bash
cd spikes/cpui-probe
cargo run --quiet
```

依赖版本已锁定在 `Cargo.lock`。cpui 版本移动快（0.4.0 → 0.4.2 几天内），**升级前必须重跑本验证**。
