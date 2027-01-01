# mdr

[English](README.en.md) · **简体中文**

在终端或浏览器中阅读 Markdown。两种视图共享阅读进度。选中的文字可直接复制，也可在另一个终端用 `mdr --selection` 读取。

## 安装

需要 Unix、Rust 1.99+ 和 Cargo。将 `~/.local/bin` 加入 `PATH`，在仓库根目录运行以下命令。

```sh
cargo install --locked --path . --root "$HOME/.local"
```

## 试读

```sh
mdr demo.md          # 终端
mdr demo.md --html   # 浏览器
```

按 `/` 搜索全文，回车定位，用 `n` / `N` 切换结果。按 `t` 打开目录，拖选文字后按 `y` 复制。在终端按 `O` 可[切换到浏览器](docs/reading.md#切换到浏览器)继续阅读并退出终端版，按 `q` 直接退出。

## 文档

- [快捷键、链接与续读](docs/reading.md)
- [复制与实时选区](docs/selections.md)
- [公式、图片、Mermaid、代码与表格](docs/rendering.md)
- [构建、测试与缓存](docs/development.md)
