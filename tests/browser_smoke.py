"""Optional end-to-end check with Playwright and a locally installed Chromium."""

from base64 import b64encode
import os
from time import monotonic, sleep
from pathlib import Path
import shutil
from tempfile import TemporaryDirectory
from contextlib import contextmanager
import subprocess
import json
import signal
import sys
import runpy
from types import SimpleNamespace
from unittest.mock import patch

import terminal_smoke

from playwright.sync_api import sync_playwright

ROOT = Path(__file__).resolve().parents[1]
BIN = os.environ.get("MDR_BIN", str(ROOT / "target/release/mdr"))


def read_selection(identifier=None):
    return json.loads(subprocess.check_output([BIN, "--selection", *([identifier] if identifier else [])]))


@contextmanager
def reader(path, *args, state=None):
    isolated = TemporaryDirectory()
    env = dict(os.environ, XDG_STATE_HOME=str(state or isolated.name))
    proc = subprocess.Popen([BIN, "--html", "--no-open", *args, path],
                            stdout=subprocess.PIPE, text=True, env=env)
    try:
        url = proc.stdout.readline().strip()
        assert url.startswith("http://127.0.0.1:")
        sessions = json.loads(subprocess.check_output([BIN, "--sessions"]))
        sid = next(s["session_id"] for s in sessions if s["document"] == str(path))
        yield url, sid
    finally:
        proc.send_signal(signal.SIGINT)
        proc.wait(timeout=4)
        isolated.cleanup()


def kitty_activation(pid, request):
    # Exercise the real watcher and private peer credentials. Only the
    # compositor callback is simulated. No Kitty configuration is read.
    def issue(deliver):
        deliver("test-token")
        return True

    kitty = SimpleNamespace(run_with_activation_token=issue)
    with patch.dict(sys.modules, {"kitty.fast_data_types": kitty}):
        watcher = runpy.run_path(str(ROOT / "integrations/kitty/mdr.py"))["on_set_user_var"]
    child = SimpleNamespace(foreground_processes=[{"pid": pid}])
    window = SimpleNamespace(is_focused=True, child=child)
    watcher(SimpleNamespace(active_window=window), window,
            {"key": "mdr_activation", "value": request})


def check_terminal_launch(browser):
    # Capture the system opener argument instead of launching the desktop browser.
    root = Path(os.environ["XDG_RUNTIME_DIR"])
    doc = root / "launch.md"
    doc.write_text("# Start\n\n" + "alpha beta\n\n" * 130 + "## Destination\n\nlast")
    opened = root / "opened"
    opener = root / ("open" if sys.platform == "darwin" else "xdg-open")

    def url(index):
        deadline = monotonic() + 3
        while monotonic() < deadline:
            if opened.exists():
                urls = opened.read_text().splitlines()
                if len(urls) > index:
                    return urls[index]
            sleep(0.02)
        raise AssertionError("browser opener was not called")

    page = browser.new_page()
    page.set_default_timeout(3000)
    state = root / "launch-state"
    env = dict(PATH=f"{root}:{os.environ['PATH']}", XDG_ACTIVATION_TOKEN="test-token")
    # An opener that fails immediately must leave the CLI, selection and
    # terminal modes usable, with no new reader left in the background.
    opener.write_text("#!/bin/sh\nexit 7\n")
    opener.chmod(0o700)
    with patch.dict(os.environ, **env), terminal_smoke.reader(doc, "--no-progress") as frame:
        frame(b"jjwv")
        failure = frame(b"O")
        assert b"opener failed" in failure, failure[-150:]
        assert read_selection()["text"] == "b"
        assert len(terminal_smoke.query("--sessions")) == 1
        frame(b"\033")
    opener.write_text("""#!/bin/sh
test "$XDG_ACTIVATION_TOKEN" = "test-token" || exit 9
printf '%s\\n' "$1" >> "$XDG_RUNTIME_DIR/opened"
""")
    activation = {}
    if sys.platform == "linux":
        activation = dict(activation=kitty_activation, report_column=5)
    launch_env = dict(env, XDG_ACTIVATION_TOKEN="old-token") if activation else env
    with patch.dict(os.environ, **launch_env), terminal_smoke.reader(
            doc, state=state, exit_key=b"O", **activation) as frame:
        [terminal] = terminal_smoke.query("--sessions")
        sid = terminal["session_id"]
        frame(b"jjwv")
        assert read_selection(sid)["text"] == "b"
        assert b"TOC" in frame(b"tj")
    first = url(0)
    assert first.endswith("?block=131")
    [session] = terminal_smoke.query("--sessions")
    assert session["view"] == "html" and session["session_id"] != sid
    assert read_selection(sid) is None
    [record] = (state / "mdr/progress").glob("*.json")
    assert json.loads(record.read_bytes())["location"]["block"] == 1  # preview was not a movement
    page.goto(first)
    page.locator('.block.active[data-id="131"]').wait_for()
    page.keyboard.press("V")
    page.wait_for_selector("#identifier.live")
    web = page.locator("#identifier").get_attribute("data-session")
    assert web != sid and read_selection(web)["text"] == "Destination"
    # The browser stays available across a new CLI session and reload.
    page.reload()
    page.evaluate("() => keyQueue")
    with terminal_smoke.reader(doc, state=state) as frame:
        frame(b"v")
        assert len(terminal_smoke.query("--sessions")) == 2
        ambiguous = subprocess.run([BIN, "--selection"], capture_output=True, text=True)
        assert ambiguous.returncode == 1 and not ambiguous.stdout
        assert "Multiple readers open" in ambiguous.stderr
        frame(b"\033")
        frame(b"jj")
        page.keyboard.press("G")
        page.locator('.block.active[data-id="132"]').wait_for()
        page.evaluate("() => flushPosition()")
    assert json.loads(record.read_bytes())["location"]["block"] == 132
    assert page.request.get(first.split("?")[0] + "chunk/1").ok
    page.keyboard.press("V")
    page.wait_for_selector("#identifier.live")
    assert read_selection(web)["text"] == "last"

    # A late pagehide from the browser must also lose to newer terminal input.
    page.keyboard.press("Escape")
    page.keyboard.press("g")
    page.keyboard.press("g")
    page.locator('.block.active[data-id="0"]').wait_for()
    with terminal_smoke.reader(doc, state=state) as frame:
        frame(b"ggjj")
    page.evaluate("() => flushPosition()")
    assert json.loads(record.read_bytes())["location"]["block"] == 1

    # O on a linked document must keep its own snapshot and library boundary.
    nested = root / "nested"
    nested.mkdir()
    linked = nested / "other.md"
    linked.write_text("[back](../launch.md)\n\n" + "original\n\n" * 150)
    doc.write_text("[other](nested/other.md)")
    with patch.dict(os.environ, **env), terminal_smoke.reader(
            doc, "--no-progress", "--images", "off", exit_key=b"O") as frame:
        frame(b"\r")
        linked.write_text("edited")
        frame(b"G")
    other = url(1)
    assert other.endswith("?block=150")
    assert other.split("?")[0] != first.split("?")[0]
    tab = browser.new_page()
    tab.goto(other)
    tab.locator('.block.active[data-id="150"]').wait_for()
    assert tab.locator("article").get_attribute("data-progress") == "off"
    assert tab.locator("article").get_attribute("data-images") == "off"
    assert "original" in tab.request.get(other.split("?")[0] + "chunk/1").text()
    tab.reload()
    assert tab.locator(".filename").inner_text() == linked.name
    tab.evaluate("() => keyQueue")
    tab.keyboard.press("g")
    tab.keyboard.press("g")
    tab.locator('.block.active[data-id="0"]').wait_for()
    tab.locator("a[data-file]").click()
    tab.wait_for_url("**/doc/*/")
    assert tab.locator(".filename").inner_text() == doc.name
    # Stay idle longer than the shutdown grace period on a linked page.
    page.wait_for_timeout(8000)
    assert page.request.get(first.split("?")[0] + "chunk/2").ok
    assert tab.request.get(tab.url + "chunk/0").ok
    page.close()
    tab.close()
    deadline = monotonic() + 12
    while terminal_smoke.query("--sessions"):
        assert monotonic() < deadline, "detached reader outlived its last tab"
        sleep(0.1)

    # Exercise real mouse and keyboard input without contacting external sites.
    sample = (ROOT / "demo.md").read_text().splitlines()
    doc.write_text("See " + next(line for line in sample if line.startswith("[CommonMark"))
                   + "\n\n[local](file:///tmp/unavailable)")
    mouse = terminal_smoke.mouse
    with patch.dict(os.environ, **env), terminal_smoke.reader(doc) as frame:
        frame(b"\r")  # Enter on "See" must not launch the first external link.
        frame(mouse(0, 5, 1) + mouse(32, 14, 1) + mouse(0, 14, 1, True))
        assert read_selection()["text"] == "CommonMark"
        frame(b"\033")
        frame(mouse(0, 6, 1) + mouse(0, 6, 1, True))
        assert url(2) == "https://spec.commonmark.org/"
        frame(b"\r")
        assert url(3) == "https://spec.commonmark.org/"
        frame(b"\t\t\r")
        assert url(4) == "https://sw.kovidgoyal.net/kitty/graphics-protocol/"
        frame(mouse(0, 1, 3) + mouse(0, 1, 3, True))
        frame(b"\r")
    assert len(opened.read_text().splitlines()) == 5
    assert not json.loads(subprocess.check_output([BIN, "--sessions"]))


