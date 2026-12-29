# mdr

[English](README.en.md) · **简体中文**

在终端或浏览器里离线阅读 Markdown。两种视图共享阅读进度。选中的文字可直接复制，也可在另一个终端用 `mdr --selection` 读取。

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

在终端按 `t` 打开目录，按 `O` 在浏览器中打开当前段落，按 `q` 退出。拖选文字后按 `y` 复制。

## 文档

- [快捷键、链接与续读](docs/reading.md)
- [复制与实时选区](docs/selections.md)
- [公式、图片、Mermaid、代码与表格](docs/rendering.md)
- [构建、测试与缓存](docs/development.md)
