# Building and testing mdr

[mdr](../README.en.md) · [简体中文](development.md)

## Run from source

Use Rust 1.99 or later and Cargo on Unix. Run this command from the repository root to open the demo.

```sh
cargo run --release --locked -- demo.md
```

The executable embeds the browser assets and math font. You can copy `target/release/mdr` to another machine on the same platform. Keep local images alongside their documents.

On the first build Cargo fetches a [pinned Crossterm commit](https://github.com/crossterm-rs/crossterm/commit/907ec97e4158a9d85929e33ca41463cba69526d3) from GitHub. It stops event reads and cursor probes from spinning when the terminal closes. Before returning to a crates.io release, check that it includes the [upstream fix](https://github.com/crossterm-rs/crossterm/pull/1067) and run the terminal tests.

## Build and test

```sh
cargo test --locked
cargo clippy --locked --all-targets -- -D warnings
cargo build --release --locked
```

### Optional end-to-end tests

Set `MDR_BIN` to choose a binary for the optional end-to-end checks. Terminal tests use the Python standard library. Browser tests need Playwright and Chromium.

```sh
python3 tests/terminal_smoke.py
python3 tests/browser_smoke.py
```

The terminal tests close the PTY master with and without a controlling terminal. They also cover the Kitty cursor probe, shutdown signals during partial input, progress saving and session cleanup. When testing real windows, track the reader PID and verify that it exits after Kitty closes.

### Watch selections in Kitty

Build the release binary first, then start the Kitty session.

```sh
kitty --session tests/selection.kitty-session
```

The session opens `demo.md` in the terminal and browser. The lower pane checks selection IDs every 100 ms and reads the text when an ID changes. Press `q` there to stop the preview and its browser server.

Use `mdr --watch demo.md` to monitor an existing reader, or add `--html` to start a browser session too. See [live selections](selections.en.md) for the JSON interface.

## Loading and caching

The reader loads the source and [indexes](../src/document.rs) top-level blocks, line offsets, headings, anchors, and reference definitions. Both views lay out blocks on demand. A single large table, list, or code block still loads as a unit. The opening document stays in memory alongside a cache of up to three linked documents.

| Cache | Limit |
| --- | --- |
| Terminal layout | Twice the viewport height in rows, plus four blocks |
| Browser chunk | Up to 64 blocks, split earlier around 16 KiB |
| Unicode and MathML formulas | 128 entries shared between views |
| Formula images | 32 entries |
| [Search](../src/search.rs) | Last query per document and cumulative counts for matching blocks |

Submitting a search scans plain paragraphs directly and extracts text from formatted blocks using the clipboard logic. Only a destination block needs character offsets. The browser submits the query in a same-origin JSON POST and receives one hit and the total count.

The browser loads the outline and first chunk, fetches nearby chunks as you scroll, and replaces distant chunks with placeholders of the same height. Responses use `Cache-Control: no-store`. Plain output processes the entire document.

Document caches and selections expire when the reader closes. [Reading progress](reading.en.md#reading-progress) is stored separately.
