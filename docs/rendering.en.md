# Markdown rendering

[mdr](../README.en.md) · [简体中文](rendering.md)

Open [demo.md](../demo.md) with `mdr demo.md` or `mdr demo.md --html` to compare the two views. Both work offline and display raw HTML as text.

## Math

Use `$x_i^2$` or `\(x_i^2\)` inline and `$$…$$` or `\[…\]` for display math. The terminal centers each rendered display formula in the reading area. All rows of a Unicode formula move together, and selections omit the centering padding.

$$
\sum_{k=1}^{n} k = \frac{n(n+1)}{2}
$$

Both views parse TeX with math-core. The terminal uses the MathML structure to lay out selectable Unicode text, following [Codex TUI](https://github.com/openai/codex/blob/main/codex-rs/tui/src/markdown_render/math/render.rs). Inline math always uses text. Display math can align fractions, limits and matrices across multiple rows. Math inside code stays literal.

### Kitty graphics and text sizing

In full-screen Kitty, mdr checks for the [text sizing protocol](https://sw.kovidgoyal.net/kitty/text-sizing-protocol/). When available, it gives each script letter such as `\mathcal X` two columns without changing the surrounding text. It also raises or lowers scripts that lack a full Unicode equivalent, such as the `iπ` in `e^{i\pi}`. This works with `--images off`. Other terminals, plain output and `--no-style` use normal character widths and preserve grouping such as `e^{iπ}`.

Reading the full example with `mdr --selection` returns `e^{iπ}`. Selecting just the exponent returns `iπ`. Add `--context` for the Markdown block containing the original TeX.

Complex display math can use transparent PNGs rendered by latex-rust with STIX Two Math. Layout stays at 10 pt while output resolution follows the terminal cell height. In a `cases` cell, outer fractions use `\dfrac` by default. Use `\tfrac` for compact fractions. Unsupported input falls back to text or source.

### Browser math

mdr uses math-core to generate native MathML. The browser loads the bundled STIX Two Math font locally when it first lays out a formula, so delimiters stretch to fit matrices and piecewise functions. Wide formulas scroll horizontally within the page. Math works with `--images off` and requires no TeX Live or internet connection.

## Images

| Option | Terminal | Browser |
| --- | --- | --- |
| `--images auto` (default) | Show graphics in Kitty | Embed local images and render Mermaid |
| `--images kitty` | Force the [Kitty graphics protocol](https://sw.kovidgoyal.net/kitty/graphics-protocol/) | Same as auto |
| `--images off` | Use placeholders and text math | Hide images and show Mermaid source |

Local image paths resolve relative to the current file or the working directory for stdin. Remote images remain placeholders.

In the terminal, images are centered in the space left after the outline and any list or quote indentation. Scrolling shows just the visible part of each image. The cursor and selection markers stay to its left. Selecting any number of rows of one image returns its Markdown reference once.

## Mermaid

```mermaid
flowchart LR
    A[Open document] --> B[Build index] --> C[Render on demand]
```

The first visible Mermaid block loads the [bundled renderer](../src/web/vendor/README.md). A Web Worker produces static SVG. Click a diagram to select its source or use its source toggle to select a portion. Diagram links and scripts stay inactive. The terminal, `--images off`, syntax errors, and timeouts all show the source.

## Code blocks

Label a fence with `rust`, `python`, `sh` or another supported language for offline highlighting with syntect in both readers. Unlabelled or unknown languages, blocks over 64 KiB and lines over 2048 bytes use a single text color for the whole block. The terminal wraps long lines and shows the language at the top right when space permits. The browser scrolls long lines within the block. Selections omit the gutter and language label. Selecting a whole code block preserves source tabs.

## Tables

Both views support pipe tables, alignment, escaped pipes and explicit `<br>` breaks in cells. The terminal wraps cells independently, removes separator padding if needed and switches to one record at a time in very narrow windows. Table images appear as references. Wide browser tables scroll horizontally inside the page.

Full tables use tabs between cells and preserve TeX and explicit breaks in selections. Partial terminal selections follow the highlight. Use `--context` for the original Markdown.
