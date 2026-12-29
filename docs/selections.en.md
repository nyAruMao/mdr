# Copying and live selections

[mdr](../README.en.md) · [简体中文](selections.md)

Press `v` to select characters and use `h/j/k/l` or arrow keys to extend the range. Press `V` for lines in the terminal or Markdown blocks in the browser. Use `o` to swap endpoints and Esc to clear the selection. Both views support dragging. Resizing the terminal clears the selection.

## Copy to the clipboard

Press `y` after selecting with the keyboard or mouse to copy and leave visual mode. The browser also has a Copy button in the footer. Use `ggVGy` to copy the document.

- Text omits soft wraps and link indicators. Complete formulas retain the original TeX and delimiters, such as `$e^{i\pi} + 1 = 0$`. Selecting just the exponent copies `iπ`.
- Selecting any row of a graphical terminal formula copies the entire formula. Illustrations contribute only their alt text. Images without descriptions are skipped. An empty result leaves the clipboard untouched.
- The terminal writes to the system clipboard via [OSC 52](https://sw.kovidgoyal.net/kitty/clipboard/). Kitty [allows writes by default](https://sw.kovidgoyal.net/kitty/conf/#opt-kitty.clipboard_control). Other terminals or multiplexers may block the request. The status bar can only confirm that the request was sent. The browser needs permission to write to the clipboard.

## Read a selection from another terminal

Open `mdr demo.md` and select a passage. Leave it highlighted and run one of these commands in another terminal.

```sh
mdr --selection             # Print the current selection as JSON
mdr --selection --context   # Include the surrounding Markdown blocks
mdr --watch demo.md         # Follow changes until you press q
mdr --sessions              # List readers and IDs without selected text
```

With multiple readers open, specify an ID from `mdr --sessions`, the terminal status bar or the browser header. Tabs on the same browser service share a session.

```sh
mdr --selection 8b327d51ac60      # Latest selection in this session
mdr --selection 8b327d51ac60:3    # Only this revision
```

Use a revision ID when passing a selection to another program. If the selection changes, the reader switches documents, or the session ends, the old ID returns JSON `null`.

## JSON fields

| Field | Meaning |
| --- | --- |
| `session_id`, `selection_id` | Reader session and exact selection revision |
| `document`, `view` | Document path and view (`terminal` or `html`) |
| `text` | Selected text without soft wraps or link indicators |
| `first_block`, `last_block` | First and last selected blocks, starting at 0 |
| `start_line`, `end_line` | Inclusive source lines of those blocks, starting at 1 |
| `markdown` | Complete source blocks, including unselected text, only with `--context` |

In `text`, terminal text formulas use Unicode. Graphical formulas and browser math use TeX. Images appear as Markdown references. See [rendering](rendering.en.md) for table and code selections.

## Python example

Use the CLI from Python to read each selection only if it still matches the listed revision.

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

## Local access

Clients use private Unix sockets under `$XDG_RUNTIME_DIR/mdr/` or a per-user temporary directory. They need local access as the same user. Browser selection updates send range endpoints and partial edge text, with a 4 MiB request limit. The reader resolves intervening blocks when a client requests the selection. Selections stay in memory and expire with the session.
