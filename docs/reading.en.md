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
| `/` / `?` | Search forward or backward, then press Enter to jump |
| `n` / `N` | Repeat the search in the same or opposite direction |
| `O` | Open the current or previewed passage in the browser and exit the pager |
| Enter / Shift-Tab | Follow a link or cycle through links in the current block |
| Ctrl-O or Backspace | Go back |
| Tab or Ctrl-I | Go forward, or cycle links if there is no forward history |
| `gg` / `G` | Top or bottom of the document |
| Page Up or Ctrl-B / Page Down, Ctrl-F or Space | Page up or down |
| Ctrl-U / Ctrl-D | Scroll half a page up or down |
| `q` or Ctrl-C | Quit and restore the terminal |

### Search

Both views search the entire current document, including passages you haven't visited. Type `/word` and press Enter to search forward from your position. Use `?` to search backward. Each occurrence has a number. Results wrap around. Esc cancels editing or clears the highlight. You can still use `n` and `N` to continue searching.

Search treats the query as literal text, ignores case and treats runs of whitespace as a single space. Matches can cross lines and inline formatting within one block. The maximum query size is 512 UTF-8 bytes. Search link labels, image descriptions and the original TeX for formulas. A match inside a formula or image points to the whole object.

In the terminal you can paste, edit with arrows, Home, End and Backspace, or recall the previous query with ↑. A search highlight is independent of your [live selection](selections.en.md). Searching in `v` or `V` mode extends the selection to the match.

### Outline and preview

The preview starts at the cursor. Moving through the outline with `j/k`, arrows, the wheel, paging keys or `gg/G` previews the start of a chapter. Click a heading or press Enter to jump. Esc, `q` or `t` returns to the original location and selection. Narrow windows show the outline alone.

### Switch to the browser

Press `O` to open the current passage or outline preview in your browser. The pager saves pending progress, restores the terminal and exits. If the opener fails to start or reports an error within half a second, the pager keeps your place and selection. Some launchers stay open for the lifetime of the browser. The pager waits up to half a second and cannot report later errors.

The browser service runs independently with its own snapshot and [selection](selections.en.md). It shuts down about six seconds after the last tab closes, allowing time to refresh the page.

#### Kitty on Wayland

mdr passes an existing `XDG_ACTIVATION_TOKEN` to the browser opener. On Linux, Kitty can request a fresh token when you press `O` through an optional [watcher](../integrations/kitty/mdr.py). To enable it, run this command from the repository root.

```sh
install -Dm644 integrations/kitty/mdr.py ~/.config/kitty/mdr.py
```

Add the following lines to `~/.config/kitty/kitty.conf` and restart Kitty.

```conf
watcher mdr.py
env MDR_KITTY_ACTIVATION=1
```

The watcher responds only to a foreground `mdr` process in the focused window. It uses Kitty's own Python runtime and requires no remote control. If the token is unavailable, the page still opens. The browser and the [Wayland compositor](https://wayland.app/protocols/xdg-activation-v1) decide whether focus moves. Remove the two lines and restart Kitty to disable the watcher.

### Mouse

Full-screen mode uses SGR mouse reporting. Scroll the wheel to move three lines per step. Click to position the cursor or follow a link. Drag to select text and scroll while dragging to extend the selection. Right-click to clear the selection or go back if nothing is selected. Use `--no-mouse` for the terminal's native selection and context menu.

## Browser

Run `mdr demo.md --html` to open the browser and return to the shell. You can close the terminal. The local server exits a few seconds after you close the last reader tab.

Use `--html --no-open` to print the local URL and keep the server in the foreground. Press Ctrl-C to stop it.

The width button next to the theme switch opens **阅读宽度**. Choose standard (33 em), wide (41 em), or full width. The slider adjusts the column from 24 to 60 em, with full width at the far right. One em equals the body text size. The reader remembers your choice across books and restarts.

The outline starts closed. Press `t` or click the sidebar button at the top left to toggle it. Click an arrow to fold or expand a section, or a heading to jump to it. On narrow screens, selecting a heading or pressing Esc closes the outline.

Click the magnifying glass or press `/`, `?`, Ctrl-F or Cmd-F for [full-document search](#search). Press Enter to jump. Use `n`, `N` or the arrow buttons to move between matches. The browser's native Find menu item covers only the loaded sections.

Use the browser's Back and Forward controls to revisit a passage. Press `gg` or `G` to jump to the beginning or end. Use `ggVG` and Ctrl-C to copy the entire document.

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
