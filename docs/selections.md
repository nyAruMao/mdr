# 复制与实时选区

[mdr](../README.md) · [English](selections.en.md)

按 `v` 从当前字符开始，用 `h/j/k/l` 或方向键扩选。`V` 在终端按行选，在浏览器按 Markdown 块选。`o` 交换选区两端，Esc 清空。两版都可以直接拖选。终端窗口缩放会取消选区。

## 复制到剪贴板

按 `y` 复制当前选区并退出选择模式。鼠标拖选后也可以按 `y`，网页底部还有“复制”按钮。`ggVGy` 复制全篇。

- 普通文字按选区复制，去掉自动折行和链接指示符。完整公式保留原始 TeX 和定界符，例如 `$e^{i\pi} + 1 = 0$`。如果只选了指数，就复制 `iπ`。
- 终端用图片显示的公式是一个整体，选中任意一行都会复制完整 TeX。真正的插图只复制说明文字。没有说明就跳过，空选区不会覆盖剪贴板。
- 终端通过 [OSC 52](https://sw.kovidgoyal.net/kitty/clipboard/) 写入系统剪贴板。Kitty [默认允许写入](https://sw.kovidgoyal.net/kitty/conf/#opt-kitty.clipboard_control)。其他终端或复用器可能拦截请求，状态栏只能确认请求已发送。网页需要浏览器允许访问剪贴板。

## 在另一个终端读取选区

运行 `mdr demo.md`，选中一段文字并保持高亮。在另一个终端运行下面任一命令。

```sh
mdr --selection             # 以 JSON 输出当前选区
mdr --selection --context   # 同时返回选区所在的 Markdown 原文块
mdr --watch demo.md         # 实时查看选区变化，按 q 退出
mdr --sessions              # 列出窗口和 ID，不返回选中文字
```

同时打开多个阅读器时，需要指定 ID。可从 `mdr --sessions`、终端状态栏或网页右上角获取。同一网页服务的多个标签页共用一个会话。

```sh
mdr --selection 8b327d51ac60      # 读取这个会话的最新选区
mdr --selection 8b327d51ac60:3    # 只读取这一次选区
```

将选区交给其他程序时，使用完整的选区 ID。选区变动、切换文件或会话结束后，旧 ID 返回 JSON `null`。

## JSON 字段

| 字段 | 含义 |
| --- | --- |
| `session_id`、`selection_id` | 会话 ID 和本次选区 ID |
| `document`、`view` | 文件路径和视图（`terminal` 或 `html`） |
| `text` | 选中的文字，去掉自动折行和链接指示符 |
| `first_block`、`last_block` | 选区首尾块的编号，从 0 开始 |
| `start_line`、`end_line` | 这些块覆盖的原文行号，从 1 开始，含首尾行 |
| `markdown` | 仅加 `--context` 时返回完整原文块，可能包含未选中的文字 |

`text` 中的终端文字公式保留 Unicode，终端图形公式和网页公式还原成 TeX。图片用 Markdown 引用表示。表格和代码的选取规则见[排版说明](rendering.md)。

## Python 示例

通过命令行读取各会话的选区，只输出 ID 仍然有效的内容。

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

## 本机访问

选区只保存在内存中。查询程序需要以同一用户身份访问本机的 Unix 套接字。接口通过 `$XDG_RUNTIME_DIR/mdr/` 内的私有 Unix 套接字提供，未设置时使用临时目录下按用户隔离的目录。网页按动画帧同步到本地服务。按块选择只传范围，鼠标拖选或字符选择在同一块内传选中文字，跨块只传两端的片段和块编号。单次更新请求最多 4 MiB。选区 ID 只在本次会话中有效，不能用于跨会话恢复。
