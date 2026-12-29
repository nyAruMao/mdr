# Markdown 排版

[mdr](../README.md) · [English](rendering.en.md)

用 `mdr demo.md` 和 `mdr demo.md --html` 打开[示例文档](../demo.md)，可以对照两种视图的排版效果。两版都可离线使用，原文中的 HTML 以文字显示。

## 数学公式

行内使用 `$x_i^2$` 或 `\(x_i^2\)`，独立公式使用 `$$…$$` 或 `\[…\]`，支持跨行。终端将排版好的独立公式在正文区域水平居中，图片和 Unicode 公式都按整块对齐。居中的留白不计入选区。例如下面的公式会用三行显示。

```tex
$$
\sum_{k=1}^{n} k = \frac{n(n+1)}{2}
$$
```

```text
 n      n(n+1)
 ∑  k = ──────
k=1       2
```

两版都用 math-core 解析 TeX。终端参考 [Codex TUI 的公式排版](https://github.com/openai/codex/blob/main/codex-rs/tui/src/markdown_render/math/render.rs)，把 MathML 结构排成可选取的 Unicode 文字。行内公式始终用文字，独立公式可以分行对齐分式、求和上下限和矩阵。代码中的公式保持原样。

### Kitty 文字缩放与图形公式

全屏阅读时，mdr 自动检测 [Kitty 文字缩放协议](https://sw.kovidgoyal.net/kitty/text-sizing-protocol/)。支持时，`\mathcal X` 等花体字母各用两列，正文大小不变。没有现成 Unicode 上下标的组合也能升降显示，例如 `e^{i\pi}` 中的 `iπ`。`--images off` 仍然支持这些效果。在其他终端、纯文本输出或使用 `--no-style` 时，花体字母按普通字宽显示，上下标无法完整转换时保留 `e^{iπ}` 这样的分组。

用 `mdr --selection` 读取整个例子会得到 `e^{iπ}`，单独选中上标会得到 `iπ`。加上 `--context` 可以读取包含原始 TeX 的 Markdown 块。

启用 Kitty 图形后，分段函数、带次数的根式、嵌套分式等复杂独立公式可以显示为透明 PNG。终端由 latex-rust 用内嵌的 STIX Two Math 字体栅格化。图形引擎和 math-core 支持的语法略有不同。遇到不支持的语法、中文字体限制或空间不足时回退到字符排版或源码。`--images off` 同时关闭终端图形公式。无需 TeX Live、Node.js 或在线服务。

为避免小字号下的笔画相碰，终端图形公式固定用 10 pt 排版，按终端行高调整输出分辨率。在 `cases` 的单元格里，外层 `\frac` 按 `\dfrac` 显示，需要紧凑排版可显式使用 `\tfrac`。这些调整保留原始 TeX，选区读取和网页排版不变。

### 浏览器公式

math-core 将公式转为原生 MathML。浏览器首次排版公式时从本机加载内嵌的 STIX Two Math 字体，让括号随矩阵或分段函数的高度伸缩。过宽的公式可以单独横向滚动。`--images off` 不影响数学排版，无需 TeX Live 或在线资源。

## 图片

| 选项 | 终端 | 浏览器 |
| --- | --- | --- |
| `--images auto`（默认） | 在 Kitty 中显示图片 | 嵌入本地图片并绘制 Mermaid 图表 |
| `--images kitty` | 强制使用 [Kitty 图形协议](https://sw.kovidgoyal.net/kitty/graphics-protocol/) | 同默认模式 |
| `--images off` | 图片用文字占位，公式用字符排版 | 隐藏图片，显示 Mermaid 源码 |

图片路径相对于 Markdown 文件，标准输入使用当前工作目录。远程图片只显示占位文字，不发起请求。示例图 `waves.png` 随项目提供。

终端图片在正文区域水平居中，目录、列表和引用的缩进会从可用宽度中扣除。滚动时只显示窗口内的部分。光标和选区标记在图左侧，选中图片的任意几行都只返回一次图片引用。

## Mermaid 图表

HTML 版会将标为 `mermaid` 的代码块显示为静态 SVG。第一张图进入视口时，浏览器才从本机加载[内嵌的 Mermaid 13.0.0](../src/web/vendor/README.md)。后续图表共用同一个 Web Worker，无需联网、安装 Node.js 或浏览器插件。

```mermaid
flowchart LR
    A[打开文档] --> B[建立索引] --> C[按需排版]
```

点击图表或按 `V` 选中所在块，`mdr --selection` 返回图表源码，使用 `--context` 可取回含代码围栏的 Markdown。点右上角的“源码”可直接选取部分代码。图内链接和交互脚本不执行。语法错误、渲染超时、使用 `--images off` 或在终端阅读时显示源码。

## 代码块

在围栏后标注 `rust`、`python`、`sh` 等语言，两版都能用内置的 syntect 离线高亮。未标注、语言未知、超过 64 KiB 或单行超过 2048 字节的代码块保留底色和边线，按单色显示。终端自动折行，首行空间足够时在右上角显示语言。网页长行可在代码块内横向滚动。语言标签和边线不进入选区，整块选择保留原始制表符。

## 表格

两版都支持 Markdown 管道表格、列对齐、转义的 `\|` 和单元格内的 `<br>` 换行。终端会按显示宽度分配列宽，优先在单词之间换行。空间不足时先收窄列间距，再按记录竖排表头和对应的值。表内链接可以点击或用 `Tab`、`Enter` 跳转。终端表格里的图片显示为 Markdown 引用。网页宽表可在表格内左右滚动。

终端选中完整表格或网页按块选择时，`mdr --selection` 按原始行列返回内容，用制表符分列，保留公式源码和单元格内的显式换行。终端局部选择按屏幕高亮读取。需要原始 Markdown 表格时加 `--context`。