def check_html_launch(browser):
    root = Path(os.environ["XDG_RUNTIME_DIR"]) / "html-launch"
    root.mkdir()
    doc = root / "file with spaces.md"
    doc.write_text("# File\n\n" + "passage\n\n" * 130 + "Last")
    opener = root / ("open" if sys.platform == "darwin" else "xdg-open")
    opener.write_text("""#!/usr/bin/env python3
import os, sys
with open(os.path.join(os.environ['XDG_STATE_HOME'], 'urls'), 'a') as f:
    print(os.getsid(0) == os.getpid(), sys.argv[1], file=f)
""")
    opener.chmod(0o700)
    env = dict(os.environ, PATH=f"{root}:{os.environ['PATH']}", XDG_STATE_HOME=str(root))
    pages = []
    urls = []
    for path, source, title in [(doc, None, "File"), ("-", "# Piped", "Piped")]:
        # Completion checks both CLI exit and closure of inherited output pipes.
        result = subprocess.run([BIN, "--html", "--images", "off", path], input=source,
                                text=True, capture_output=True, check=True, timeout=4, env=env)
        url = result.stdout.strip()
        assert url.startswith("http://127.0.0.1:")
        urls.append(url)
        page = browser.new_page()
        page.set_default_timeout(4000)
        page.goto(url)
        pages.append(page)
        assert page.locator("article h1").inner_text() == title
        assert page.locator("article").get_attribute("data-tab") == "tab"
        assert page.locator("article").get_attribute("data-images") == "off"
        assert page.locator("article").get_attribute("data-progress") == ("on" if path == doc else "off")
    # A hangup can reach the opener before it has launched the browser.
    deadline = monotonic() + 3
    while monotonic() < deadline:
        if (root / "urls").exists() and len((root / "urls").read_text().splitlines()) == len(urls):
            break
        sleep(0.02)
    assert sorted((root / "urls").read_text().splitlines()) == sorted(f"True {url}" for url in urls)
    assert len(terminal_smoke.query("--sessions")) == 2
    page = pages[0]
    page.keyboard.press("G")
    page.locator('.block.active[data-id="131"]').wait_for()
    page.keyboard.press("V")
    page.wait_for_selector("#identifier.live")
    sid = page.locator("#identifier").get_attribute("data-session")
    assert read_selection(sid)["text"] == "Last"
    for page in pages:
        page.close()
    deadline = monotonic() + 12
    while terminal_smoke.query("--sessions"):
        assert monotonic() < deadline, "--html reader outlived its last tab"
        sleep(0.1)


def check_search(browser):
    doc = Path(os.environ["XDG_RUNTIME_DIR"]) / "find.md"
    doc.write_text("# 起点\n\n" + "paragraph\n\n" * 1600 +
                   "👩‍💻甲 **中文**[书](https://example.org/hidden-target) hit HIT\n\n" +
                   "题目 $x^2$ ![说明文字](absent.png) 后文\n\n" +
                   "|名称|链接|\n|---|---|\n|item|末尾 HIT|\n\n" +
                   "~~~rs\n" + "let a = 1;\n" * 125 + "let end = \"TallNeedle\";\n~~~")
    with reader(doc, "--images", "off") as (url, sid):
        page = browser.new_page(viewport={"width": 1050, "height": 660})
        page.set_default_timeout(4500)
        requests, errors = [], []
        page.on("pageerror", lambda e: errors.append(str(e)))
        page.on("request", lambda r: requests.append(r.url))
        page.goto(url)
        page.evaluate("() => keyQueue")
        assert page.locator('.block[data-id="1601"]').count() == 0

        def find(query, key="/"):
            page.keyboard.press(key)
            page.locator("#find-query:focus").fill(query)
            page.keyboard.press("Enter")
            page.evaluate("() => keyQueue")

        def count(n):
            page.wait_for_function("n => document.getElementById('find-count').textContent === n", arg=n)

        def marked():
            return page.evaluate("() => [...CSS.highlights.get('found')][0].toString()")

        def active():
            return int(page.locator(".block.active").get_attribute("data-id"))

        find("中文书", "Control+f")
        count("1 / 1")
        assert active() == 1601 and marked() == "中文书"
        assert page.locator(".block").count() < 400
        assert not any(q.endswith("chunk/15") for q in requests)
        assert read_selection(sid) is None
        assert not page.evaluate("() => !!getSelection().toString()")
        page.locator('.block[data-id="1599"]').wait_for(state="attached")
        assert page.evaluate("() => currentVisible()")
        # Revisiting a previously evicted chunk restores the highlight
        # without taking focus or making the old hit a live selection.
        page.keyboard.press("g")
        page.keyboard.press("g")
        page.locator('.block.active[data-id="0"]').wait_for()
        page.locator('.block[data-id="1601"]').wait_for(state="detached")
        page.keyboard.press("Backspace")
        page.locator('.block.active[data-id="1601"]').wait_for()
        assert marked() == "中文书"
        page.keyboard.press("n")
        page.evaluate("() => keyQueue")
        page.keyboard.press("v")
        page.wait_for_selector("#identifier.live")
        assert read_selection(sid)["text"] == "中"
        page.keyboard.press("Escape")
        page.keyboard.press("Escape")
        assert page.locator("#find-bar").is_hidden()
        assert not page.evaluate("() => CSS.highlights.has('found')")
        page.keyboard.press("Backspace")
        page.locator('.block.active[data-id="0"]').wait_for()
        find("hit")
        count("1 / 3")
        assert marked() == "hit" and read_selection(sid) is None
        page.keyboard.press("n")
        count("2 / 3")
        assert marked() == "HIT" and active() == 1601
        page.keyboard.press("Enter")
        count("3 / 3")
        assert active() == 1603 and marked() == "HIT"
        page.keyboard.press("n")
        count("1 / 3")
        page.keyboard.press("N")
        count("3 / 3")
        page.keyboard.press("Shift+Enter")
        count("2 / 3")
        page.locator("#find-next").click()
        count("3 / 3")
        page.locator("#find-prev").click()
        count("2 / 3")
        page.locator("#find-close").click()
        page.keyboard.press("g")
        page.keyboard.press("g")
        page.locator('.block.active[data-id="0"]').wait_for()
        find("HIT", "?")
        count("3 / 3")
        page.keyboard.press("n")
        count("2 / 3")
        find("hidden-target")
        count("无结果")
        assert active() == 1601 and read_selection(sid) is None
        find("x^2")
        assert page.locator(".formula.found-object").count() == 1
        find("说明文字")
        assert page.locator("[data-alt].found-object").count() == 1
        find("后文")
        assert active() == 1602 and marked() == "后文"
        find("TallNeedle")
        assert active() == 1604 and marked() == "TallNeedle"
        y = page.evaluate("() => [...CSS.highlights.get('found')][0].getBoundingClientRect().top")
        assert 70 < y < 580, y
        page.keyboard.press("Escape")
        page.set_viewport_size({"width": 330, "height": 550})
        page.locator("#find-toggle").click()
        assert page.evaluate("() => document.documentElement.scrollWidth <= innerWidth")
        page.locator("#find-query").fill("起点")
        page.locator("#find-next").click()
        count("1 / 1")
        assert marked() == "起点"
        page.keyboard.press("Escape")
        # A late search response cannot undo an Escape or a newer motion.
        page.evaluate("""() => {
            const real = window.fetch;
            window.fetch = (...args) => {
                const response = real(...args);
                if (args[0] !== 'search') return response;
                return new Promise(resolve => { window.releaseFind = () => resolve(response); });
            };
        }""")
        page.keyboard.press("/")
        page.locator("#find-query").fill("TallNeedle")
        page.keyboard.press("Enter")
        page.wait_for_function("() => !!window.releaseFind")
        page.keyboard.press("Escape")
        page.evaluate("() => window.releaseFind()")
        page.wait_for_timeout(160)
        assert active() == 0 and page.locator("#find-bar").is_hidden()
        assert not any("TallNeedle" in q or "search?" in q for q in requests)
        assert page.request.post(url + "search", data={"query": "hit"}).status == 403
        assert not errors, errors
        page.close()


