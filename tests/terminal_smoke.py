"""Exercise the installed terminal protocol through a real PTY, with stdlib only."""
from base64 import b64decode
from contextlib import contextmanager
import fcntl
import json
import os
from pathlib import Path
import pty
import re
import select
import signal
import struct
import subprocess
from tempfile import TemporaryDirectory
import termios
import time

ROOT = Path(__file__).resolve().parents[1]
BIN = os.environ.get("MDR_BIN", str(ROOT / "target/release/mdr"))


def query(*args):
    return json.loads(subprocess.check_output([BIN, *args]))


def mouse(button, x, y, up=False):
    return f"\033[<{button};{x};{y}{'m' if up else 'M'}".encode()


@contextmanager
def reader(path, *args, report_column=None, state=None, hangup=False, exit_key=b"q", activation=None):
    master, slave = pty.openpty()
    fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack("HHHH", 10, 50, 500, 200))
    original = termios.tcgetattr(slave)
    env = os.environ.copy()
    isolated = TemporaryDirectory()
    env["XDG_STATE_HOME"] = str(state or isolated.name)
    env.pop("KITTY_WINDOW_ID", None)
    if activation:
        env.update(KITTY_WINDOW_ID="1", KITTY_PID=str(os.getpid()), MDR_KITTY_ACTIVATION="1",
                   WAYLAND_DISPLAY="test-display")
    env["TERM"] = "xterm-kitty" if report_column is not None else "xterm-256color"
    process = subprocess.Popen([BIN, path, *args], stdin=slave, stdout=slave, stderr=slave, env=env)
    buf = bytearray()

    def frame(keys=b"", marker=b"\033[10;1H"):
        buf.clear()
        if keys:
            os.write(master, keys)
        deadline = time.monotonic()+4
        reported = False
        activated = False
        while time.monotonic() < deadline:
            if select.select([master], [], [], 0.01)[0]:
                buf.extend(os.read(master, 65536))
                if not reported and b"\033[6n" in buf:
                    assert report_column is not None
                    os.write(master, f"\033[1;{report_column}R".encode())
                    reported = True
                if activation and not activated:
                    request = re.search(rb"\033]1337;SetUserVar=mdr_activation=([^\x07]+)\x07", buf)
                    if request:
                        activation(process.pid, b64decode(request[1]).decode())
                        activated = True
            elif marker in buf:
                break
            elif process.poll() is not None:
                break
        assert marker in buf, (process.poll(), buf[-300:])
        return bytes(buf)

    try:
        first = frame()
        assert b"\033[?1049h" in first
        assert (b"\033[?1006h" in first) == ("--no-mouse" not in args)
        frame.first = first
        yield frame
        if hangup:
            os.close(master)
            master = None
            assert process.wait(timeout=3) == 0
            return
        last = frame(exit_key, b"\033[?1049l")
        assert b"\033[?25h" in last
        assert b"\033[?2004l" in last
        assert (b"\033[?1006l" in last) == ("--no-mouse" not in args)
        assert process.wait(timeout=3) == 0
        assert termios.tcgetattr(slave) == original
    finally:
        if process.poll() is None:
            process.kill()
            process.wait()
        if master is not None:
            os.close(master)
        os.close(slave)
        isolated.cleanup()


