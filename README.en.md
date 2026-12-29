# mdr

[简体中文](README.md) · **English**

Read Markdown in a terminal or browser. Both views share a Rust backend and a live selection interface. The Unix executable embeds the browser assets and terminal math font. It runs offline without Python, Node.js, or TeX Live.

## Install

Build with Rust 1.99 or later and Cargo. Run the following from the project directory with `~/.local/bin` on your PATH.

```sh
cargo install --locked --path . --root "$HOME/.local"
mdr demo.md
mdr demo.md --html
mdr demo.md --no-mouse
mdr README.md --images off
mdr demo.md --plain
echo 'Inline math $x_i^2$' | mdr -
```

To try it without installing, run `cargo run --release --locked -- demo.md`. You can copy `target/release/mdr` to another machine on the same platform. Keep a document's image files alongside it.

## Mouse

Full-screen mode uses SGR mouse reporting. Scroll the wheel to move three lines per step. Click to position the cursor or follow a link. Drag to select text and scroll while dragging to extend the selection. Right-click to clear the selection or go back if nothing is selected. Use `--no-mouse` for the terminal's native selection and context menu.

## Live selections

Press `v` to select characters and use `h/j/k/l` or arrow keys to extend the range. Press `V` for lines in the terminal or Markdown blocks in the browser. Use `o` to swap endpoints and Esc to clear the selection. Both views support dragging. Resizing the terminal clears the selection.

### Copy

Press `y` after selecting with the keyboard or mouse to copy and leave visual mode. The browser also has a Copy button in the footer. Use `ggVGy` to copy the document.