def check_local_links(browser):
    root = Path(os.environ["XDG_RUNTIME_DIR"])
    folder = root / "book"
    (folder / "docs").mkdir(parents=True)
    first = folder / "README.md"
    second = folder / "docs" / "README en.md"
    (root / "other.md").write_text("# Outside")
    (folder / "escape.md").symlink_to(root / "other.md")
    first.write_text("# 中文 {#start}\n\n[English](docs/README%20en.md#Install%20Here) · "
                     "[目录](#start) · [Spec](https://spec.commonmark.org/)\n\n"
                     "[out](%2e%2e/other.md) [link](escape.md) [missing](missing.md)")
    second.write_text("# English\n\n" + "paragraph\n\n" * 130 +
                      "## Install Here\n\n[中文](../README.md#start)")
    with reader(first) as (url, sid):
        page = browser.new_page()
        page.set_default_timeout(4000)
        page.goto(url)
        assert page.locator("article a[aria-disabled]").count() == 3
        assert page.locator("a[data-file]").evaluate("a => getComputedStyle(a,'::after').content") == '"→"'
        assert page.locator("a[target]").evaluate("a => getComputedStyle(a,'::after').content") == '"↗"'
        assert page.locator("a[data-target]").count() == 1
        assert page.request.get(url + "doc/999/").status == 404
        page.locator("a[data-file]").click()
        page.locator('.block.active[data-id="131"]').wait_for()
        assert page.locator(".filename").inner_text() == second.name
        page.keyboard.press("V")
        page.wait_for_selector("#identifier.live")
        selection = read_selection(sid)
        assert selection["text"] == "Install Here" and selection["document"] == str(second)
        page.keyboard.press("Escape")
        page.keyboard.press("Backspace")
        page.locator('.block.active[data-id="1"]').wait_for()
        assert page.locator(".filename").inner_text() == first.name
        assert read_selection(selection["selection_id"]) is None
        page.go_forward()
        page.locator("a[data-file]").click()
        page.locator(".block.active h1").wait_for()
        assert page.locator(".filename").inner_text() == first.name
        page.close()

    with terminal_smoke.reader(first) as frame:
        assert frame.first.count("→".encode()) == 1 and "↗".encode() in frame.first
        frame(b"jjV")
        original = read_selection()
        assert original["text"] == "English · 目录 · Spec", original
        frame(b"\033")
        frame(b"\r")
        frame(b"V")
        current = read_selection()
        assert current["session_id"] == original["session_id"]
        assert current["text"] == "Install Here" and current["document"] == str(second)
        frame(b"\033")
        frame(b"\x0fV")
        assert read_selection()["text"] == original["text"]
        frame(b"\033")
        frame(b"\tV")
        assert read_selection()["text"] == "Install Here"
        frame(b"\033")
        frame(b"jj\rV")
        assert read_selection()["text"] == "中文"


def check_progress(browser):
    root = Path(os.environ["XDG_RUNTIME_DIR"])
    state = root / "shared-state"
    doc = root / "resume.md"
    paragraphs = [f"passage {i}" for i in range(600)]
    paragraphs[0] = "# First"
    paragraphs[340] = "## Chapter"
    paragraphs[341] = "```\n" + "".join(f"code line {i}\n" for i in range(150)) + "```"
    paragraphs[570] = "# Last"
    doc.write_text("\n\n".join(paragraphs))
    with terminal_smoke.reader(doc, state=state) as frame:
        frame(b"]")
    [record] = (state / "mdr/progress").glob("*.json")
    saved = record.read_bytes()
    assert json.loads(saved)["location"]["block"] == 340
    errors = []

    def open_at(address, block):
        page = browser.new_page(viewport={"width": 1300, "height": 800})
        page.set_default_timeout(4000)
        page.on("pageerror", lambda e: errors.append(str(e)))
        page.goto(address)
        page.locator(f'.block.active[data-id="{block}"]').wait_for()
        page.evaluate("() => keyQueue")
        assert page.locator(".block").count() <= 192
        return page

    with reader(doc, state=state) as (url, _):
        open_at(url + "?block=10", 10).close()
        open_at(url + "#last", 570).close()
        page = open_at(url, 340)
        assert page.locator("#outline .current").inner_text() == "Chapter"
        assert record.read_bytes() == saved
        # Scroll deep inside one block. The next process must recover that
        # offset even though it serves the document on a different port.
        with page.expect_response(lambda r: r.url == url + "progress" and r.request.method == "POST"):
            page.keyboard.press("j")
            page.locator('.block.active[data-id="341"]').wait_for()
            page.evaluate("scrollBy(0, 1650)")
        y = page.locator(".block.active").bounding_box()["y"]
        assert y < -1000
        position = json.loads(record.read_bytes())["location"]
        assert position["block"] == 341 and 0.2 < position["fraction"] < 0.7, position
        page.close()
    with reader(doc, state=state) as (url, _):
        page = open_at(url, 341)
        assert abs(page.locator(".block.active").bounding_box()["y"] - y) <= 2
        saved = record.read_bytes()
        page.keyboard.press("V")
        page.keyboard.press("G")
        page.locator('.block.active[data-id="599"]').wait_for()
        page.keyboard.press("Escape")
        page.wait_for_timeout(650)
        assert record.read_bytes() == saved
        page.close()
        page = open_at(url, 341)
        # A navigation away immediately after pressing a key must flush.
        page.keyboard.press("j")
        page.locator('.block.active[data-id="342"]').wait_for()
        page.goto(url + "?block=12")
        page.locator('.block.active[data-id="12"]').wait_for()
        deadline = monotonic() + 3
        while json.loads(record.read_bytes())["location"]["block"] != 342:
            assert monotonic() < deadline, record.read_text()
            page.wait_for_timeout(20)
        result = page.evaluate("""async () => (await fetch("progress", {
            method: "POST", headers: {"Content-Type":"application/json"},
            body: JSON.stringify({block: 10000, fraction: 0, viewport: 0.5, updated_us: 1})
        })).status""")
        assert result == 400
        page.close()
    saved = record.read_bytes()
    with reader(doc, "--no-progress", state=state) as (url, _):
        page = open_at(url, 0)
        page.keyboard.press("j")
        page.locator('.block.active[data-id="1"]').wait_for()
        assert page.evaluate("() => !performance.getEntriesByType('resource').some(r => r.name.endsWith('/progress'))")
        page.close()
    with terminal_smoke.reader(doc, state=state) as frame:
        frame(b"V")
        assert read_selection()["text"] == "passage 342"
    assert record.read_bytes() == saved
    assert not errors, errors


