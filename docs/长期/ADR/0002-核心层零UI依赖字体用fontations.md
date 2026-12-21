# ADR-0002 核心层零 UI 依赖，字体能力用 fontations

> 类型：长期
> 状态：已采纳
> 创建：2026-12-21
> 最后更新：2026-12-21
> 关联：[需求与约束总册.md](../需求与约束总册.md) C-50 C-53、[ADR-0017](0017-只输出docx砍掉预览与PDF.md)

> **2026-12-21**：决策本身仍成立——核心层的字体能力（加载、度量、字形覆盖、family name）继续用 `skrifa`，不依赖界面。但"预览与核心用两套度量，需要保证一致"这一后果已随预览砍掉（[ADR-0017](0017-只输出docx砍掉预览与PDF.md)）而消失。

## 背景

cpui 0.4.2 的渲染层 `cpui-render` 提供了字体加载、度量、缺字检测等能力，看起来可以直接给核心层用。

但核心层（排版引擎、版本管理、校验、docx/PDF 后端）应当与界面无关，这样界面框架变动或被替换时核心不受影响。

## 备选

**A. 核心层直接依赖 `cpui-render`**
- 优点：现成的字体能力，不用自己写
- 缺点：见下方"实测结果"

**B. 核心层直接用 fontations（`skrifa` / `read-fonts`）**
- 优点：纯字体解析库，无窗口系统依赖
- 缺点：缺字检测要自己基于 cmap 实现

## 决定

**采用 B。**

实测 `cpui-render-0.4.2` 的 `Cargo.toml` 显示：

- `winit` 是**无条件依赖**（不是平台条件依赖）
- Windows 上拉 `windows` crate 的 `Win32_Graphics_Direct3D11`、`Win32_Graphics_Dxgi` 特性
- 另有 `softbuffer`（窗口呈现）

也就是说 `cpui-render` 不是一个"纯文本库"，窗口系统和显卡栈都捆在里面。核心层用它，等于把 UI 依赖偷偷引进来。

**核心层的字体能力改用 fontations：**

- `skrifa`：读 cmap（字符 → 字形）、hmtx（字形前进宽度）、unitsPerEm、字形轮廓
- 缺字检测基于原字体 cmap 直接实现，比走回退链更精确

`cpui-render` 只在界面层（预览后端）使用。

## 后果

**得到**
- 核心层真正零 UI 依赖，界面可替换
- 缺字检测基于字体文件本身的覆盖率，不受回退链影响
- 涉密环境的依赖审计面更小

**失去**
- 预览（cpui-render 的 `FontSystem`）与核心（skrifa）用两套度量，需要保证一致
- 界面层的字体栈配置要同时喂给两套

**需要注意**
- 核心层声明依赖时不得引入 `cpui` 或 `cpui-render`，需在架构文档里明确并在构建时校验
- 预览按核心算出的位置逐字形绘制，不依赖 cpui 自己的断行与度量（见 [ADR-0004](0004-排版引擎产出显示列表多后端共用.md)）

## 实测依据

`cpui-render-0.4.2/Cargo.toml` 依赖节（2026-12-21 读取）：

```toml
[dependencies.winit]
version = "0.30.13"

[target.'cfg(windows)'.dependencies.windows]
features = ["Win32_Graphics_Direct3D", "Win32_Graphics_Direct3D11", "Win32_Graphics_Dxgi", ...]

[target.'cfg(not(any(target_vendor = "apple", target_os = "android", target_arch = "wasm32")))'.dependencies.softbuffer]
version = "0.4"
```
