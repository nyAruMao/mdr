# 构建与测试

[mdr](../README.md) · [English](development.en.md)

## 从源码运行

需要 Unix、Rust 1.99+ 和 Cargo。在仓库根目录运行以下命令打开示例文档。

```sh
cargo run --release --locked -- demo.md
```

网页资源和数学字体已内嵌在可执行文件中。可将 `target/release/mdr` 复制到同平台的其他机器，文档引用的本地图片需随文档一起移动。

首次构建时，Cargo 会从 GitHub 获取锁定的 [Crossterm 提交](https://github.com/crossterm-rs/crossterm/commit/907ec97e4158a9d85929e33ca41463cba69526d3)。它修复了终端断开后反复读取空输入的问题，也覆盖启动时的光标位置探测。切回 crates.io 版本前请确认包含[上游修复](https://github.com/crossterm-rs/crossterm/pull/1067)，再运行终端测试。

## 编译与检查

```sh
cargo test --locked
cargo clippy --locked --all-targets -- -D warnings
cargo build --release --locked
```

### 可选的端到端测试

测试默认使用 release 可执行文件，也可通过 `MDR_BIN` 指定路径。终端测试用 Python 标准库发送实际的按键和鼠标报告，网页测试需要 Python Playwright 和系统 Chromium。

```sh
python3 tests/terminal_smoke.py
python3 tests/browser_smoke.py
```

终端测试会直接关闭伪终端主端，覆盖有无控制终端、Kitty 探测、输入不完整时的退出信号、进度保存和会话清理。手动做窗口测试时要跟踪阅读器本身的 PID，关闭 Kitty 后确认阅读器也已退出。

### 在 Kitty 中查看实时选区

构建 release 版本后运行以下命令。

```sh
kitty --session tests/selection.kitty-session
```

会话打开终端版和浏览器版的 `demo.md`。下半屏显示两版实时选区，每 100 毫秒检查一次 ID，选区变化时才读取文字。在下方面板按 `q` 同时停止预览和示例网页服务。

已有运行中的阅读器时，可单独执行 `mdr --watch demo.md` 监听该文件。加 `--html` 会同时启动一个浏览器会话。查询接口见[实时选区](selections.md)。

## 内容组织与缓存

打开文档时会读入全文。[文档索引](../src/document.rs) 通过 pulldown-cmark 记录原文行偏移、顶层块、标题、锚点和引用定义。起始文档保留在内存中，另缓存最近打开的三份关联文档。两版按需解析各个块并排版公式和图片，单个超大列表、表格或代码块仍会整体处理。

- 终端缓存最近排版的块，上限为视口行数的两倍加四。浏览器每组最多 64 块，约 16 KiB 后提前分组。启动时加载目录和第一组，滚动时请求附近正文，以等高占位替换离屏组。直接打印时逐块输出全文。
- 终端移动选区只更新端点。两版在读取时才提取中间块。读取期间若选区变化，旧 ID 返回 `null`。
- 首次提交[搜索](../src/search.rs)时扫描正文，普通段落直接读原文，带标记的块复用复制时的文本提取。每份文档只缓存最近一个查询和有命中的块的累计次数。跳转时再计算目标块的字符位置。网页用同源 JSON POST 提交搜索词，返回单个命中位置和总数。
- 文档索引和排版缓存只在进程内。终端 Unicode 排版与浏览器 MathML 共用 128 项公式缓存。公式图片另缓存 32 项。网页响应使用 `Cache-Control: no-store`。关闭阅读器后不保留文档或选区缓存，运行时目录只用于本机通信。

[阅读进度](reading.md#续读)单独保存。
