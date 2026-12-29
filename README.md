# mdr

[English](README.en.md) · **简体中文**

在终端和浏览器里读 Markdown。两版共用 Rust 后端和实时选区接口，网页资源和终端数学字体内嵌在同一个 `mdr` 可执行文件中。运行环境为 Unix，无需 Python、uv、Node.js 或 TeX Live。

## 安装

从源码构建需要 Rust 1.99+ 和 Cargo。在项目目录执行下面的命令。请确保 `~/.local/bin` 已在 PATH 中。

```sh
cargo install --locked --path . --root "$HOME/.local"
mdr demo.md
mdr demo.md --html
mdr demo.md --no-mouse
mdr README.md --images off
mdr demo.md --plain
echo '行内公式 $x_i^2$' | mdr -
```

仅本地试用可运行 `cargo run --release --locked -- demo.md`。构建后可直接复制 `target/release/mdr` 到同平台的其他目录。图片等文档资源仍需跟随文档。

## 鼠标

终端全屏模式默认开启鼠标，使用支持 SGR 鼠标报告的终端即可。网页沿用浏览器的滚动与拖选行为。

| 终端操作 | 效果 |
| --- | --- |
| 滚轮 | 每格滚动三行，已完成的选区保持不变 |
| 左键单击 | 定位光标，点链接会在松开时跳转。拖选链接文字不会打开链接 |
| 左键拖动 | 实时选择文字，松开保留，拖动时可用滚轮跨屏 |
| 右键 | 有选区时清空，否则返回上一个跳转位置 |

按 Esc 取消选区。需要终端自己的复制、右键菜单或原生拖选时，用 `--no-mouse` 启动。退出时会关闭鼠标报告并恢复终端。

## 实时选区

按 `v` 从当前字符开始，用 `h/j/k/l` 或方向键扩选。`V` 在终端按行选，在浏览器按 Markdown 块选。`o` 交换选区两端，Esc 清空。两版都可以直接拖选。终端窗口缩放会取消选区。

### 复制

按 `y` 复制当前选区并退出选择模式。鼠标拖选后也可以按 `y`，网页底部还有“复制”按钮。`ggVGy` 复制全篇。