def check_anchors(browser):
    doc = Path(os.environ["XDG_RUNTIME_DIR"]) / "notes.md"
    doc.write_text("# Intro\n\n[Example](#legacy)\n\n" + "paragraph\n\n" * 130 +
                   "<a name='legacy'></a>\n\n**Example**[^x] {#ex}\n\n" + "paragraph\n\n" * 130 +
                   "[^x]: *Answer*.\n\n- [x] done\n- [ ] pending")
    with reader(doc) as (url, _):
        page = browser.new_page()
        page.set_default_timeout(4000)
        page.goto(url)
        assert page.locator("#outline button[data-id]").all_text_contents() == ["Intro"]
        page.locator('a[href="#legacy"]').click()
        page.locator(".block.active strong").wait_for()
        assert page.url.endswith("#legacy")
        assert page.locator(".block.active").inner_text() == "Example¹"
        page.locator(".block.active a").click()
        page.locator(".block.active .footnote em").wait_for()
        assert page.url.endswith("#fn-1")
        assert page.locator(".footnote").inner_text().strip() == "[1] Answer."
        assert page.locator("article li").all_text_contents() == ["☑ done", "☐ pending"]
        page.locator(".footnote a").click()
        page.locator(".block.active strong").wait_for()
        assert page.url.endswith("#ex")
        page.close()
        page = browser.new_page()
        page.set_default_timeout(4000)
        page.goto(url + "#fn-1")
        page.locator(".block.active .footnote em").wait_for()
        page.close()


def check_outline(browser):
    root = Path(os.environ["XDG_RUNTIME_DIR"])
    doc = root / "headings.md"
    shutil.copy(ROOT / "waves.png", root / "waves.png")
    formula = r"面积 $\frac{1}{2}$"
    doc.write_text("# Intro\n\n" + "paragraph\n\n" * 130 +
                   "## ![波形图](waves.png) {#chart}\n\n## " + formula)
    for images in ("auto", "off"):
        with reader(doc, "--images", images) as (url, _):
            page = browser.new_page()
            page.set_default_timeout(4000)
            requests = []
            page.on("request", lambda req: requests.append(req.url))
            page.goto(url)
            page.keyboard.press("t")
            buttons = page.locator("#outline button[data-id]")
            labels = ["Intro", "波形图", formula]
            assert buttons.all_text_contents() == labels
            assert url + "STIXTwoMath.otf" not in requests
            buttons.nth(1).click()
            page.locator('.block.active[data-id="131"]').wait_for()
            assert page.url.endswith("#chart")
            assert buttons.all_text_contents() == labels
            buttons.last.click()
            page.locator(".block.active mfrac").wait_for()
            page.evaluate("() => document.fonts.ready")
            assert requests.count(url + "STIXTwoMath.otf") == 1
            assert buttons.all_text_contents() == labels
            page.close()


def check_collapsible_outline(browser):
    root = Path(os.environ["XDG_RUNTIME_DIR"])
    doc = root / "outline.md"
    state = root / "outline-state"
    paragraph = "A passage that wraps when the sidebar opens. " * 10
    doc.write_text("# Intro\n\n### Section\n\n#### Detail\n\n" +
                   (paragraph + "\n\n") * 80 + "# End")
    with reader(doc, state=state) as (url, _):
        page = browser.new_page(viewport={"width": 855, "height": 720})
        page.set_default_timeout(4000)
        page.goto(url + "?block=42")
        page.evaluate("() => keyQueue")
        toggle, toc = page.locator("#toggle-outline"), page.locator("#toc")
        assert not toc.is_visible() and toggle.get_attribute("aria-expanded") == "false"
        toggle.click()
        assert toc.is_visible() and toggle.get_attribute("aria-expanded") == "true"
        active = page.locator(".block.active")
        before = active.bounding_box()
        toggle.click()
        assert not toc.is_visible() and toggle.get_attribute("aria-expanded") == "false"
        after = active.bounding_box()
        assert after["width"] > before["width"]
        assert abs(before["y"] - after["y"]) < 2
        page.keyboard.press("t")
        assert toc.is_visible() and abs(before["y"] - active.bounding_box()["y"]) < 2
        assert not page.evaluate("() => !!unsaved")
        assert not list(state.rglob("*.json"))
        assert toc.locator(".current").inner_text() == "Detail"

        # Folding an ancestor keeps nested state and never jumps the article.
        folds = toc.locator(".fold")
        folds.nth(1).click()
        assert toc.locator(".current").inner_text() == "Section"
        folds.first.click()
        assert toc.locator(".current").inner_text() == "Intro"
        assert toc.get_by_text("End", exact=True).is_visible()
        folds.first.click()
        assert not toc.get_by_text("Detail", exact=True).is_visible()
        folds.nth(1).click()
        assert toc.locator(".current").inner_text() == "Detail"
        assert active.get_attribute("data-id") == "42"

        page.set_viewport_size({"width": 360, "height": 720})
        toc.wait_for(state="hidden")
        assert page.evaluate("document.body.scrollWidth <= innerWidth")
        toggle.click()
        assert toc.is_visible()
        page.keyboard.press("Escape")
        assert not toc.is_visible()
        page.keyboard.press("t")
        toc.get_by_text("End", exact=True).click()
        page.locator(".block.active h1", has_text="End").wait_for()
        assert not toc.is_visible()
        page.set_viewport_size({"width": 960, "height": 720})
        toc.wait_for()
        assert toc.locator(".current").inner_text() == "End"
        page.close()


def check_reading_width(browser):
    root = Path(os.environ["XDG_RUNTIME_DIR"])
    doc, state = root / "measure.md", root / "measure-state"
    doc.write_text("# Intro\n\n" + ("A line of prose. " * 24 + "\n\n") * 100)
    page = browser.new_page(viewport={"width": 1440, "height": 900})
    page.set_default_timeout(4000)
    toggle, slider = page.locator("#width-toggle"), page.locator("#line-width")
    paragraph = page.locator(".block.active p")
    with reader(doc, state=state) as (url, _):
        page.goto(url + "?block=42")
        page.evaluate("() => keyQueue")
        before = paragraph.bounding_box()
        assert before["width"] == 33 * 18
        toggle.click()
        page.get_by_role("button", name="宽版").click()
        assert paragraph.bounding_box()["width"] == 41 * 18
        page.get_by_role("button", name="全宽").click()
        assert paragraph.bounding_box()["width"] == page.locator("article").bounding_box()["width"]
        page.get_by_role("button", name="标准").click()
        slider.press("ArrowRight")
        page.keyboard.press("Escape")
        page.evaluate("() => widthWrite")
        assert not slider.is_visible() and slider.input_value() == "34"
        assert paragraph.bounding_box()["width"] == 34 * 18
        assert abs(paragraph.bounding_box()["y"] - before["y"]) < 2
        assert not page.evaluate("() => !!unsaved")
        assert not (state / "mdr/progress").exists()
        assert page.evaluate("""async () => (await fetch("width", {
            method: "POST", headers: {"Content-Type":"application/json"}, body: "255"
        })).status""") == 400
        page.reload()
        assert paragraph.bounding_box()["width"] == 34 * 18
    # A new server has a different local origin.
    with reader(doc, "--no-progress", state=state) as (url, _):
        page.goto(url + "?block=42")
        assert paragraph.bounding_box()["width"] == 34 * 18
        page.set_viewport_size({"width": 360, "height": 720})
        toggle.click()
        assert slider.is_visible() and page.evaluate("document.body.scrollWidth <= innerWidth")
        page.get_by_role("button", name="标准").click()
        page.evaluate("() => widthWrite")
        page.close()


