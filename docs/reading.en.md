# Reading in the terminal and browser

[mdr](../README.en.md) · [简体中文](reading.md)

```sh
mdr demo.md
mdr demo.md --no-mouse    # Use the terminal's own mouse controls
mdr demo.md --html        # Open a browser
mdr demo.md --plain       # Print and exit
echo 'Inline math $x_i^2$' | mdr -
```

## Terminal shortcuts

| Keys | Action |
| --- | --- |
| `j` / `k`, arrows | Move down or up one row, including within images |
| `h` / `l` | Move left or right |
| `v` or `V`, then `y` | Select characters or lines and copy to the system clipboard |
| `w` / `b` | Next or previous word start, including across lines |
| `0` / `$` | Start or end of line |
| `[` / `]` | Previous or next heading |
| `t` | Toggle the outline with the current heading highlighted and the current passage in view |
| `O` | Open the current or previewed block in the browser |
| Enter / Shift-Tab | Follow a link or cycle through links in the current block |
| Ctrl-O or Backspace | Go back |
| Tab or Ctrl-I | Go forward, or cycle links if there is no forward history |
| `gg` / `G` | Top or bottom of the document |
| Page Up or Ctrl-B / Page Down, Ctrl-F or Space | Page up or down |
| Ctrl-U / Ctrl-D | Scroll half a page up or down |
| `q` or Ctrl-C | Quit and restore the terminal |

### Outline and preview

The preview starts at the cursor. Moving through the outline with `j/k`, arrows, the wheel, paging keys or `gg/G` previews the start of a chapter. Click a heading or press Enter to jump. Esc, `q` or `t` returns to the original location and selection. Narrow windows show the outline alone.

Press `O` to open the current passage or outline preview in a separate browser reader. It keeps a snapshot of the file and its own [selection](selections.en.md). You can switch books or quit the terminal and keep reading in the browser.

Pressing `O` again on the same document reuses the running browser reader. It shuts down about six seconds after the last tab closes, allowing time to refresh the page.

### Mouse

Full-screen mode uses SGR mouse reporting. Scroll the wheel to move three lines per step. Click to position the cursor or follow a link. Drag to select text and scroll while dragging to extend the selection. Right-click to clear the selection or go back if nothing is selected. Use `--no-mouse` for the terminal's native selection and context menu.

## Browser

Run `mdr demo.md --html` to open the browser and return to the shell. You can close the terminal. The local server exits a few seconds after you close the last reader tab.

Use `--html --no-open` to print the local URL and keep the server in the foreground. Press Ctrl-C to stop it.

The width button next to the theme switch opens **阅读宽度**. Choose standard (33 em), wide (41 em), or full width. The slider adjusts the column from 24 to 60 em, with full width at the far right. One em equals the body text size. The reader remembers your choice across books and restarts.

The outline starts closed. Press `t` or click the sidebar button at the top left to toggle it. Click an arrow to fold or expand a section, or a heading to jump to it. On narrow screens, selecting a heading or pressing Esc closes the outline.

Use the browser's Back and Forward controls to revisit a passage. Press `gg` or `G` to jump to the beginning or end. Browser search covers only the parts currently loaded. Use `ggVG` and Ctrl-C to copy the entire document.

## Links

An underlined link jumps within the document. **→** opens another Markdown file. **↗** opens HTTP, HTTPS, or mail links in the system's default application. Press Shift-Tab to inspect a link's address before pressing Enter.

Relative links open `.md` and `.markdown` files under the starting file's directory. Each document loads when you follow its link and has its own outline and image paths. For example, [the installation section](../README.en.md#install) links to a heading in another file.

Headings get lowercase IDs with spaces replaced by hyphens. Give a heading or paragraph an explicit ID with `{#id}`. For example, `[Example 1](#ex-1)` jumps to `**Example 1.** Text. {#ex-1}`. Only headings appear in the outline. Duplicate IDs get numeric suffixes.

An empty `<a id="ex-1"></a>` or `<a name="ex-1"></a>` at the start of a paragraph targets that paragraph. On its own, it targets the next block.

Pair `Text[^source]` with a separate paragraph starting with `[^source]:`. Follow the superscript to the note and the number in brackets back to its first reference. Notes are numbered in order of first use.

## Reading progress

Run `mdr --no-progress book.md` or `mdr --html --no-progress book.md` to start at the beginning and leave your saved position alone. Standard input and plain output always bypass progress.

The terminal and browser share one reading position per file. The most recent reading movement wins, even if another window saves later. Each window stays at its own position until you reopen the file.

Each reader saves at most twice per second and flushes pending changes when you switch files, leave the page or quit. Opening a file, previewing a chapter or extending a selection leaves the saved position alone. Explicit anchors, history navigation and the block requested by `O` take precedence.

The reader tracks a block and an offset within it. It uses fingerprints of the passage, its neighbors and heading to find the passage again after edits. The terminal also remembers the logical line, column and cursor row on screen. Resuming across views or after edits is approximate. Renaming or moving a file starts a new record because the key comes from its canonical path.

Each file has a JSON record under `$XDG_STATE_HOME/mdr/progress/`, normally `~/.local/state/mdr/progress/`. It stores no literal filename, path, text or selection.

## Plain output

Stdin, redirected output, and `--plain` produce a continuous printout. Use `--no-style` to disable body styling and OSC 8 links.