def check_shutdown(temp):
    """A window close can revoke the PTY without ever delivering SIGHUP."""
    root = Path(temp)
    doc = root / "shutdown.md"
    doc.write_text("# Window\n\nsecond\n\nthird")
    # Never launch a desktop browser from the combined watch/HTML test.
    for name in ("xdg-open", "open"):
        opener = root / name
        opener.write_text("#!/bin/sh\nexit 0\n")
        opener.chmod(0o700)

    def acquire_terminal():
        fcntl.ioctl(0, termios.TIOCSCTTY, 0)

    def exercise(*args, controlling=False, probe=False, partial=False, split=False, stop=None):
        master, slave = pty.openpty()
        fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack("HHHH", 10, 50, 500, 200))
        writer, stdin = pty.openpty() if split else (master, slave)
        original = termios.tcgetattr(stdin)
        env = dict(os.environ, TERM="xterm-kitty" if probe else "xterm-256color",
                   XDG_STATE_HOME=str(root / "shutdown-state"), PATH=f"{root}:{os.environ['PATH']}")
        env.pop("KITTY_WINDOW_ID", None)
        proc = subprocess.Popen([BIN, doc, *args], stdin=stdin, stdout=slave, stderr=slave,
                                env=env, start_new_session=True,
                                preexec_fn=acquire_terminal if controlling else None)

        def wait_for(marker):
            buf = bytearray()
            deadline = time.monotonic() + 3
            while marker not in buf:
                assert proc.poll() is None and time.monotonic() < deadline, (args, buf[-300:])
                if select.select([master], [], [], 0.05)[0]:
                    buf.extend(os.read(master, 65536))

        try:
            if probe:
                wait_for(b"\033[6n")  # Close before Kitty answers the cursor query.
            elif "--no-open" in args:
                wait_for(b"http://127.0.0.1:")
            elif "--watch" in args:
                wait_for("实时选区".encode())
            else:
                wait_for(b"\033[1;1H\033[?25h")
                os.write(writer, b"jj")
                wait_for(b"\033[3;1H\033[?25h")
            if partial:
                # A timed event poll may still block inside the parser while
                # the terminal stays open and the mouse report is incomplete.
                os.write(writer, b"\033[<0;")
                time.sleep(0.025)
            if stop == "q":
                os.write(writer, b"q")
            elif stop:
                proc.send_signal(stop)
            else:
                os.close(master)
                master = None
            assert proc.wait(timeout=1.5) == 0, (args, controlling, probe, partial, stop)
            if master is not None or split:
                assert termios.tcgetattr(stdin) == original
            assert not list((root / "mdr").glob("*.sock"))
        finally:
            if proc.poll() is None:
                proc.kill()
            proc.wait(timeout=3)
            if master is not None:
                os.close(master)
            os.close(slave)
            if split:
                os.close(writer)
                os.close(stdin)

    for controlling in (False, True):
        exercise(controlling=controlling)
        [record] = (root / "shutdown-state/mdr/progress").glob("*.json")
        assert json.loads(record.read_bytes())["location"]["block"] == 1
        record.unlink()
        exercise(controlling=controlling, probe=True)
        exercise("--watch", controlling=controlling)
        exercise("--watch", "--html", controlling=controlling)
        exercise("--html", "--no-open", controlling=controlling)
    for sig in (signal.SIGHUP, signal.SIGTERM):
        exercise("--no-progress", stop=sig)
        exercise("--no-progress", partial=True, stop=sig)
    exercise("--watch", partial=True, stop=signal.SIGTERM)
    exercise("--no-progress", split=True)
    exercise(probe=True, stop=signal.SIGTERM)
    exercise("--watch", "--html", stop="q")