def check_punctuation(browser):
    doc = Path(os.environ["XDG_RUNTIME_DIR"]) / "punctuation.md"
    prose = "It’s “C++” — don’t replace \"quotes\" or 'x'. 中文的“引号”、省略号……"
    code = """std::string s = "It's C++"; // a != b && ptr->get() < 'x'"""
    doc.write_text(f"{prose}\n\n~~~cpp\n{code}\n~~~")
    with reader(doc) as (url, sid):
        page = browser.new_page()
        page.set_default_timeout(3000)
        page.goto(url)
        assert not page.locator("#toggle-outline").is_visible()
        paragraph = page.locator("article p")
        assert paragraph.text_content() == prose
        assert "".join(paragraph.locator(".cjk").all_text_contents()) == "中文的“引号”省略号……"
        assert page.locator("pre code").text_content() == code + "\n"
        # Check what the browser actually typesets. The same U+2019 can
        # occupy a full em in a CJK font, visibly splitting contractions.
        em = paragraph.evaluate("""async p => {
            await document.fonts.ready;
            const range = document.createRange(), text = p.firstChild;
            const pos = text.data.indexOf("’");
            range.setStart(text, pos);
            range.setEnd(text, pos + 1);
            return range.getBoundingClientRect().width / parseFloat(getComputedStyle(p).fontSize);
        }""")
        assert 0 < em < .5, em
        paragraph.evaluate("p => getSelection().selectAllChildren(p)")
        page.wait_for_selector("#identifier.live")
        assert read_selection(sid)["text"] == prose
        page.close()

    title = "What’s New in the Second Edition?"
    mixed = "It’s 中文的‘引号’"
    doc.write_text(f"## {title}\n\n## {mixed}\n\n| {mixed} |\n| --- |\n| 1 |")
    with reader(doc) as (url, _):
        page = browser.new_page()
        # Simulate a desktop that picks a CJK face for system-ui even
        # when the test browser normally defaults to a Latin face.
        def cjk_system_font(route):
            response = route.fetch()
            css = response.text().replace("system-ui", '"Noto Sans CJK SC", system-ui')
            route.fulfill(response=response, body=css)

        page.route("**/reader.css", cjk_system_font)
        page.goto(url)
        page.locator("#toggle-outline").click()
        for selector in ("article h2", "#outline [data-id]", "article th"):
            labels = page.locator(selector)
            assert labels.all_text_contents() == ([mixed] if selector == "article th" else [title, mixed])
            assert labels.last.locator(".cjk").text_content() == "中文的‘引号’"
            widths = labels.evaluate_all("""async elements => {
                await document.fonts.ready;
                return elements.map(el => {
                    const text = el.firstChild, i = text.data.indexOf("’");
                    const r = new Range();
                    r.setStart(text, i);
                    r.setEnd(text, i + 1);
                    return r.getBoundingClientRect().width / parseFloat(getComputedStyle(el).fontSize);
                });
            }""")
            assert all(0 < em < .5 for em in widths), (selector, widths)
        page.close()


def check_wide_math(browser):
    doc = Path(os.environ["XDG_RUNTIME_DIR"]) / "wide.md"
    doc.write_text("# Start\n\n" + "Prose " * 80 + "\n\n" +
                   "See $" + "a+" * 30 + "b$.\n\n" +
                   "$$" + "a+" * 24 + "b$$\n\n" +
                   "$$" + "a+" * 80 + "b$$")
    with reader(doc) as (url, _):
        page = browser.new_page(viewport={"width": 1440, "height": 900})
        page.goto(url)
        page.evaluate("() => document.fonts.ready")
        article = page.locator("article")
        display = page.locator(".math-block").first
        inline = page.locator(".math-inline")
        for outline in (False, True):
            if outline:
                page.keyboard.press("t")
            width = article.bounding_box()["width"]
            if outline:
                assert article.bounding_box()["x"] >= page.locator("#toc").bounding_box()["width"]
            else:
                assert width > 0.9 * 1440
            assert display.bounding_box()["width"] == width
            for formula in (inline, display):
                assert formula.evaluate("el => el.clientWidth > 730 && el.scrollWidth === el.clientWidth")
            assert page.locator("article p").first.bounding_box()["width"] == 33 * 18
            assert page.locator(".math-block").last.evaluate("el => el.scrollWidth > el.clientWidth")
            assert page.evaluate("document.body.scrollWidth <= innerWidth")
        page.set_viewport_size({"width": 390, "height": 800})
        assert page.evaluate("document.body.scrollWidth <= innerWidth")
        assert display.evaluate("el => { el.scrollLeft = 50; return el.scrollLeft > 0; }")
        page.close()


def check_numbered_math(browser):
    doc = Path(os.environ["XDG_RUNTIME_DIR"]) / "numbered.md"
    doc.write_text("# Intro\n\nPrecision\n\n" +
                   r"$$P=\frac{TP}{TP+FP}\tag{1.30}$$" + "\n\n" +
                   "$$" + "a+" * 24 + r"b\tag{1.31}$$")
    with reader(doc) as (url, _):
        page = browser.new_page(viewport={"width": 1800, "height": 900})
        page.goto(url)
        page.evaluate("() => document.fonts.ready")
        for width in (1800, 1440, 390):
            page.set_viewport_size({"width": width, "height": 900})
            if width == 1440:
                page.keyboard.press("t")
            short, wide = page.locator(".math-block").evaluate_all("""nodes => {
                const prose = document.querySelector('article p').getBoundingClientRect();
                const mid = rect => (rect.left + rect.right) / 2;
                return nodes.map(node => {
                    const row = node.querySelector('mtr');
                    const body = row.children[1].getBoundingClientRect();
                    const tag = row.lastElementChild.querySelector('mtext').getBoundingClientRect();
                    return [mid(body) - mid(prose), tag.right - prose.right,
                            tag.left - body.right, node.scrollWidth > node.clientWidth];
                });
            }""")
            assert abs(short[0]) < 1 and abs(short[1]) < 1 and not short[3], short
            assert short[2] > 0 and wide[2] > 0
            if width > 1000:
                assert abs(wide[0]) < 1 and wide[1] > 0 and not wide[3], wide
            else:
                assert wide[3] and page.evaluate("document.body.scrollWidth <= innerWidth")
        page.close()


def check_inline_math(browser):
    doc = Path(os.environ["XDG_RUNTIME_DIR"]) / "inline.md"
    sample = r"文字 0123 $0123$ text $x_i^2$、$x = \sqrt{2}$ 和 $y = \frac{1}{1+x^2}$。"
    doc.write_text(sample + "\n\n行内 $" + "a+" * 80 + "b$ 公式")
    with reader(doc) as (url, sid):
        page = browser.new_page()
        page.set_default_timeout(3000)
        page.goto(url)
        first = page.locator("article p").first
        for width in (1100, 360):
            page.set_viewport_size({"width": width, "height": 740})
            # Compare actual glyph positions with native inline MathML on the
            # same line. Container centers differ for fractions and scripts.
            offsets = first.locator(".math-inline").evaluate_all("""async nodes => {
                await document.fonts.ready;
                return nodes.map(node => {
                    const line = document.createElement("span");
                    line.style.cssText = "position:fixed; visibility:hidden; width:max-content; white-space:nowrap";
                    const wrapped = node.cloneNode(true);
                    const native = node.querySelector("math").cloneNode(true);
                    line.append("Text", wrapped, native);
                    node.before(line);
                    const top = el => el.querySelector("mi, mn").getBoundingClientRect().top;
                    const offset = top(wrapped) - top(native);
                    line.remove();
                    return offset;
                });
            }""")
            assert len(offsets) == 4 and all(abs(y) < 0.5 for y in offsets), offsets
            assert page.evaluate("document.body.scrollWidth <= innerWidth")
            assert page.locator(".math-inline").last.evaluate("""el => {
                el.scrollLeft = 50;
                return el.scrollLeft > 0;
            }""")
        first.evaluate("p => getSelection().selectAllChildren(p)")
        page.wait_for_selector("#identifier.live")
        assert read_selection(sid)["text"] == sample
        page.close()