- Text omits soft wraps and link indicators. Complete formulas retain the original TeX and delimiters, such as `$e^{i\pi} + 1 = 0$`. Selecting just the exponent copies `iπ`.
- Selecting any row of a graphical terminal formula copies the entire formula. Illustrations contribute only their alt text. Images without descriptions are skipped. An empty result leaves the clipboard untouched.
- The terminal writes to the system clipboard via [OSC 52](https://sw.kovidgoyal.net/kitty/clipboard/). Kitty [allows writes by default](https://sw.kovidgoyal.net/kitty/conf/#opt-kitty.clipboard_control). Other terminals or multiplexers may block the request. The status bar can only confirm that the request was sent. The browser needs permission to write to the clipboard.

### Read the live selection

Read the selection from another terminal while the reader is running. Selecting text only updates in-memory state. It doesn't append excerpts or call an AI service.

```sh
mdr --sessions
mdr --selection
mdr --selection 8b327d51ac60
mdr --selection 8b327d51ac60:3 --context
```

Use a session ID for the latest selection or a selection ID for an exact revision. Copy the ID from the terminal status bar or click it in the browser header. An expired revision returns JSON `null`. Specify an ID if multiple sessions are open. Tabs on the same HTML service share a session. Switching documents invalidates the previous selection.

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

The JSON includes `session_id`, `selection_id`, `document`, `view`, `text`, zero-based `first_block` and `last_block`, and the inclusive one-based source lines `start_line` and `end_line`. Add `--context` for the enclosing Markdown blocks in `markdown`, which may include unselected text. Selected text omits soft wraps and link indicators. Browser and graphical math return TeX. Terminal text math retains Unicode. Images return references.

Clients use private Unix sockets under `$XDG_RUNTIME_DIR/mdr/` or a per-user temporary directory. They need local access as the same user. Browser selection updates send range endpoints and partial edge text, with a 4 MiB request limit. The reader resolves intervening blocks when a client requests the selection.

## HTML reader

`mdr demo.md --html` starts a local server on a temporary loopback port and opens a browser. Add `--no-open` to print the URL only. Keep the process running while reading and press Ctrl-C to stop. The page provides an outline, light and dark themes, live selections and embedded local images. Raw HTML displays as text.

mdr uses math-core to generate native MathML. The browser loads the bundled STIX Two Math font locally when it first lays out a formula, so delimiters stretch to fit matrices and piecewise functions. Wide formulas scroll horizontally within the page. Math works with `--images off` and requires no TeX Live or internet connection.

### Mermaid

```mermaid
flowchart LR
    A[Open document] --> B[Build index] --> C[Render on demand]
```

The first visible Mermaid block loads the [bundled renderer](src/web/vendor/README.md). A Web Worker produces static SVG. Click a diagram to select its source or use its source toggle to select a portion. Diagram links and scripts stay inactive. The terminal, `--images off`, syntax errors, and timeouts all show the source.

## Links and languages

[Install](#install) · [简体中文](README.md#链接与跳转) · [CommonMark specification](https://spec.commonmark.org/)

An underlined link jumps within the document. **→** opens another Markdown file. **↗** opens HTTP, HTTPS, or mail links in the system's default application. Press Shift-Tab to inspect a link's address before pressing Enter.

For bilingual documentation, link the editions with `[English](README.en.md)` and `[简体中文](README.md)`. The reader follows relative links to existing `.md` or `.markdown` files inside the starting directory and its descendants. Use `[Install](docs/guide.md#install)` to open a section. A file loads when you follow its link. Each file has its own outline, relative images, and selection context.

Headings can use explicit IDs such as `## Equations {#formulas}`. Otherwise the reader lowercases the heading text and replaces spaces with hyphens. Duplicate IDs get numeric suffixes. Native footnote navigation is not yet supported.

Use the browser's Back and Forward controls to revisit locations. Browser search covers mounted chunks. To select a long document use `ggVG` and Ctrl-C to copy it.

## Code blocks

Label a fence with `rust`, `python`, `sh` or another supported language for offline highlighting with syntect in both readers. Unlabelled or unknown languages, blocks over 64 KiB and lines over 2048 bytes use a single text color for the whole block. The terminal wraps long lines and shows the language at the top right when space permits. The browser scrolls long lines within the block. Selections omit the gutter and language label. Selecting a whole code block preserves source tabs.

## Tables

Both views support pipe tables, alignment, escaped pipes and explicit `<br>` breaks in cells. The terminal wraps cells independently, removes separator padding if needed and switches to one record at a time in very narrow windows. Table images appear as references. Wide browser tables scroll horizontally inside the page.

Full tables use tabs between cells and preserve TeX and explicit breaks in selections. Partial terminal selections follow the highlight. Use `--context` for the original Markdown.

## Loading and caching

The reader loads the source and indexes top-level blocks, line offsets, headings, anchors, and reference definitions. Both views lay out blocks on demand. A single large table, list, or code block still loads as a unit. The opening document stays in memory alongside a cache of up to three linked documents.

The terminal caches up to twice the viewport height plus four blocks. The browser loads the outline and first chunk, then fetches nearby chunks and replaces distant content with placeholders. Each chunk contains up to 64 blocks, splitting earlier near 16 KiB. Plain output processes the entire document. Unicode layouts and browser MathML share a 128-entry cache. A separate cache holds up to 32 formula images. Selections and document caches are ephemeral.

## Resume reading

Both views share the last reading position for each file. Movements are saved at most twice per second, with a final save on terminal exit, file changes or leaving the page. Opening a file, previewing a chapter or extending a selection leaves the saved position alone. Explicit anchors, history navigation and the block requested by `O` take precedence.

The reader tracks a block and an offset within it. It uses fingerprints of the passage, its neighbors and heading to find the passage again after edits. The terminal also remembers the logical line, column and cursor row on screen. Resuming across views or after edits is approximate. Renaming or moving a file starts a new record because the key comes from its canonical path.

Each record is a small JSON file under `$XDG_STATE_HOME/mdr/progress/`, normally `~/.local/state/mdr/progress/`. It stores no literal filename, path, text or selection. Run `mdr --no-progress book.md` or `mdr --html --no-progress book.md` to read from the start without changing the record. Standard input and plain output also bypass progress.

## Terminal keys

| Keys | Action |
| --- | --- |
| `j` / `k`, arrows | Move down or up one row, including within images |
| `h` / `l` | Move left or right |
| `v` or `V`, then `y` | Select characters or lines and copy to the system clipboard |
| `w` / `b` | Next or previous word start |
| `0` / `$` | Start or end of line |
| `[` / `]` | Previous or next heading |
| `t` | Toggle the outline with the current heading highlighted and the current passage in view |
| `O` | Open the current or previewed block in the browser |
| Enter / Shift-Tab | Follow a link or cycle through links in the current block |
| Ctrl-O or Backspace | Go back |
| Tab or Ctrl-I | Go forward, or cycle links if there is no forward history |
| `gg` / `G` | Top or bottom of the document |
| Ctrl-B / Ctrl-F | Page up or down |
| Ctrl-U / Ctrl-D | Scroll half a page up or down |
| `q` or Ctrl-C | Quit and restore the terminal |

The preview starts at the cursor. Moving through the outline with `j/k`, arrows, the wheel, paging keys or `gg/G` previews the start of a chapter. Click a heading or press Enter to jump. Esc, `q` or `t` returns to the original location and selection. Narrow windows show the outline alone.

Uppercase `O` shares the document index with a separate browser session. The sessions keep independent selections. Quitting the terminal stops its browser service. Run `mdr --html file.md` for an independent service.

Stdin, redirected output, and `--plain` produce a continuous printout. Use `--no-style` to disable body styling and OSC 8 links.

## Terminal math and images

Use `$x_i^2$` or `\(x_i^2\)` inline and `$$…$$` or `\[…\]` for display math. The terminal centers each rendered display formula in the reading area. All rows of a Unicode formula move together, and selections omit the centering padding.

$$
\sum_{k=1}^{n} k = \frac{n(n+1)}{2}
$$

Both views parse TeX with math-core. The terminal uses the MathML structure to lay out selectable Unicode text, following [Codex TUI](https://github.com/openai/codex/blob/main/codex-rs/tui/src/markdown_render/math/render.rs). Inline math always uses text. Display math can align fractions, limits and matrices across multiple rows. Math inside code stays literal.

In full-screen Kitty, mdr checks for the [text sizing protocol](https://sw.kovidgoyal.net/kitty/text-sizing-protocol/). When available, it gives each script letter such as `\mathcal X` two columns without changing the surrounding text. It also raises or lowers scripts that lack a full Unicode equivalent, such as the `iπ` in `e^{i\pi}`. This works with `--images off`. Other terminals, plain output and `--no-style` use normal character widths and preserve grouping such as `e^{iπ}`.

Reading the full example with `mdr --selection` returns `e^{iπ}`. Selecting just the exponent returns `iπ`. Add `--context` for the Markdown block containing the original TeX.

Complex display math can use transparent PNGs rendered by latex-rust with STIX Two Math. Layout stays at 10 pt while output resolution follows the terminal cell height. In cases, outer fractions use display style unless explicitly compact. Unsupported input falls back to text or source.

`--images auto` detects Kitty. `--images kitty` forces Kitty graphics. `--images off` uses placeholders and disables graphics. Local image paths resolve relative to the current file or the working directory for stdin. Remote images remain placeholders.

Images are centered in the space left after the outline and any list or quote indentation. Scrolling shows just the visible part of each image. The cursor and selection markers stay to its left. Selecting any number of rows of one image returns its Markdown reference once.

## Tests

```sh
cargo test --locked
cargo clippy --locked --all-targets -- -D warnings
cargo build --release --locked
python3 tests/terminal_smoke.py
python3 tests/browser_smoke.py
```

Set `MDR_BIN` to choose a binary for the optional end-to-end checks. Terminal tests use the Python standard library. Browser tests need Playwright and Chromium.

Run `kitty --session tests/selection.kitty-session` from the project root for a two-view demo with live selection output. Use `mdr --watch demo.md` to monitor an open reader. Add `--html` to launch a browser session too.

[OCR experiments](experiments/ocr/README.md) live separately from the reader.