def check_progress(temp):
    path = Path(temp) / "resume.md"
    state = Path(temp) / "state"
    doc = "# One\n\n" + "\n\n".join(f"paragraph-{i:03d}" for i in range(50)) + "\n\n# Two\n\nfinish"
    path.write_text(doc)
    with reader(path, state=state) as frame:
        frame(b"j" * 42 + b"ll")
        outline = frame(b"t")
        assert b"> One" in outline and b"paragraph-020" in outline
        assert b"paragraph-019" not in outline and b"paragraph-000" not in outline
        assert b"finish" in frame(b"j")
        frame(b"t")
        frame(b"VG")  # A selection to the end is not a new reading location.
    [record] = (state / "mdr/progress").glob("*.json")
    saved = record.read_bytes()
    assert b"paragraph" not in saved and b"resume.md" not in saved
    with reader(path, state=state) as frame:
        assert b"\033[9;3H\033[?25h" in frame.first
        frame(b"v")
        pos = query("--selection")
        assert (pos["first_block"], pos["text"]) == (21, "r"), pos
    with reader(path, "--no-progress", state=state) as frame:
        assert b"paragraph-000" in frame.first
        frame(b"G")
    env = dict(os.environ, XDG_STATE_HOME=str(state))
    for flags in [[], ["--plain"]]:
        printed = subprocess.check_output([BIN, *flags, path], env=env)
        assert b"paragraph-000" in printed and b"finish" in printed
    assert record.read_bytes() == saved
    path.write_text("# Preface\n\nnew paragraph\n\n" + doc)
    with reader(path, state=state) as frame:
        frame(b"V")
        assert query("--selection")["text"] == "paragraph-020"
        frame(b"\033")
        frame(b"gg")
    with reader(path, state=state) as frame:
        assert b"Preface" in frame.first
        frame(b"jj")
        deadline = time.monotonic() + 3
        while json.loads(record.read_bytes())["location"]["block"] != 1:
            assert time.monotonic() < deadline, "no periodic save"
            time.sleep(0.05)
        frame(b"jj")
    assert json.loads(record.read_bytes())["location"]["block"] == 2
    # A newer window wins even when an idle older one quits later.
    with reader(path, state=state) as frame:
        frame(b"jj")
        with reader(path, state=state) as newer:
            newer(b"G")
    with reader(path, state=state) as frame:
        assert b"finish" in frame.first
    record.write_text("{")
    with reader(path, state=state) as frame:
        assert b"Preface" in frame.first
        frame(b"jj")
    assert json.loads(record.read_bytes())["location"]["block"] == 1
    # The destination's own record is used only for links without a target.
    book = Path(temp) / "shelf.md"
    book.write_text("[continue](resume.md)\n\n[start](resume.md#preface)")
    with reader(book, state=state) as frame:
        frame(b"\rV")
        assert query("--selection")["text"] == "new paragraph"
        frame(b"\033")
        frame(b"jj\x0f")
        assert json.loads(record.read_bytes())["location"]["block"] == 2
        frame(b"jj\rV")
        assert query("--selection")["text"] == "Preface"
    # If the state directory is unavailable, the book remains readable.
    with reader(path, state=record) as frame:
        assert b"Preface" in frame.first
        frame(b"jj")


def check_image_scroll(temp):
    # The 50x10 PTY has nine content rows. At 10x20 px per cell waves.png
    # fills 48x8 cells, leaving a one-column gutter on each side.
    path = Path(temp) / "scroll.md"
    picture = f"![waves]({ROOT / 'waves.png'})"
    path.write_text("before\n" * 9 + picture + "\nafter" * 9)
    placement = re.compile(rb"\033\[(\d+);2H\033_Ga=p,i=(\d+),p=1,y=(\d+),h=(\d+),c=48,r=(\d+),C=1")
    with reader(path, "--images", "kitty") as frame:
        assert b"\033_Ga=t" not in frame.first
        frame(b"j" * 8, b"\033[9;1H\033[?25h")
        image_id = None
        # Check the bottom crop as the picture enters, then the top crop as
        # it leaves. Only the first visible row should require a PNG upload.
        for step in range(1, 17):
            out = frame(b"j")
            assert out.count(b"\033_Ga=t") == (step == 1)
            match = placement.search(out)
            assert match, out[-320:]
            screen, ident, top, height, rows = map(int, match.groups())
            if step == 1:
                image_id = ident
            assert ident == image_id
            assert screen == max(1, 10 - step)
            assert top == max(0, step - 9) * 20
            assert rows == min(step, 8, 17 - step) and height == rows * 20
            assert b"\033[9;1H\033[?25h" in out
        out = frame(b"j")
        assert f"\033_Ga=d,d=I,i={image_id},".encode() in out
        assert b"\033_Ga=p" not in out