def check_yank(browser):
    doc = Path(os.environ["XDG_RUNTIME_DIR"]) / "clipboard.md"
    tex = r"$e^{i\pi} + 1 = 0$"
    first = rf"中文 {tex} 和 $\mathcal X$"
    display = r"\[\frac{a}{b}\]"
    image = f"![波形图]({ROOT / 'waves.png'})"
    tail = [f"para-{i}" for i in range(220)]
    doc.write_text("\n\n".join([first, image, "![](secret.png)", display, *tail]))
    for mode in ("auto", "off"):
        with reader(doc, "--images", mode) as (url, sid):
            page = browser.new_page(viewport={"width": 390, "height": 844})
            page.set_default_timeout(4000)
            page.goto(url)
            page.evaluate("""() => {
                window.copies = [];
                navigator.clipboard.writeText = async text => copies.push(text);
            }""")

            def yank(expected, button=False):
                n = page.evaluate("copies.length")
                if button:
                    page.locator("#copy").click()
                else:
                    page.keyboard.press("y")
                page.wait_for_function("n => copies.length > n", arg=n)
                assert page.evaluate("copies.at(-1)") == expected
                page.wait_for_selector("#tools", state="hidden")

            page.keyboard.press("v")
            page.keyboard.press("l")
            yank("中文")
            for key in ("0", "l", "l", "l", "l", "l", "v", "h"):
                page.keyboard.press(key)
            yank("iπ")
            for key in ("g", "g", "j", "j", "j", "v"):
                page.keyboard.press(key)
            yank("a")
            page.keyboard.press("V")
            yank(display)
            page.evaluate("""() => {
                const t = document.querySelector("article p").firstChild;
                getSelection().setBaseAndExtent(t, 1, t, 3);
            }""")
            yank("文 ")
            count = page.evaluate("copies.length")
            page.locator('[data-alt=""]').evaluate("el => getSelection().selectAllChildren(el.parentNode)")
            page.keyboard.press("y")
            page.wait_for_function("document.querySelector('#message').textContent.includes('没有可复制')")
            assert page.evaluate("copies.length") == count
            page.keyboard.press("Escape")
            page.wait_for_selector("#identifier:not(.live)")
            page.locator("msup > mrow").evaluate("el => getSelection().selectAllChildren(el)")
            page.wait_for_selector("#identifier.live")
            assert read_selection(sid)["text"] == tex
            assert page.evaluate("document.body.scrollWidth <= innerWidth")
            page.evaluate("""() => {
                window.savedWrite = navigator.clipboard.writeText;
                navigator.clipboard.writeText = async () => { throw Error("denied"); };
            }""")
            page.keyboard.press("y")
            page.wait_for_function("document.querySelector('#message').textContent.includes('权限')")
            assert page.locator("#copy").is_visible()
            page.evaluate("() => { navigator.clipboard.writeText = window.savedWrite }")
            yank("iπ", button=True)
            page.locator("article p").first.evaluate("el => getSelection().selectAllChildren(el)")
            yank(first)
            page.evaluate("""() => {
                const p = document.querySelector("article p");
                getSelection().setBaseAndExtent(p.querySelector("msup > mrow mi").firstChild, 0, p, p.childNodes.length);
            }""")
            yank(r"iπ+1=0 和 $\mathcal X$")
            # The clipboard write completes before the server acknowledges
            # clearing the previous selection. Wait for the new live ID.
            page.wait_for_selector("#identifier:not(.live)")
            page.locator("[data-alt]").first.evaluate("el => getSelection().selectAllChildren(el.parentNode)")
            page.wait_for_selector("#identifier.live")
            assert read_selection(sid)["text"] == image
            yank("波形图")
            page.locator("mfrac mi").first.evaluate("el => getSelection().selectAllChildren(el)")
            yank("a")
            for key in ("g", "g", "V", "G"):
                page.keyboard.press(key)
            yank("\n\n".join([first, "波形图", display, *tail]))
            assert page.locator(".block").count() <= 192
            count = page.evaluate("copies.length")
            page.evaluate("""() => {
                const original = window.fetch;
                window.fetch = async (path, ...args) => {
                    const response = await original(path, ...args);
                    if (path.startsWith("copy/")) await new Promise(r => window.resumeCopy = r);
                    return response;
                };
            }""")
            for key in ("V", "y"):
                page.keyboard.press(key)
            page.wait_for_function("() => !!window.resumeCopy")
            page.keyboard.press("Escape")
            page.evaluate("window.resumeCopy()")
            page.wait_for_timeout(100)
            assert page.evaluate("copies.length") == count
            page.close()


def check_radicals(browser):
    doc = Path(os.environ["XDG_RUNTIME_DIR"]) / "roots.md"
    sample = r"$y=\sqrt{x}$ 和 $\sqrt[3]{\sqrt[12]{1+x}}$"
    doc.write_text(sample + "\n\n" + r"$$\sqrt{\frac{a}{b}}$$")
    with reader(doc) as (url, sid):
        page = browser.new_page(device_scale_factor=2, color_scheme="light")
        page.set_default_timeout(4000)
        page.goto(url)
        page.evaluate("() => document.fonts.ready")
        first = page.locator("article p").first
        root = first.locator("msqrt").first
        # Check the actual ink across the joint, including fractional line
        # positions. The bounding boxes can agree even with a broken overbar.
        for size, dy in [(18, 0), (18, .5), (24, .25), (36, .5)]:
            first.evaluate("""(p, [size, dy]) => {
                p.style.cssText = 'position:relative; font-size:' + size + 'px; top:' + dy + 'px';
            }""", [size, dy])
            png = b64encode(root.screenshot()).decode()
            top = root.evaluate("""async (root, png) => {
                const img = new Image();
                img.src = 'data:image/png;base64,' + png;
                await img.decode();
                const canvas = document.createElement("canvas");
                canvas.width = img.width;
                canvas.height = img.height;
                const ctx = canvas.getContext("2d");
                ctx.drawImage(img, 0, 0);
                const start = Math.floor(root.getBoundingClientRect().left);
                const base = root.firstElementChild.getBoundingClientRect().left;
                const joint = Math.round((base - start) * devicePixelRatio);
                const ink = ctx.getImageData(joint - 2, 0, 9, img.height).data;
                return Array.from({length: 9}, (_, x) => {
                    for (let y = 0; y < img.height; y++)
                        if (ink[4 * (9 * y + x)] < 165) return y;
                    return -1;
                });
            }""", png)
            assert min(top) >= 0 and max(top) - min(top) <= 1, (size, dy, top)
        assert page.locator("msqrt, mroot").evaluate_all("""roots => roots.length === 4 &&
            roots.every(root => {
                const sign = root.nextElementSibling.getBoundingClientRect();
                const base = root.firstElementChild.getBoundingClientRect();
                return sign.left < base.left && sign.top < base.top && sign.right >= base.right;
            })""")
        first.evaluate("p => getSelection().selectAllChildren(p)")
        page.wait_for_selector("#identifier.live")
        assert read_selection(sid)["text"] == sample
        # Without a drawable contour, keep the original MathML intact.
        page.emulate_media(forced_colors="active")
        page.reload()
        assert page.locator(".radical").count() == 0
        assert page.locator("msqrt, mroot").count() == 4
        assert first.locator("msqrt > mi").text_content() == "x"
        page.close()


