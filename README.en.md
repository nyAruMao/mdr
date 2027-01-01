# mdr

[简体中文](README.md) · **English**

Read Markdown in a terminal or browser. Switch views and pick up where you left off. Copy selected text or read it from another terminal with `mdr --selection`.

## Install

Requires Unix, Rust 1.99+, and Cargo. Add `~/.local/bin` to your `PATH` and run this from the repository root.

```sh
cargo install --locked --path . --root "$HOME/.local"
```

## Try it

```sh
mdr demo.md          # Terminal
mdr demo.md --html   # Browser
```

Press `/` to search the document, Enter to jump, and `n` or `N` to move between matches. Use `t` for the outline. Drag to select text and press `y` to copy. In the terminal, `O` [switches to the browser](docs/reading.en.md#switch-to-the-browser) and exits the pager. Press `q` to quit directly.

## Guides

- [Shortcuts, links, and reading progress](docs/reading.en.md)
- [Copying and live selections](docs/selections.en.md)
- [Math, images, Mermaid, code, and tables](docs/rendering.en.md)
- [Building, testing, and caching](docs/development.en.md)