def check_formula_center(temp):
    path = Path(temp) / "math.md"
    formula = r"$$\sqrt[3]{x}$$"
    path.write_text("# Math\n\n" + formula)
    placement = re.compile(rb"\033\[3;(\d+)H\033_Ga=p,[^\033]*,c=(\d+),r=")
    with reader(path, "--images", "kitty") as frame:
        # Opening the outline takes 19 of the 50 terminal columns.
        for output, sidebar in [(frame.first, 0), (frame(b"t"), 19), (frame(b"t"), 0)]:
            match = placement.search(output)
            assert match, output[-320:]
            column, width = map(int, match.groups())
            left = column - 1 - sidebar
            right = 50 - (column - 1 + width)
            assert min(left, right) > 0 and abs(left - right) <= 1
        frame(b"jjV")
        assert query("--selection")["text"] == formula


def check_math_text(temp):
    path = Path(temp) / "math-text.md"
    source = r"前$\mathcal X$后 $e^{i\pi} + 1 = 0$ 和 $\mathcal F_{\theta}$"
    path.write_text(source)
    with reader(path, "--images", "off", report_column=5) as frame:
        out = frame.first
        assert out.count(b"\033[6n") == 1 and b"\033_G" not in out
        assert "\033]66;w=2;𝒳\033\\".encode() in out
        assert "\033]66;n=2:d=3;π\033\\".encode() in out
        assert "\033]66;n=2:d=3:v=1;θ\033\\".encode() in out
        assert b"^{" not in out and b"_{" not in out
        # Both cells of the calligraphic letter have the same hit target.
        frame(mouse(0, 3, 1) + mouse(32, 4, 1) + mouse(0, 4, 1, True))
        assert query("--selection")["text"] == "𝒳"
        frame(mouse(0, 4, 1) + mouse(32, 5, 1) + mouse(0, 5, 1, True))
        assert query("--selection")["text"] == "𝒳后"
        frame(mouse(0, 9, 1) + mouse(32, 10, 1) + mouse(0, 10, 1, True))
        assert query("--selection")["text"] == "iπ"
        frame(b"\033")
        frame(b"ggV")
        selected = query("--selection", "--context")
        assert selected["text"] == "前𝒳后 e^{iπ} + 1 = 0 和 ℱ_{θ}", selected
        assert selected["markdown"] == source
    for column in (None, 1, 3):
        with reader(path, "--images", "kitty", report_column=column) as frame:
            # Plain PTY, Kitty without the extension, and width-only support.
            out = frame.first.split(b"\033[6n")[-1]
            assert b"\033]66;" not in out and b"\033_G" not in out
            assert "e^{iπ} + 1 = 0".encode() in out and "𝒳".encode() in out
    with reader(path, "--no-style", report_column=5) as frame:
        assert b"\033]66;" not in frame.first and b"\033[6n" not in frame.first


def check_yank(temp):
    path = Path(temp) / "copy.md"

    def yank(frame, keys, expected):
        out = frame(keys + b"y")
        writes = re.findall(rb"\x1b]52;c;([A-Za-z0-9+/=]*)\x1b\\", out)
        assert len(writes) == 1, out[-350:]
        actual = b64decode(writes[0], validate=True).decode()
        assert actual == expected, (actual, expected)
        assert query("--selection") is None

    raw = r"前$\mathcal X$后 $e^{i\pi} + 1 = 0$"
    path.write_text(raw)
    with reader(path, "--images", "off", report_column=5) as frame:
        assert b"\033]52;" not in frame.first + frame(b"y")
        frame(b"V")
        live = query("--selection")
        assert live["text"] == "前𝒳后 e^{iπ} + 1 = 0"
        yank(frame, b"", raw)
        assert query("--selection", live["selection_id"]) is None
        yank(frame, b"lv", r"$\mathcal X$")
        yank(frame, mouse(0, 10, 1) + mouse(32, 9, 1) + mouse(0, 9, 1, True), "iπ")
        yank(frame, b"0v$", raw)
    path.write_text(f"![波形图]({ROOT / 'waves.png'})\n\n" + r"$$\sqrt[3]{x}$$")
    for mode in ("kitty", "off"):
        with reader(path, "--images", mode) as frame:
            yank(frame, b"v", "波形图")
            if mode == "kitty":
                yank(frame, b"Gv", r"$$\sqrt[3]{x}$$")
            yank(frame, b"ggVG", "波形图\n\n" + r"$$\sqrt[3]{x}$$")
    path.write_text("![](private-path.jpg)")
    with reader(path) as frame:
        assert b"\033]52;" not in frame(b"Vy")
        assert query("--selection")["text"] == "![](private-path.jpg)"