def check():
    with sync_playwright() as playwright:
        browser = playwright.chromium.launch(executable_path=shutil.which("chromium"), chromium_sandbox=True)
        check_terminal_launch(browser)
        check_html_launch(browser)
        check_search(browser)
        check_local_links(browser)
        check_anchors(browser)
        check_progress(browser)
        check_outline(browser)
        check_collapsible_outline(browser)
        check_reading_width(browser)
        check_punctuation(browser)
        check_wide_math(browser)
        check_numbered_math(browser)
        check_inline_math(browser)
        check_yank(browser)
        check_radicals(browser)
        check_reader(browser)
        browser.close()


def check_reader(browser):
    doc = ROOT / "demo.md"
    with reader(doc) as (url, sid):
        page = browser.new_page(viewport={"width": 1300, "height": 850})
        page.set_default_timeout(3000)
        errors = []
        requests = []
        page.on("request", lambda req: requests.append(req.url))
        page.on("pageerror", lambda err: errors.append(str(err)))
        page.on("console", lambda msg: errors.append(msg.text) if msg.type == "error" else None)
        page.goto(url)
        page.wait_for_selector("#identifier")
        assert page.locator("#identifier").inner_text() == sid
        assert page.locator("article img").count() == 1
        assert page.locator(".math-block math").count() == 4
        assert page.locator("article mfrac").count() >= 3
        assert page.evaluate("""async () => {
            await document.fonts.ready;
            return [...document.fonts].some(f => f.family.includes("mdr math") && f.status === "loaded");
        }""")
        assert requests.count(url + "STIXTwoMath.otf") == 1
        # A fallback text font can draw a one-line brace beside two rows.
        assert page.locator(".math-block mo").evaluate_all("""ops => ops.some(op =>
            op.textContent === "{" && op.getBoundingClientRect().height > 2 * parseFloat(getComputedStyle(op).fontSize)
        )""")
        assert page.locator("article .align-right").count() > 0
        assert not any(url.endswith("mermaid.min.js") for url in requests)

        def keys(*sequence):
            for key in sequence:
                page.keyboard.press(key)

        def wait(text):
            deadline = monotonic() + 3
            while monotonic() < deadline:
                item = read_selection(sid)
                if item is None and text is None:
                    return None
                if item and text is not None and text in item["text"]:
                    if page.locator("#identifier").inner_text() == item["selection_id"]:
                        return item
                page.wait_for_timeout(20)
            raise AssertionError((text, item, errors, page.evaluate("() => [mode, anchor, current, virtual, totalBlocks, [...mounted], document.querySelector('#message').textContent]")))

        keys("l", "l", "v")
        start = wait("r")
        assert start["text"] == "r"
        keys("h", "h")
        assert wait("mdr")["text"] == "mdr"
        assert read_selection(start["selection_id"]) is None
        keys("Escape")
        wait(None)
        keys("j", "v", "l", "l", "l")
        assert wait("行内公式")["text"] == "行内公式"
        keys("Escape", "]", "V", "j")
        item = wait("等差数列\n")
        assert r"\frac" in item["text"]
        assert "\n\n\n" not in item["text"]
        assert (item["start_line"], item["end_line"]) == (5, 9)
        keys("Escape", "]", "V", "j")
        wait("](waves.png)")
        page.reload()
        wait(None)
        page.evaluate("scrollTo(0,0)")
        x, y, end = page.evaluate("""() => {
            const node = document.querySelector('h1').firstChild;
            const r = document.createRange();
            r.setStart(node, 0); r.setEnd(node, 3);
            const box = r.getBoundingClientRect();
            return [box.left+1, box.top+box.height/2, box.right-1];
        }""")
        page.mouse.move(x, y)
        page.mouse.down()
        page.mouse.move(end, y, steps=8)
        assert wait("mdr")["text"] == "mdr"
        page.mouse.up()
        page.locator("#cancel").click()
        wait(None)
        keys("v", "l", "l", "Escape")
        page.wait_for_timeout(120)
        assert read_selection() is None
        source = page.locator("code.language-mermaid").text_content().strip()
        page.locator("#toggle-outline").click()
        page.locator("#outline button", has_text="Mermaid").click()
        diagram = page.locator("pre.diagram img")
        diagram.wait_for()
        assert diagram.evaluate("img => img.naturalWidth > 0 && img.src.startsWith('data:image/svg+xml')")
        assert sum(url.endswith("mermaid.min.js") for url in requests) == 1
        diagram.click()
        assert wait("flowchart LR")["text"] == source
        old = diagram.get_attribute("src")
        page.locator("#theme").click()
        page.wait_for_function("old => document.querySelector('.diagram img').src !== old", arg=old)
        keys("Escape", "v")
        assert wait("flowchart LR")["text"] == source
        keys("Escape")
        page.get_by_role("button", name="源码").click()
        assert page.locator("code.language-mermaid").is_visible()
        # Selecting past the visible code must not include the hidden SVG's literal twice.
        page.evaluate("""() => {
            const r = new Range();
            r.setStart(document.querySelector("code.language-mermaid").firstChild, 0);
            r.setEndAfter(document.querySelector("pre.diagram").closest(".block").nextElementSibling);
            getSelection().removeAllRanges();
            getSelection().addRange(r);
        }""")
        assert wait("复杂公式")["text"].count("flowchart LR") == 1
        keys("Escape")
        page.get_by_role("button", name="图表").click()
        assert diagram.is_visible()
        page.set_viewport_size({"width": 390, "height": 844})
        assert page.evaluate("document.body.scrollWidth <= innerWidth")
        assert not errors, errors
        page.close()
        paragraphs = [f"para-{i}" for i in range(1024)]
        paragraphs[0] = "# Beginning"
        paragraphs[1] = "[Go to end](#finish)"
        paragraphs[959] = "## Last {#finish}"
        long_doc = Path(os.environ["XDG_RUNTIME_DIR"]) / "long.md"
        long_doc.write_text("\n\n".join(paragraphs))
        with reader(long_doc) as (long_url, sid):
            page = browser.new_page(viewport={"width": 1300, "height": 850})
            page.set_default_timeout(3000)
            page.on("pageerror", lambda err: errors.append(str(err)))
            page.on("console", lambda msg: errors.append(msg.text) if msg.type == "error" else None)
            page.goto(long_url)
            assert page.locator(".block").count() == 64
            assert page.evaluate("""performance.getEntriesByType("resource")
                .every(r => !r.name.endsWith("/STIXTwoMath.otf"))""")
            page.locator('a[href="#finish"]').click()
            page.locator('.block.active[data-id="959"]').wait_for()
            assert page.url.endswith("#finish")
            assert page.locator(".block.active").inner_text() == "Last"
            keys("Backspace")
            page.locator('.block.active[data-id="1"]').wait_for()
            keys("g", "g", "V", "G")
            entire = wait("para-1023")
            assert (entire["first_block"], entire["last_block"]) == (0, 1023)
            assert "para-777" in entire["text"] and "{#finish}" not in entire["text"]
            assert page.locator(".block").count() <= 192
            keys("o")
            page.locator('.block.active[data-id="0"]').wait_for()
            keys("Escape")
            wait(None)
            page.locator("#toggle-outline").click()
            page.locator("#outline button").last.click()
            page.locator('.block.active[data-id="959"]').wait_for()
            page.locator('.block[data-id="960"]').wait_for()
            page.locator('.block[data-id="0"]').wait_for(state="detached")
            keys("V", "j")
            item = wait("para-960")
            assert "Last" in item["text"], item
            assert (item["first_block"], item["last_block"]) == (959, 960), item
            assert (item["start_line"], item["end_line"]) == (1919, 1921)
            keys("Escape", "k", "[")
            page.locator('.block.active[data-id="0"]').wait_for()
            page.locator('.block[data-id="959"]').wait_for(state="detached")
            page.evaluate("scrollTo(0, document.body.scrollHeight)")
            page.locator('.block[data-id="1023"]').wait_for()
            keys("V")
            item = wait("para-")
            assert item["first_block"] >= 960, item
            keys("Escape")
            wait(None)
            assert page.locator(".block").count() <= 128
            # Delay both chunk loading and selection publication. Record copies
            # in the page so a regression cannot touch the desktop clipboard.
            page.evaluate("""() => {
                window.copies = [];
                navigator.clipboard.writeText = async text => copies.push(text);
                document.addEventListener("copy", event => {
                    event.preventDefault();
                    copies.push(getSelection().toString());
                });
                const original = window.fetch;
                window.fetch = async (path, options) => {
                    if (path.startsWith("chunk/") || path === "selection" && options?.method === "POST") {
                        await new Promise(r => setTimeout(r, 100));
                    }
                    if (window.holdCopy && path === "selection" && !options) {
                        const response = await original(path, options);
                        await new Promise(r => window.releaseCopy = r);
                        return response;
                    }
                    return original(path, options);
                };
            }""")
            keys("g", "g", "V", "G", "Control+c")
            item = wait("para-1023")
            assert (item["first_block"], item["last_block"]) == (0, 1023), item
            page.wait_for_function("() => copies.length === 1")
            assert page.evaluate("copies[0]") == entire["text"]
            keys("k", "Control+c")
            page.wait_for_function("() => copies.length === 2")
            assert page.evaluate("copies[1]") == entire["text"].removesuffix("\n\npara-1023")
            item = read_selection(sid)
            assert item["last_block"] == 1022
            keys("o", "j")
            page.wait_for_function('() => document.querySelector(".active")?.dataset.id === "1"')
            page.wait_for_function('id => document.querySelector("#identifier").textContent !== id', arg=item["selection_id"])
            assert wait("Go to end")["first_block"] == 1
            page.evaluate("window.holdCopy = true")
            keys("Control+c")
            page.wait_for_function("() => typeof window.releaseCopy === 'function'")
            keys("Escape")
            page.evaluate("window.releaseCopy()")
            wait(None)
            page.locator('.block[data-id="1023"]').wait_for(state="detached")
            keys("G", "v")
            assert wait("p")["first_block"] == 1023
            keys("Escape")
            wait(None)
            assert page.evaluate("copies.length") == 2
            assert not errors, errors
            page.close()
        table = long_doc.with_name("table.md")
        table.write_text("| 名称 | 说明 | 数量 | 编号 | 公式 | 排名 |\n"
                         "| :-- | :--: | --: | -- | -- | -- |\n"
                         "| 示例 | 前<br>后 | 326 | ABCDEFGHIJKLMNOP | $x^2$ | 1 |")
        with reader(table) as (table_url, sid):
            page = browser.new_page(viewport={"width": 390, "height": 844})
            page.goto(table_url)
            assert page.locator("table td.align-center br").count() == 1
            assert page.locator("td.align-right").inner_text() == "326"
            assert page.locator("td math").count() == 1
            assert page.evaluate("document.body.scrollWidth <= innerWidth")
            assert page.locator(".table-scroll").evaluate("el => el.scrollWidth > el.clientWidth")
            assert page.locator("td.align-right").evaluate("""el => {
                const r = new Range();
                r.selectNodeContents(el);
                return r.getClientRects().length === 1;
            }""")
            keys("V")
            assert wait("326")["text"] == "名称\t说明\t数量\t编号\t公式\t排名\n示例\t前\n后\t326\tABCDEFGHIJKLMNOP\t$x^2$\t1"
            page.close()
        code = long_doc.with_name("code.md")
        source = "def hello():\n    return '<script>中文</script> & more'"
        code.write_text(f"~~~python extra\n{source}\n~~~")
        with reader(code) as (code_url, sid):
            page = browser.new_page(viewport={"width": 390, "height": 844})
            page.goto(code_url)
            body = page.locator('pre[data-lang="python"] > code')
            assert body.text_content() == source + "\n"
            assert body.locator(".keyword").count() >= 2
            assert body.locator("script").count() == 0
            assert page.evaluate("document.body.scrollWidth <= innerWidth")
            assert body.evaluate("el => el.scrollWidth > el.clientWidth")
            body.evaluate("el => getSelection().selectAllChildren(el)")
            assert wait("hello")["text"] == source
            page.close()
        layout = long_doc.with_name("layout.md")
        layout.write_text("# Start\n\n~~~sh\n" + "echo hello\n" * 80 +
                          "~~~\n\n---\n\n行内 $" + "a+" * 80 + "b$ 公式\n\n" +
                          "\n\n".join(f"## Heading {i}" for i in range(90)) +
                          "\n\nlast👩‍💻")
        with reader(layout) as (layout_url, sid):
            page = browser.new_page(viewport={"width": 360, "height": 600})
            page.set_default_timeout(4000)
            page.on("pageerror", lambda err: errors.append(str(err)))
            page.goto(layout_url)
            assert page.evaluate("document.body.scrollWidth <= innerWidth")
            assert page.locator(".math-inline").evaluate("el => el.scrollWidth > el.clientWidth")
            keys("j")
            page.locator('.block.active pre').wait_for()
            assert 60 <= page.locator("pre").bounding_box()["y"] < 300
            keys("j", "V")
            assert wait("---")["text"] == "---"
            keys("Escape")
            wait(None)
            page.set_viewport_size({"width": 1100, "height": 740})
            keys("G")
            last = page.locator(".block.active p", has_text="last")
            last.wait_for()
            page.locator("#toggle-outline").click()
            assert page.locator("#outline .current").inner_text() == "Heading 89"
            assert page.locator("#outline .current").evaluate("""el => {
                const box = el.closest("nav").getBoundingClientRect();
                const row = el.getBoundingClientRect();
                return row.top >= box.top - 1 && row.bottom <= box.bottom + 1;
            }""")
            # A click in empty space at paragraph end should select a real grapheme.
            last.click(position={"x": 410, "y": 10})
            keys("v")
            assert wait("👩‍💻")["text"] == "👩‍💻"
            keys("Escape", "Backspace")
            page.locator(".block.active hr").wait_for()
            assert not errors, errors
            page.close()
        charts = long_doc.with_name("charts.md")
        charts.write_text("intro\n\n" * 130 + """```mermaid
invalid graph
```

```Mermaid
sequenceDiagram
    Alice->>Bob: Hello
```
""")
        for images in ("auto", "off"):
            with reader(charts, "--images", images) as (chart_url, sid):
                page = browser.new_page()
                page.set_default_timeout(4000)
                requests.clear()
                page.on("request", lambda req: requests.append(req.url))
                page.on("pageerror", lambda err: errors.append(str(err)))
                page.goto(chart_url)
                keys("G")
                page.locator('.block.active[data-id="131"]').wait_for()
                if images == "auto":
                    page.locator("pre.diagram img").wait_for()
                    page.locator("pre.diagram-error code").wait_for()
                    assert "invalid graph" in page.locator("pre.diagram-error").inner_text()
                    keys("V")
                    assert wait("sequenceDiagram")["text"] == "sequenceDiagram\n    Alice->>Bob: Hello"
                    keys("Escape", "g", "g")
                    page.locator("pre.diagram").wait_for(state="detached")
                    keys("G")
                    page.locator("pre.diagram img").wait_for()
                    assert sum(url.endswith("mermaid.min.js") for url in requests) == 1
                else:
                    assert page.locator("pre code:visible").count() == 2
                    assert not any(url.endswith(("diagram-worker.js", "mermaid.min.js")) for url in requests)
                assert all(url.startswith((chart_url, "data:")) for url in requests), requests
                assert not errors, errors
                page.close()


if __name__ == "__main__":
    with TemporaryDirectory() as temp:
        os.environ["XDG_RUNTIME_DIR"] = temp
        check()
    print("Chromium live selection checks passed.")