- 普通文字按选区复制，去掉自动折行和链接指示符。完整公式保留原始 TeX 和定界符，例如 `$e^{i\pi} + 1 = 0$`。如果只选了指数，就复制 `iπ`。
- 终端用图片显示的公式是一个整体，选中任意一行都会复制完整 TeX。真正的插图只复制说明文字。没有说明就跳过，空选区不会覆盖剪贴板。
- 终端通过 [OSC 52](https://sw.kovidgoyal.net/kitty/clipboard/) 写入系统剪贴板。Kitty [默认允许写入](https://sw.kovidgoyal.net/kitty/conf/#opt-kitty.clipboard_control)。其他终端或复用器可能拦截请求，状态栏只能确认请求已发送。网页需要浏览器允许访问剪贴板。

### 读取实时选区

选中即可查询，不需要按键确认。阅读器只在内存中维护当前选区，不追加文件或调用 AI。可在另一个终端执行以下命令。

```sh
mdr --sessions                 # 列出窗口和 ID，不返回选中文字
mdr --selection                # 只打开一个窗口时直接读取
mdr --selection 8b327d51ac60   # 示例会话 ID，始终读取这个窗口的当前选区
mdr --selection 8b327d51ac60:3 # 示例选区 ID，仅在这一选区仍有效时返回内容
```

终端状态栏和浏览器右上角显示 ID，网页中可点击复制。每次启动阅读器都有独立的 `session_id`。同一个 HTML 服务地址的标签页共用一个会话。要把当前选区交给外部工具，传 `selection_id` 可避免异步读取时拿到另一段文字。范围变动、取消或窗口退出后，旧 ID 返回 JSON `null`。多个会话同时存在时需明确指定 ID。只有阅读器进程能解析 ID，外部程序必须能访问本机同一用户的 Unix 套接字。

外部工具可以调用命令并解析标准输出。旧的 Python 模块接口已移除，原有 CLI、JSON 字段和 Unix 套接字查询协议保留。以下示例只使用 Python 标准库，其他语言也可以直接调用。

```python
import json
import subprocess

def query(*args):
    return json.loads(subprocess.check_output(["mdr", *args]))

for window in query("--sessions"):
    if sid := window["selection_id"]:
        if result := query("--selection", sid, "--context"):
            print(result["text"])
```

返回的 JSON 包含 `session_id`、`selection_id`、`document`、`view`、`text`、块编号 `first_block` / `last_block`（从 0 开始）和这些块覆盖的原文行号 `start_line` / `end_line`（从 1 开始，含首尾行）。默认只读取选中的文字。终端去除自动折行并保留 Unicode 公式。终端图形公式和网页公式还原成 TeX。图片用引用表示。需要完整原文块时加 `--context` ，返回值多出 `markdown` 字段，可能包含选区之外的正文。

接口通过 `$XDG_RUNTIME_DIR/mdr/` 内的私有 Unix 套接字提供，未设置时使用临时目录下按用户隔离的目录。网页按动画帧同步到本地服务。按块选择只传范围，鼠标拖选或字符选择在同一块内传选中文字，跨块只传两端的片段和块编号。单次更新请求最多 4 MiB。选区 ID 只在本次会话中有效，不能用于跨会话恢复。

## HTML 阅读器

`mdr demo.md --html` 在 127.0.0.1 的临时端口启动服务并打开浏览器。加 `--no-open` 只输出访问地址。阅读期间保持进程运行，按 Ctrl-C 停止。网页支持目录、明暗主题和实时选区。本地图片嵌入页面，`--images off` 可禁用。原文中的 HTML 以文字显示。

math-core 将公式转为原生 MathML。浏览器首次排版公式时从本机加载内嵌的 STIX Two Math 字体，让括号随矩阵或分段函数的高度伸缩。过宽的公式可以单独横向滚动。`--images off` 不影响数学排版，无需 TeX Live 或在线资源。

### Mermaid 图表

HTML 版会将标为 `mermaid` 的代码块显示为静态 SVG。第一张图进入视口时，浏览器才从本机加载[内嵌的 Mermaid 13.0.0](src/web/vendor/README.md)。后续图表共用同一个 Web Worker，无需联网、安装 Node.js 或浏览器插件。

```mermaid
flowchart LR
    A[打开文档] --> B[建立索引] --> C[按需排版]
```

点击图表或按 `V` 选中所在块，`mdr --selection` 返回图表源码，使用 `--context` 可取回含代码围栏的 Markdown。点右上角的“源码”可直接选取部分代码。图内链接和交互脚本不执行。语法错误、渲染超时、使用 `--images off` 或在终端阅读时显示源码。

## 链接与跳转

[回到安装](#安装) · [English](README.en.md#links-and-languages) · [CommonMark 语法规范](https://spec.commonmark.org/)

文内锚点用普通下划线，其他 Markdown 文件标记为 **→**，外部网址和邮件链接标记为 **↗**。这些箭头不会进入选区。终端用不同颜色区分三类链接，使用 `--no-style` 时显示原始地址。

多语言 README 可以直接互相链接，如 `[English](README.en.md)` 和 `[简体中文](README.md)`。也可以链接到另一篇的章节，如 `[Install](docs/guide.md#install)`。只打开起始文件所在目录及其子目录内的本地 `.md` 和 `.markdown` 文件，点击时才读取正文。切换文件会更新目录、图片基准路径和选区所属文件。终端按 Ctrl-O 返回，Tab 前进。网页使用浏览器历史记录。

终端里单击网页链接，或把光标移到链接上按 Enter，即可用默认浏览器打开。也可先按 Shift-Tab 轮选当前块内的链接，查看状态栏中的地址，再按 Enter。支持 HTTP、HTTPS 和 `mailto:`，邮件链接交给系统默认应用。

两版都支持同一篇文档的锚点链接，例如 `[看公式](#formulas)` 指向 `## 复杂公式 {#formulas}`。没有显式 ID 时，用标题文字生成小写锚点，保留中文、数字、连字符和下划线，空白转成连字符。重名依次加 `-1`、`-2`。目标章节可以尚未加载。暂不处理原生脚注。

浏览器里点击目录或正文链接跳转，按 Backspace 或浏览器后退返回。`gg` 和 `G` 可到文首和文末。整篇选择可用 `ggVG`，远距离按块选择会高亮已加载的部分，按 Ctrl-C 时再读取整个选区。浏览器原生查找只覆盖已加载的内容。

## 代码块

在围栏后标注 `rust`、`python`、`sh` 等语言，两版都能用内置的 syntect 离线高亮。未标注、语言未知、超过 64 KiB 或单行超过 2048 字节的代码块保留底色和边线，按单色显示。终端自动折行，首行空间足够时在右上角显示语言。网页长行可在代码块内横向滚动。语言标签和边线不进入选区，整块选择保留原始制表符。

## 表格

两版都支持 Markdown 管道表格、列对齐、转义的 `\|` 和单元格内的 `<br>` 换行。终端会按显示宽度分配列宽，优先在单词之间换行。空间不足时先收窄列间距，再按记录竖排表头和对应的值。表内链接可以点击或用 `Tab`、`Enter` 跳转。终端表格里的图片显示为 Markdown 引用。网页宽表可在表格内左右滚动。

终端选中完整表格或网页按块选择时，`mdr --selection` 按原始行列返回内容，用制表符分列，保留公式源码和单元格内的显式换行。终端局部选择按屏幕高亮读取。需要原始 Markdown 表格时加 `--context`。

## 内容组织与缓存

打开文档时会读入全文。[文档索引](src/document.rs) 通过 pulldown-cmark 记录原文行偏移、顶层块、标题、锚点和引用定义。起始文档保留在内存中，另缓存最近打开的三份关联文档。两版按需解析各个块并排版公式和图片，单个超大列表、表格或代码块仍会整体处理。

- 终端缓存最近排版的块，上限为视口行数的两倍加四。浏览器每组最多 64 块，约 16 KiB 后提前分组。启动时加载目录和第一组，滚动时请求附近正文，以等高占位替换离屏组。直接打印时逐块输出全文。
- 终端移动选区只更新端点。两版在读取时才提取中间块。读取期间若选区变化，旧 ID 返回 `null`。
- 文档索引和排版缓存只在进程内。终端 Unicode 排版与浏览器 MathML 共用 128 项公式缓存。公式图片另缓存 32 项。网页响应使用 `Cache-Control: no-store`。关闭阅读器后不保留文档或选区缓存，运行时目录只用于本机通信。

## 续读

终端和 HTML 默认共用同一份文件的阅读进度。正常移动后每半秒最多写入一次，退出终端、切换文件或离开网页时会尽快保存。仅打开文件、浏览目录预览或扩选文字不会改写进度。文内锚点、跳转历史和 `O` 指定的位置优先。

进度按文件的绝对路径（解析符号链接后）区分。记录包括块位置、块内偏移和用于匹配章节与相邻段落的指纹。终端还会记住逻辑行、列和光标在屏幕上的行号。更换视图或改动原文后尽量定位到原段落。移动或重命名文件后会视为新文档。

记录保存在 `$XDG_STATE_HOME/mdr/progress/`，默认是 `~/.local/state/mdr/progress/`。每份文档一个小型 JSON 文件，不写入书名、路径原文、正文或选区。用 `mdr --no-progress book.md` 或 `mdr --html --no-progress book.md` 从头临时阅读，已有记录不受影响。标准输入和直接打印也不会读写进度。

## 终端阅读操作

| 按键 | 操作 |
| --- | --- |
| `j` / `k` 或 ↓ / ↑ | 下移 / 上移一行，图片区域也逐行移动 |
| `h` / `l` 或 ← / → | 左右移动光标 |
| `v` / `V`，然后 `y` | 选字符或整行，复制到系统剪贴板 |
| `w` / `b` | 跳到下一个 / 上一个词首，支持跨行和扩选。汉字和 emoji 可逐个停靠 |
| `0` / `$` | 行首 / 行尾 |
| `[` / `]` | 上一个 / 下一个顶层标题 |
| `t` | 打开或关闭目录，左侧定位当前章节，右侧从光标所在位置预览 |
| `O`（大写） | 在浏览器中打开光标所在块，目录中打开正在预览的块 |
| Enter / Shift-Tab | 跟随选中或光标下的链接 / 轮选当前块的链接 |
| Ctrl-O 或 Backspace | 返回上一个跳转位置，记录文内链接、目录、标题和首尾跳转 |
| Tab 或 Ctrl-I | 在跳转历史中前进，无前进记录时轮选当前块的链接 |
| `gg` / `G` | 文档开头 / 结尾 |
| Page Up 或 Ctrl-B / Page Down、Ctrl-F 或空格 | 向上翻页 / 向下翻页 |
| Ctrl-U / Ctrl-D | 向上 / 向下滚动半页 |
| `q` 或 Ctrl-C | 退出并恢复终端 |

打开目录时，右侧保留当前段落。用 `j/k`、方向键、滚轮、翻页键或 `gg/G` 移动目录后，右侧预览所选章节的开头。按 Enter 或点击标题跳转，按 Esc、`q` 或 `t` 取消并保留原位置和选区。窄窗口只显示目录。

按 `O` 后，网页和终端共用打开时的文档快照，定位精度为 Markdown 块。两个视图的选区 ID 独立，可用 `mdr --sessions` 区分。再次按 `O` 复用网页服务。退出终端阅读器后服务关闭，网页无法再加载新内容。需要独立运行时用 `mdr --html 文件名`。

窗口缩放后重新排版，尽量保留光标所在的 Markdown 块。输入来自标准输入、输出重定向或指定 `--plain` 时直接打印。`--no-style` 关闭正文样式和外部 OSC 8 链接。

## 终端数学公式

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

全屏阅读时，mdr 自动检测 [Kitty 文字缩放协议](https://sw.kovidgoyal.net/kitty/text-sizing-protocol/)。支持时，`\mathcal X` 等花体字母各用两列，正文大小不变。没有现成 Unicode 上下标的组合也能升降显示，例如 `e^{i\pi}` 中的 `iπ`。`--images off` 仍然支持这些效果。在其他终端、纯文本输出或使用 `--no-style` 时，花体字母按普通字宽显示，上下标无法完整转换时保留 `e^{iπ}` 这样的分组。

用 `mdr --selection` 读取整个例子会得到 `e^{iπ}`，单独选中上标会得到 `iπ`。加上 `--context` 可以读取包含原始 TeX 的 Markdown 块。

启用 Kitty 图形后，分段函数、带次数的根式、嵌套分式等复杂独立公式可以显示为透明 PNG。终端由 latex-rust 用内嵌的 STIX Two Math 字体栅格化。图形引擎和 math-core 支持的语法略有不同。遇到不支持的语法、中文字体限制或空间不足时回退到字符排版或源码。`--images off` 同时关闭终端图形公式。无需 TeX Live、Node.js 或在线服务。

为避免小字号下的笔画相碰，终端图形公式固定用 10 pt 排版，按终端行高调整输出分辨率。在 `cases` 的单元格里，外层 `\frac` 按 `\dfrac` 显示，需要紧凑排版可显式使用 `\tfrac`。这些调整保留原始 TeX，选区读取和网页排版不变。

## 终端图片

- `--images auto` 为默认值。在 Kitty 终端使用 [Kitty 图形协议](https://sw.kovidgoyal.net/kitty/graphics-protocol/) 显示本地图片。
- `--images kitty` 强制发送图形命令，适用于其他支持该协议的终端。
- `--images off` 只显示文字占位符。

图片路径相对于 Markdown 文件，标准输入使用当前工作目录。远程图片只显示占位文字，不发起请求。示例图 `waves.png` 随项目提供。

图片在正文区域水平居中，目录、列表和引用的缩进会从可用宽度中扣除。滚动时只显示窗口内的部分。光标和选区标记在图左侧，选中图片的任意几行都只返回一次图片引用。

## 测试

```sh
cargo test --locked
cargo clippy --locked --all-targets -- -D warnings
cargo build --release --locked
```

在项目根目录运行 `kitty --session tests/selection.kitty-session`，同时打开终端版和浏览器版的 `demo.md`。下半屏显示两版实时选区，每 100 毫秒检查一次 ID，选区变化时才读取文字。在下方面板按 `q` 同时停止预览和示例网页服务。

已有运行中的阅读器时，可单独执行 `mdr --watch demo.md` 监听该文件。加 `--html` 会同时启动一个浏览器会话。

另有两个可选的端到端测试，直接调用 release 可执行文件，也可通过 `MDR_BIN` 指定路径。终端测试用 Python 标准库发送实际的按键和鼠标报告，网页测试需要 Python Playwright 和系统 Chromium。

```sh
python3 tests/terminal_smoke.py
python3 tests/browser_smoke.py
```

[OCR 转换实验](experiments/ocr/README.md) 独立维护，不参与阅读器的编译和运行。