def check(temp):
    path = Path(temp) / "search.md"
    path.write_text("start\n\n" + "padding\n\n" * 250 + "甲 **中文** hit HIT\n\nend")
    with reader(path, "--images", "off") as frame:
        assert b"\033[?2004h" in frame.first
        assert b"/" in frame(b"/")
        # Pasted motion keys and newlines must never launch/quit the reader.
        assert b"qO ?" in frame(b"\033[200~qO\n?\033[201~")
        frame(b"\033")
        result = frame("/中文\r".encode())
        assert b"[1/1]" in result and b"48;2;255;207;99m" in result
        assert query("--selection") is None
        frame(b"vl")
        assert query("--selection")["text"] == "中文"
        frame(b"\033")
        assert b"[1/2]" in frame(b"/hit\r")
        assert b"[2/2]" in frame(b"n")
        assert b"[1/2]" in frame(b"N")
        assert b"Not found" in frame(b"/qO\r")
        frame(b"v")
        assert query("--selection")["text"] == "h"
    assert not query("--sessions")
    path = Path(temp) / "mouse.md"
    path.write_text("你👩‍💻好 hello\n\n[链接](#end)\n\n" +
                    "\n\n".join(f"line {i}" for i in range(200)) + "\n\n## 完成 {#end}")
    with reader(path, "--images", "off") as frame:
        sid = query("--sessions")[0]["session_id"]
        frame(mouse(0, 1, 1))
        frame(mouse(32, 4, 1))
        a = query("--selection", sid, "--context")
        assert a["text"] == "你👩‍💻" and a["markdown"] == "你👩‍💻好 hello", a
        frame(mouse(0, 6, 1, True))
        assert query("--selection", a["selection_id"]) is None
        assert query("--selection")["text"] == "你👩‍💻好"
        frame(mouse(0, 6, 1) + mouse(32, 1, 1) + mouse(0, 1, 1, True))
        assert query("--selection")["text"] == "你👩‍💻好"
        frame(mouse(2, 1, 2))
        assert query("--selection") is None
        frame(mouse(0, 5, 1) + mouse(0, 5, 1, True))
        frame(b"v")
        assert query("--selection")["text"] == "好"
        frame(b"\033")
        frame(mouse(0, 1, 3))
        assert "完成".encode() in frame(mouse(0, 1, 3, True))
        assert "链接".encode() in frame(mouse(2, 1, 1))
        assert "你".encode() not in frame(mouse(65, 1, 1))
        assert "你".encode() in frame(mouse(64, 1, 1))
        frame(b"ggVG")
        a = query("--selection", "--context")
        assert a["first_block"] == 0 and a["last_block"] == 202
        assert a["markdown"] == path.read_text()
        assert "line 160" in a["text"]
    assert not query("--sessions")
    with reader(path, "--no-mouse") as frame:
        frame(b"vl")
        assert query("--selection")["text"] == "你👩‍💻"
        with reader(path, "--watch", "--no-mouse") as monitor:
            assert "你👩‍💻".encode() in monitor.first
            frame(b"l")
            assert "你👩‍💻好".encode() in monitor()
    path = Path(temp) / "table.md"
    table = ("| 名称 | 数量 | 说明 |\n| :-- | --: | :-- |\n"
             "| [跳转](#end) | 326 | **开发** 👩‍💻 $x^2$ |\n"
             "| 终点 | | hello world |")
    path.write_text(table + "\n\n## 到达 {#end}\n")
    with reader(path, "--images", "off") as frame:
        frame(mouse(0, 2, 3) + mouse(0, 2, 3, True))
        frame(b"V")
        assert query("--selection")["text"] == "到达"
        frame(b"\033")
        frame(b"\x7f")
        frame(b"ggVjjj")
        item = query("--selection", "--context")
        assert item["markdown"] == table, item
        assert item["text"] == "名称\t数量\t说明\n跳转\t326\t开发 👩‍💻 $x^2$\n终点\t\thello world", item
        frame(b"\033")
        frame(mouse(0, 9, 3) + mouse(32, 11, 3) + mouse(0, 11, 3, True))
        assert query("--selection")["text"] == "326"
    # Wrapping a long table cell must keep the underline and click target
    # across both spaces of the title, stopping after the link marker.
    book = Path(temp) / "book.md"
    book.write_text("# Book")
    path.write_text("|Title|N|\n|---|---|\n|[Effective Modern C++](book.md) · " + "more " * 8 + "|1|")
    with reader(path) as frame:
        assert b"Effective Modern C++" in frame.first
        for x in (10, 17):
            frame(mouse(0, x, 3))
            frame(mouse(0, x, 3, True))
            assert query("--sessions")[0]["document"] == str(book)
            frame(b"\x0f")
        frame(mouse(0, 22, 3))
        frame(mouse(0, 22, 3, True))
        assert query("--sessions")[0]["document"] == str(path)
    # A drag within one graphic row must not fire its link.
    path = Path(temp) / "linked-image.md"
    picture = f"![plot]({ROOT / 'waves.png'})"
    path.write_text(f"> [{picture}](#end)\n\n# End\n")
    for mode, y in [("kitty", 2), ("off", 1)]:
        with reader(path, "--images", mode) as frame:
            if mode == "kitty":
                for x in (3, 50):
                    frame(mouse(0, x, y) + mouse(0, x, y, True))
                    frame(b"V")
                    assert query("--selection")["first_block"] == 0
                    frame(b"\033")
            frame(mouse(0, 5, y) + mouse(32, 12, y) + mouse(0, 12, y, True))
            item = query("--selection")
            assert item["text"] == picture and item["first_block"] == 0
            frame(mouse(0, 5, y) + mouse(0, 5, y, True))
            frame(b"V")
            assert query("--selection")["text"] == "End"
    with reader(ROOT / "demo.md", "--images", "kitty") as frame:
        assert b"TOC" in frame(b"t")
        assert b"\033_Ga=t" in (frame(b"j") + frame(b"j"))
        frame(b"t")
        assert b"\033_Ga=t" in frame(b"G")
    path.write_text("# First\n\nalpha beta\n\n" + "body\n\n" * 30 + "## Last")
    with reader(path) as frame:
        frame(b"jjwbv")
        assert query("--selection")["text"] == "a"
        frame(b"\033")
        assert b"body" in frame(b"\x04")
        assert b"First" in frame(b"\x15")
        frame(b"tj\r")
        frame(b"V")
        assert query("--selection")["text"] == "Last"
        frame(b"\033")
        assert b"First" in frame(b"\x0f")
        assert b"Last" in frame(b"\t")
    assert not query("--sessions")


if __name__ == "__main__":
    with TemporaryDirectory() as temp:
        os.environ["XDG_RUNTIME_DIR"] = temp
        check_shutdown(temp)
        check_progress(temp)
        check_image_scroll(temp)
        check_formula_center(temp)
        check_math_text(temp)
        check_yank(temp)
        check(temp)
    print("Terminal mouse, selection, graphics and restore checks passed.")
