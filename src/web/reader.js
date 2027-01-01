"use strict";

const $ = selector => document.querySelector(selector);
const article = $("article");
if (article.dataset.tab) {
  let tab = new EventSource(article.dataset.tab);
  addEventListener("pagehide", () => tab.close());
  addEventListener("pageshow", event => {
    if (event.persisted) tab = new EventSource(article.dataset.tab);
  });
}
const chunks = [...article.children];
const blocks = []; // Sparse, keyed by document-wide block ID.
const mounted = new Set(), nearby = new Set([0]), pending = new Map();
const selection = window.getSelection();
const headings = [];
const anchors = new Map(Object.entries(JSON.parse(article.dataset.anchors)));
const names = new Map();
for (const [name, block] of anchors) names.set(block, name);
const totalBlocks = chunks.reduce((sum, section) => sum + +section.dataset.count, 0);
let virtual = false, pendingG = false;

function markRange(active) {
  virtual = active;
  for (const index of mounted) {
    for (const block of chunks[index].children) {
      const id = +block.dataset.id;
      block.classList.toggle("in-range", active && id >= Math.min(anchor, current)
                            && id <= Math.max(anchor, current));
    }
  }
}
let current = 0, mode = "", anchor, head, caret, notice, activeHit;

function blockOf(node) {
  return (node?.nodeType === Node.ELEMENT_NODE ? node : node?.parentElement)?.closest(".block");
}

function setCurrent(i, reveal = false, interaction) {
  if (!blocks[i]) return;
  blocks[current]?.classList.remove("active");
  current = i;
  blocks[i].classList.add("active");
  if (reveal) {
    // Center short passages, but show the beginning of a tall code block,
    // list or table instead of dropping the reader halfway through it.
    const tall = blocks[i].getBoundingClientRect().height > innerHeight - 110;
    blocks[i].scrollIntoView({block: tall ? "start" : "center"});
  }
  progress();
  rememberPosition(interaction);
}

// Binary search the ordered placeholders without measuring the entire document.
function firstWhere(items, test) {
  let lo = 0, hi = items.length;
  while (lo < hi) {
    const mid = (lo + hi) >> 1;
    if (test(items[mid])) hi = mid;
    else lo = mid + 1;
  }
  return lo;
}

function visibleBlock() {
  const above = node => node.getBoundingClientRect().bottom > 90;
  const chunk = chunks[firstWhere(chunks, above)];
  return chunk?.children[firstWhere(chunk.children, above)];
}

function currentVisible() {
  const rect = blocks[current]?.getBoundingClientRect();
  return rect && rect.bottom > 60 && rect.top < innerHeight - 50;
}

function syncViewport() {
  if (currentVisible()) return;
  const block = visibleBlock();
  if (block) {
    caret = null;
    setCurrent(+block.dataset.id);
  }
}

// Chunks are prefetched well ahead of the viewport. Only a visible diagram
// should start the worker or pay for SVG layout.
const visibleDiagrams = new Set();
const diagrams = new IntersectionObserver(entries => {
  for (const {target, isIntersecting} of entries) {
    if (isIntersecting && target.isConnected) visibleDiagrams.add(target);
    else visibleDiagrams.delete(target);
  }
  renderNext();
}, {rootMargin: "-60px 0px -50px"});
let worker, rendering = false;
function renderDiagram(source, theme) {
  return new Promise((resolve, reject) => {
    worker ??= new Worker("diagram-worker.js");
    const stop = () => {
      clearTimeout(timeout);
      worker.terminate();
      worker = null;
      reject();
    };
    const timeout = setTimeout(stop, 10000);
    worker.onerror = stop;
    worker.onmessage = ({data}) => {
      clearTimeout(timeout);
      worker.onmessage = worker.onerror = null;
      if (data) resolve(data);
      else reject();
    };
    worker.postMessage({source, theme});
  });
}

function showDiagram(pre, img) {
  const code = pre.querySelector("code");
  const previous = pre.querySelector("img");
  if (previous) {
    // Keep native selection endpoints intact across theme changes.
    previous.src = img.src;
    return;
  }
  const toggle = document.createElement("button");
  toggle.type = "button";
  toggle.onclick = () => {
    code.hidden = !code.hidden;
    pre.querySelector("img").hidden = !code.hidden;
    toggle.setAttribute("aria-label", code.hidden ? "源码" : "图表");
    progress();
  };
  toggle.setAttribute("aria-label", "源码");
  pre.classList.add("diagram");
  code.hidden = true;
  pre.append(img, toggle);
}

async function renderNext() {
  if (rendering) return;
  const theme = document.documentElement.classList.contains("dark") ? "dark" : "default";
  const pre = [...visibleDiagrams].find(el => el.dataset.theme !== theme);
  if (!pre) return;
  rendering = true;
  const source = pre.querySelector("code").textContent;
  try {
    const svg = await renderDiagram(source, theme);
    // Keep generated markup out of the reader DOM, including SVG links and styles.
    const img = new Image();
    img.src = "data:image/svg+xml;charset=utf-8," + encodeURIComponent(svg);
    img.alt = "Mermaid 图表";
    img.dataset.literal = source;
    img.draggable = false;
    img.onclick = () => {
      if (!selection.isCollapsed) return;
      const range = document.createRange();
      range.selectNode(img);
      select(range);
    };
    await img.decode();
    if (pre.isConnected) {
      showDiagram(pre, img);
      pre.dataset.theme = theme;
      progress();
    }
  } catch {
    // Syntax errors, unsupported types and timeouts leave readable source.
    diagrams.unobserve(pre);
    visibleDiagrams.delete(pre);
    pre.classList.add("diagram-error");
  } finally {
    rendering = false;
    renderNext();
  }
}

// Some engines round the radical glyph and its overbar separately. Keep the
// native layout and semantics, but paint one contour over the reserved space.
let canJoinRoots;
function joinRoots(chunk) {
  if (canJoinRoots === false) return;
  for (const root of chunk.querySelectorAll("msqrt, mroot")) {
    const element = tag => document.createElementNS(root.namespaceURI, tag);
    const row = element("mrow"), base = element("mrow"), sign = element("mspace");
    row.classList.add("radical");
    sign.setAttribute("aria-hidden", "true");
    // One anchor for the whole radicand, even when it starts with another
    // root. The second child of mroot (its index) stays outside the anchor.
    if (root.localName === "msqrt") base.append(...root.childNodes);
    else base.append(root.firstElementChild);
    root.prepend(base);
    root.before(row);
    row.append(root, sign);

    if (canJoinRoots === undefined) {
      // Check once on the first real root. CSS support alone doesn't mean
      // absolute positioning works on MathML elements in this browser.
      const box = sign.getBoundingClientRect();
      canJoinRoots = box.width > 0 && box.height > 0;
      if (!canJoinRoots) {
        base.replaceWith(...base.childNodes);
        row.replaceWith(root);
        return;
      }
    }
  }
}

function register(index) {
  mounted.add(index);
  joinRoots(chunks[index]);
  // Keep the indexed outline labels. Rendered text drops image alt text
  // and concatenates MathML operands when a chunk is mounted.
  for (const block of chunks[index].children) {
    const id = +block.dataset.id;
    blocks[id] = block;
    block.classList.toggle("active", id === current);
    if (activeHit?.block === id) showHit(block, activeHit, false);
  }
  if (article.dataset.images === "on") {
    for (const code of chunks[index].querySelectorAll('pre > code[class~="language-mermaid" i]')) {
      diagrams.observe(code.parentElement);
    }
  }
  if (virtual) markRange(true);
}

// A programmatic jump can share a pending request with the observer.
// Keep its target until the caller of ensure() has focused and scrolled it.
const navigating = new Set();
function prune() {
  for (const index of mounted) {
    const chunk = chunks[index];
    if (navigating.has(index) || nearby.has(index) || (inReader() && selection.containsNode(chunk, true)) ||
        (mode && chunk.contains(blocks[current]))) continue;
    if (chunk.contains(blocks[current])) {
      // Focus changes can trigger selectionchange and pruning before the
      // intersection observer has caught up with a long jump.
      if (currentVisible()) continue;
      caret = null;
      CSS.highlights?.delete("caret");
    }
    chunk.style.height = chunk.getBoundingClientRect().height + "px";
    if (activeHit && chunk.contains(blocks[activeHit.block])) CSS.highlights?.delete("found");
    for (const pre of chunk.querySelectorAll("pre")) {
      diagrams.unobserve(pre);
      visibleDiagrams.delete(pre);
    }
    for (const block of chunk.children) delete blocks[+block.dataset.id];
    chunk.replaceChildren();
    mounted.delete(index);
  }
}

async function load(index) {
  if (mounted.has(index)) return true;
  if (pending.has(index)) return pending.get(index);
  const request = (async () => {
    try {
      const response = await fetch("chunk/" + index);
      if (!response.ok) throw Error();
      const html = await response.text();
      const chunk = chunks[index];
      // A preceding placeholder can finish loading just after a jump, when
      // native scroll anchoring is suppressed. Compensate only for the
      // remaining displacement of the visible passage.
      const anchor = currentVisible() ? blocks[current] : visibleBlock();
      const above = anchor && +anchor.parentNode.dataset.index > index;
      const top = above && anchor.getBoundingClientRect().top;
      chunk.innerHTML = html;
      chunk.style.height = "";
      register(index);
      if (above) {
        const shift = anchor.getBoundingClientRect().top - top;
        if (Math.abs(shift) >= 1) scrollBy(0, shift);
      }
      progress();
      if (waitingForBlock) rememberPosition(waitingForBlock);
      return true;
    } catch {
      message("加载正文失败，请检查本地服务");
      return false;
    } finally {
      pending.delete(index);
    }
  })();
  pending.set(index, request);
  return request;
}

async function ensure(id) {
  const index = firstWhere(chunks, c => +c.dataset.start + +c.dataset.count > id);
  if (id < 0 || index >= chunks.length) return false;
  navigating.add(index);
  try {
    return !!blocks[id] || (await load(index) && !!blocks[id]);
  } finally {
    setTimeout(() => navigating.delete(index), 0);
  }
}

function message(text) {
  clearTimeout(notice);
  $("#message").textContent = text;
  notice = setTimeout(() => $("#message").textContent = "", 3000);
}

function theme(dark) {
  document.documentElement.classList.toggle("dark", dark);
  $("#theme").setAttribute("aria-pressed", dark);
  renderNext();
}
theme(matchMedia("(prefers-color-scheme: dark)").matches);
$("#theme").onclick = () => theme(!document.documentElement.classList.contains("dark"));

function reset() {
  if (tracking && (mode || inReader())) {
    // A selection can scroll synchronously and dispatch its scroll event
    // after Escape. Treat its final position as a baseline, not a movement.
    lastPosition = readingPosition();
    waitingForBlock = false;
  }
  if (virtual) markRange(false);
  mode = "";
  CSS.highlights?.delete("caret");
  selection.removeAllRanges();
  updateTools();
}

let navigation = 0, generation = 0, keysPending = 0, keyQueue = Promise.resolve();
async function jump(i, remember = false, interaction = performance.now(), fragment = "", token = ++navigation) {
  const from = remember && i !== current ? readingPosition() : null;
  if (!blocks[i] && !await ensure(i)) return;
  if (token !== navigation) return;
  if (remember && i !== current) {
    history.replaceState({block: from?.block ?? current, offset: from?.top}, "");
    const hash = names.get(i);
    history.pushState({block: i}, "", fragment || (hash ? "#" + encodeURIComponent(hash) : location.pathname));
  }
  reset();
  caret = null;
  setCurrent(i, true, interaction);
  return true;
}

const toc = $("#toc"), toggleOutline = $("#toggle-outline");
const narrow = matchMedia("(max-width: 850px)");
const outline = $("#outline");
const parents = [];
for (const button of [...outline.children]) {
  const i = +button.dataset.id;
  button.onclick = () => {
    if (narrow.matches) showOutline(false);
    jump(i, true);
  };
  // The index is flat, including when a document skips a heading level.
  while (parents.length && parents.at(-1).level >= button.dataset.level) parents.pop();
  const parent = parents.at(-1);
  if (parent) {
    parent.children ??= makeBranch(parent.button);
    parent.children.append(button);
  }
  const heading = {i, button, parent, level: button.dataset.level};
  headings.push(heading);
  parents.push(heading);
}

function makeBranch(button) {
  const branch = document.createElement("div");
  branch.className = "branch";
  const children = document.createElement("div");
  children.id = "sections-" + button.dataset.id;
  const fold = document.createElement("button");
  fold.className = "fold";
  fold.setAttribute("aria-label", "子目录 " + button.textContent);
  fold.setAttribute("aria-controls", children.id);
  fold.setAttribute("aria-expanded", "true");
  fold.onmousedown = event => event.preventDefault();
  fold.onclick = () => {
    children.hidden = !children.hidden;
    fold.setAttribute("aria-expanded", String(!children.hidden));
    progress();
  };
  button.replaceWith(branch);
  branch.append(fold, button, children);
  return children;
}

let desktopOutline = false;
function setOutline(open) {
  toc.hidden = !open;
  toggleOutline.setAttribute("aria-expanded", String(open));
}
toggleOutline.hidden = !headings.length;

function reflow(change) {
  const pos = readingPosition();
  change();
  // Preserve the visible passage through line wrapping. The scroll event
  // from this correction must not become a new reading position.
  if (pos) {
    const rect = blocks[pos.block].getBoundingClientRect();
    const fraction = Math.max(0, (90 - pos.top) / Math.max(1, pos.height));
    scrollBy(0, rect.top - pos.top + fraction * (rect.height - pos.height));
    lastPosition = readingPosition();
  }
  refreshOutline();
}
function showOutline(open) {
  if (!headings.length) return;
  if (!narrow.matches) desktopOutline = open;
  if (!open && toc.contains(document.activeElement)) toggleOutline.focus({preventScroll: true});
  if (narrow.matches) setOutline(open);
  else reflow(() => setOutline(open));
}

const widthPanel = $("#width-panel"), lineWidth = $("#line-width");
function setWidth(width) {
  document.documentElement.dataset.width = width;
  article.style.setProperty("--line-width", width);
  lineWidth.value = width || lineWidth.max;
  const label = width ? width + " em" : "全宽";
  $("#width-value").value = label;
  lineWidth.setAttribute("aria-valuetext", label);
  for (const button of widthPanel.querySelectorAll("button")) {
    button.setAttribute("aria-pressed", +button.dataset.width === width);
  }
}
setWidth(+document.documentElement.dataset.width);
let widthWrite = Promise.resolve();
function saveWidth() {
  const body = document.documentElement.dataset.width;
  widthWrite = widthWrite.then(async () => {
    const response = await fetch("width", {
      method: "POST", headers: {"Content-Type": "application/json"}, body, keepalive: true
    });
    if (!response.ok) throw Error();
  }).catch(() => message("无法保存阅读宽度"));
}
lineWidth.oninput = () => reflow(() => setWidth(lineWidth.value === lineWidth.max ? 0 : +lineWidth.value));
lineWidth.onchange = saveWidth;
for (const button of widthPanel.querySelectorAll("button")) {
  button.onclick = () => {
    reflow(() => setWidth(+button.dataset.width));
    saveWidth();
  };
}
toggleOutline.onmousedown = event => event.preventDefault();
toggleOutline.onclick = () => showOutline(toc.hidden);
narrow.onchange = () => {
  setOutline(headings.length > 0 && !narrow.matches && desktopOutline);
  refreshOutline();
};
document.addEventListener("pointerdown", event => {
  if (narrow.matches && !toc.hidden && !toc.contains(event.target) &&
      !toggleOutline.contains(event.target)) showOutline(false);
});

history.scrollRestoration = "manual";
article.addEventListener("click", event => {
  const file = event.target.closest("a[data-file]");
  if (file) {
    const block = blockOf(file);
    history.replaceState({block: +block.dataset.id, offset: block.getBoundingClientRect().top}, "");
    return;
  }
  const link = event.target.closest("a[data-target]");
  if (!link || event.ctrlKey || event.metaKey || event.shiftKey || event.altKey) return;
  event.preventDefault();
  jump(+link.dataset.target, true, performance.now(), link.hash);
});
async function restoreLocation(state) {
  let id = state?.block;
  if (id === undefined && location.hash) {
    try {
      // Match Index::resolve: prefer explicit IDs, then normalize title text.
      const key = decodeURIComponent(location.hash.slice(1));
      const slug = key.replace(/[^\p{Alphabetic}\p{Number}_\s-]/gu, "")
                      .trim().replace(/\s+/gu, "-").toLowerCase() || "section";
      id = anchors.get(key) ?? anchors.get(slug);
    } catch { return; }
    if (id === undefined) message("未找到目标章节");
  }
  if (id === undefined || !await jump(id)) return;
  if (state?.offset != null && blocks[id]) {
    scrollBy(0, blocks[id].getBoundingClientRect().top - state.offset);
  }
}
addEventListener("popstate", event => {
  cancelMotions();
  keyQueue = restoreLocation(event.state);
});

// Use the active passage for key movements and the first visible passage
// after scrolling it off screen. This also works inside a very tall block.
const saveProgress = article.dataset.progress === "on";
let tracking = false, waitingForBlock = false, lastPosition;
let unsaved, saveTimer, saveWarning = false;
function readingPosition() {
  const block = currentVisible() ? blocks[current] : visibleBlock();
  if (!block) return;
  const rect = block.getBoundingClientRect();
  return {block: +block.dataset.id, top: rect.top, height: rect.height};
}

function rememberPosition(interaction = performance.now()) {
  if (!tracking) return;
  const pos = readingPosition();
  const selecting = mode || inReader();
  waitingForBlock = !pos && !selecting ? interaction : false;
  if (!pos) return; // Retry after a placeholder has been loaded.
  // Replacing a placeholder above the viewport can change scrollY without
  // changing the passage on screen. Allow for subpixel scroll anchoring.
  const prev = lastPosition;
  if (prev?.block === pos.block && Math.abs(prev.top - pos.top) < 1) return;
  lastPosition = pos;
  if (selecting) return;
  const fraction = Math.min(1, Math.max(0, (90 - pos.top) / Math.max(1, pos.height)));
  const viewport = Math.min(1, Math.max(0, (pos.top + fraction * pos.height) / innerHeight));
  unsaved = {block: pos.block, fraction, viewport,
             updated_us: Math.floor((performance.timeOrigin + interaction) * 1000)};
  saveTimer ??= setTimeout(flushPosition, 500);
}

async function flushPosition() {
  if (!unsaved) return;
  clearTimeout(saveTimer);
  saveTimer = undefined;
  const body = JSON.stringify(unsaved);
  unsaved = undefined;
  try {
    const response = await fetch("progress", {
      method: "POST", headers: {"Content-Type": "application/json"}, body, keepalive: true
    });
    if (!response.ok) throw Error();
  } catch {
    if (!saveWarning) message("无法保存阅读进度");
    saveWarning = true;
  }
}

let activeHeading;
function progress() {
  const length = document.documentElement.scrollHeight - innerHeight;
  $("#progress").value = length ? scrollY / length : 1;
  const block = currentVisible() ? blocks[current] : visibleBlock();
  if (!block) return;
  const i = firstWhere(headings, h => h.i > +block.dataset.id);
  let active = headings[Math.max(0, i - 1)];
  for (let h = active?.parent; h; h = h.parent) {
    if (h.children.hidden) active = h;
  }
  if (active !== activeHeading) {
    activeHeading?.button.classList.remove("current");
    active?.button.classList.add("current");
    activeHeading = active;
    // Scroll just the outline. scrollIntoView would also move the article.
    if (active && toc.clientHeight) {
      const item = active.button.getBoundingClientRect();
      const box = toc.getBoundingClientRect();
      if (item.top < box.top || item.bottom > box.bottom) {
        toc.scrollTop += item.top - box.top - (box.height - item.height) / 2;
      }
    }
  }
}

register(0);
const observer = new IntersectionObserver(entries => {
  for (const entry of entries) {
    const index = +entry.target.dataset.index;
    if (entry.isIntersecting) {
      nearby.add(index);
      load(index).then(() => { if (!nearby.has(index)) prune(); });
    } else nearby.delete(index);
  }
  prune();
}, {rootMargin: "1200px 0px"});
chunks.forEach((chunk, index) => {
  chunk.dataset.index = index;
  if (index) chunk.style.height = 64 * +chunk.dataset.count + "px";
  observer.observe(chunk);
});
addEventListener("scroll", () => {
  progress();
  rememberPosition();
}, {passive: true});
function refreshOutline() {
  activeHeading?.button.classList.remove("current");
  activeHeading = null;
  progress();
}
addEventListener("resize", refreshOutline);
progress();
setCurrent(0);

function inReader() {
  return selection.rangeCount && !selection.isCollapsed &&
    article.contains(selection.anchorNode) && article.contains(selection.focusNode);
}

function updateTools() {
  scheduleSync();
  const active = virtual || inReader();
  $("#tools").hidden = !active;
  $("#hint").hidden = active;
  $("#mode").textContent = mode === "V" ? "按块选择" : "选择文字";
}
document.addEventListener("selectionchange", () => {
  updateTools();
  if (!mode && !inReader()) prune();
});
article.addEventListener("pointerdown", () => {
  if (virtual) {
    markRange(false);
    updateTools();
  }
  mode = "";
  caret = null;
  CSS.highlights?.delete("caret");
});
article.addEventListener("pointerup", event => {
  const block = blockOf(event.target);
  if (block) setCurrent(Number(block.dataset.id));
  if (selection.rangeCount && selection.isCollapsed && blockOf(selection.focusNode)) {
    caret = selection.getRangeAt(0).cloneRange();
  }
});

function select(range) {
  selection.removeAllRanges();
  selection.addRange(range);
}

function startOf(block) {
  const range = document.createRange();
  const walker = document.createTreeWalker(block, NodeFilter.SHOW_TEXT);
  let node;
  while ((node = walker.nextNode()) && !node.textContent.trim()) {}
  range.selectNodeContents(node ?? block);
  range.collapse(true);
  return range;
}

// Use browser caret movement for grapheme clusters, bidi text and wrapped lines.
function moved(point, direction, unit) {
  select(point.cloneRange());
  selection.modify("move", direction, unit);
  if (!selection.rangeCount || !blockOf(selection.focusNode)) return point;
  return selection.getRangeAt(0).cloneRange();
}

const literalAt = node => (node.nodeType === 1 ? node : node.parentElement)?.closest("[data-literal]");
const visibleMath = text => text.replace(/[\u2061-\u2064\ufe00\ufe01]/g, "");

// DOM carets can sit *after* the last character. A visual cursor needs a
// character to include, not the invisible gap between two Markdown blocks.
function characterPoint(point, forward = false) {
  const block = blockOf(point.startContainer);
  let after, probe;
  for (;;) {
    after = moved(point, "forward", "character");
    probe = point.cloneRange();
    probe.setEnd(after.startContainer, after.startOffset);
    if (probe.collapsed || blockOf(after.startContainer) !== block || probe.toString() === "\n") break;
    // Chromium inserts a zero-text caret stop at each MathML boundary.
    // Skip it in either direction so a single l extends the visible range.
    if (visibleMath(probe.toString()) ||
        ![point, after].some(p => literalAt(p.startContainer)?.matches(".formula"))) return point;
    const next = forward ? after : moved(point, "backward", "character");
    if (blockOf(next.startContainer) !== block ||
        next.compareBoundaryPoints(Range.START_TO_START, point) !== (forward ? 1 : -1)) break;
    point = next;
  }
  if (forward && !probe.collapsed) {
    // Skip separator-only blocks without walking all their whitespace.
    let next = blockOf(after.startContainer);
    while (next && !next.textContent.trim()) next = blocks[+next.dataset.id + 1];
    if (next) return next === blockOf(after.startContainer) ? after : startOf(next);
  }
  const before = moved(point, "backward", "character");
  return blockOf(before.startContainer) === block ? before : point;
}

function paint() {
  const range = document.createRange();
  if (mode === "V") {
    // A DOM range across distant pages would pin every intervening group.
    const far = !blocks[anchor] ||
        Math.abs(+blocks[anchor].parentNode.dataset.index - +blocks[current].parentNode.dataset.index) > 1;
    if (far) {
      selection.removeAllRanges();
      markRange(true);
      blocks[current].scrollIntoView({block: "nearest"});
      prune();
      updateTools();
      return;
    }
    if (virtual) markRange(false);
    range.setStartBefore(blocks[Math.min(anchor, current)]);
    range.setEndAfter(blocks[Math.max(anchor, current)]);
    blocks[current].scrollIntoView({block: "nearest"});
  } else {
    const backward = head.compareBoundaryPoints(Range.START_TO_START, anchor) < 0;
    const first = backward ? head : anchor;
    const last = moved(backward ? anchor : head, "forward", "character");
    range.setStart(first.startContainer, first.startOffset);
    range.setEnd(last.startContainer, last.startOffset);
    const rect = head.getBoundingClientRect();
    if (rect.height && (rect.top < 75 || rect.bottom > innerHeight - 60)) {
      scrollBy(0, rect.top - innerHeight / 2);
    }
  }
  select(range);
  updateTools();
}

function visual(key) {
  if (mode === key) return reset();
  CSS.highlights?.delete("caret");
  if (virtual) markRange(false);
  mode = key;
  if (key === "V") {
    anchor = current;
  } else {
    head = caret && blockOf(caret.startContainer) === blocks[current] ? caret : startOf(blocks[current]);
    if (!blocks[current].textContent.trim() || blocks[current].querySelector(".diagram img:not([hidden])")) {
      mode = "V";
      anchor = current;
    } else {
      head = caret = characterPoint(head);
      anchor = head.cloneRange();
    }
  }
  paint();
}

// The live API expands endpoints inside typeset math to the original TeX.
function selectedRange() {
  const range = selection.getRangeAt(0).cloneRange();
  const start = literalAt(range.startContainer), end = literalAt(range.endContainer);
  if (start) range.setStartBefore(start);
  if (end) range.setEndAfter(end);
  const first = blockOf(range.startContainer) ?? range.startContainer.children?.[range.startOffset];
  const last = blockOf(range.endContainer) ?? range.endContainer.children?.[range.endOffset - 1];
  if (!first?.matches(".block") || !last?.matches(".block")) return null;
  // Distinguish repeated occurrences of the same text inside a paragraph.
  function position(block, node, offset) {
    if (!block.contains(node)) return null;
    const prefix = document.createRange();
    prefix.selectNodeContents(block);
    prefix.setEnd(node, offset);
    return prefix.toString().length;
  }
  const boundaries = [position(first, range.startContainer, range.startOffset),
                      position(last, range.endContainer, range.endOffset)];
  const data = {first: +first.dataset.id, last: +last.dataset.id, position: boundaries};
  if (first !== last) {
    const left = range.cloneRange(), right = range.cloneRange();
    left.setEndAfter(first);
    right.setStartBefore(last);
    data.edges = [extractText(left), extractText(right)];
    if (data.last === data.first + 1 && !data.edges[0] && !data.edges[1]) return null;
    return data;
  }
  data.text = extractText(range);
  return data.text ? data : null;
}

// Only the two endpoints can cut through a formula. Save the selected
// MathML text before including the wrappers in the cloned fragment.
function clipboardText() {
  const range = selection.getRangeAt(0).cloneRange();
  const start = literalAt(range.startContainer), end = literalAt(range.endContainer);
  // Avoid innerText trimming the spaces at the ends of a plain-text slice.
  if (!start && range.startContainer === range.endContainer &&
      range.startContainer.nodeType === Node.TEXT_NODE) return range.toString();
  function partial(el) {
    if (!el?.matches(".formula")) return;
    const part = range.cloneRange();
    if (el !== start) part.setStartBefore(el);
    if (el !== end) part.setEndAfter(el);
    const text = visibleMath(part.toString());
    if (text !== visibleMath(el.textContent)) return text;
  }
  const edges = {first: partial(start), last: partial(end)};
  if (start) range.setStartBefore(start);
  if (end) range.setEndAfter(end);
  return extractText(range, edges);
}

function extractText(range, clipboard) {
  const copy = document.createElement("div");
  copy.className = "extract";
  if (range.startContainer.parentElement?.closest("pre")?.contains(range.endContainer)) {
    copy.classList.add("pre");
  }
  copy.append(range.cloneContents());
  // A diagram and its source share a block. Ignore the hidden representation
  // before replacing image literals with visible text.
  copy.querySelectorAll("[hidden]").forEach(el => el.remove());
  const objects = copy.querySelectorAll("[data-literal]");
  objects.forEach((el, i) => {
    const plain = document.createElement("span");
    plain.dataset.literal = "";
    plain.textContent = (i === 0 ? clipboard?.first : null)
      ?? (i === objects.length - 1 ? clipboard?.last : null)
      ?? (clipboard ? el.dataset.alt : null)
      ?? el.dataset.literal;
    el.replaceWith(plain);
  });
  document.body.append(copy);
  const text = copy.innerText.replace(/^\n+|\n+$/g, "");
  copy.remove();
  return text;
}

const identifier = $("#identifier");
let frame = 0, sequence = 0, publishing;
function flushSelection() {
  cancelAnimationFrame(frame);
  frame = 0;
  const data = mode === "V"
    ? {first: Math.min(anchor, current), last: Math.max(anchor, current), position: "V"}
    : inReader() ? selectedRange() : null;
  publishing = sync(data);
}
function scheduleSync() {
  if (!frame) frame = requestAnimationFrame(flushSelection);
}

// A copy can arrive before the next animation frame, or while the server
// is still acknowledging a previous endpoint. Wait for the latest revision.
async function publishedId() {
  let request;
  do {
    if (frame) flushSelection();
    request = publishing;
    await request;
  } while (frame || request !== publishing);
  return identifier.textContent;
}

async function sync(data, leaving = false) {
  // A delayed mousemove must not revive a range cleared by Escape or pagehide.
  sequence = Math.max(sequence + 1, Math.floor((performance.timeOrigin + performance.now()) * 1000));
  const request = sequence;
  try {
    const body = JSON.stringify({sequence, selection: data});
    if (new Blob([body]).size > 4 * 1024 * 1024) {
      message("选区过大，请缩小范围");
      return sync(null);
    }
    const response = await fetch("selection", {
      method: "POST", headers: {"Content-Type": "application/json"},
      body, keepalive: leaving
    });
    if (!response.ok) throw Error();
    const result = await response.json();
    if (sequence !== request) return;
    identifier.textContent = result.selection_id ?? identifier.dataset.session;
    identifier.title = result.selection_id ? "复制当前选区 ID" : "复制会话 ID";
    identifier.classList.toggle("live", !!result.selection_id);
  } catch {
    if (sequence !== request || leaving) return;
    identifier.textContent = identifier.dataset.session;
    identifier.classList.remove("live");
    message("选区同步失败，请检查本地服务");
  }
}
addEventListener("pagehide", () => {
  flushPosition();
  cancelMotions();
  cancelAnimationFrame(frame);
  frame = 0;
  sync(null, true);
});
addEventListener("pageshow", scheduleSync);
// A tab switch to the calling tool may suspend animation frames.
document.addEventListener("visibilitychange", () => {
  if (document.hidden) flushPosition();
  if (document.hidden && frame) flushSelection();
});
identifier.onmousedown = event => event.preventDefault();
identifier.onclick = async () => {
  try {
    const epoch = generation;
    const id = await publishedId();
    if (epoch !== generation) return;
    await navigator.clipboard.writeText(id);
    message("已复制 ID");
  } catch {
    message("无法访问剪贴板");
  }
};
$("#tools").onmousedown = event => event.preventDefault();
$("#cancel").onclick = reset;
$("#copy").onclick = () => yank(generation);

async function yank(epoch) {
  let writing = false;
  try {
    let text;
    if (mode === "V") {
      const url = "copy/" + Math.min(anchor, current) + "/" + Math.max(anchor, current);
      const result = await fetch(url);
      if (!result.ok) throw Error();
      text = await result.text();
    } else if (inReader()) {
      text = clipboardText();
    } else {
      return;
    }
    if (epoch !== generation) return;
    if (!text) return message("选区没有可复制的文字");
    writing = true;
    await navigator.clipboard.writeText(text);
    if (epoch !== generation) return;
    reset();
    message("已复制选区");
  } catch {
    if (epoch === generation) message(writing ? "无法复制，请检查剪贴板权限" : "无法读取选区");
  }
}

// A jump can fetch a missing chunk. Apply subsequent motions to the loaded
// destination, including rapid ggVG and repeated j at a chunk boundary.
function cancelMotions() {
  generation++;
  navigation++;
  pendingG = false;
  keysPending = 0;
  keyQueue = Promise.resolve();
}
document.addEventListener("pointerdown", cancelMotions, true);

// The server searches the full Markdown snapshot. Only the destination
// block needs a DOM range. Keep the highlight independent of getSelection().
const findBar = $("#find-bar"), findQuery = $("#find-query"), findCount = $("#find-count");
let lastFind, findBackwards = false;
function toggleFind(show, backwards = false) {
  cancelMotions();
  findBar.hidden = !show;
  $("#find-toggle").setAttribute("aria-expanded", show);
  if (show) {
    if (narrow.matches && !toc.hidden) showOutline(false);
    findBackwards = backwards;
    findQuery.placeholder = backwards ? "向前搜索，回车跳转" : "搜索全文，回车跳转";
    findQuery.focus();
    findQuery.select();
  } else {
    clearHit();
    article.focus({preventScroll: true});
  }
}

function clearHit() {
  activeHit = undefined;
  CSS.highlights?.delete("found");
  for (const el of article.querySelectorAll(".found-object")) el.classList.remove("found-object");
}

function showHit(block, hit, reveal = true) {
  clearHit();
  activeHit = hit;
  const range = document.createRange();
  let offset = 0, first;
  // Source positions omit whitespace, whose representation differs between
  // text nodes, table cells and the terminal. DOM endpoints use UTF-16.
  function visit(node) {
    if (offset >= hit.end) return;
    const text = node.nodeType === Node.TEXT_NODE;
    if (!text && !node.hasAttribute("data-literal")) {
      for (const child of node.childNodes) {
        visit(child);
        if (offset >= hit.end) break;
      }
      return;
    }
    const value = text ? node.data : node.dataset.alt ?? node.dataset.literal;
    let i = 0;
    for (const c of value) {
      const start = i;
      i += c.length;
      if (/\p{White_Space}/u.test(c)) continue;
      if (offset === hit.start) {
        first = text ? node.parentElement : node;
        if (text) range.setStart(node, start);
        else range.setStartBefore(node);
      }
      if (!text && offset >= hit.start) node.classList.add("found-object");
      if (++offset === hit.end) {
        if (text) range.setEnd(node, i);
        else range.setEndAfter(node);
        break;
      }
    }
  }
  visit(block);
  if (!first || range.collapsed) return;
  if (CSS.highlights) CSS.highlights.set("found", new Highlight(range));
  else first.classList.add("found-object");
  const diagram = first.closest("pre:has(code.language-mermaid)");
  if (diagram) diagram.classList.add("found-object");
  if (!reveal) return;
  caret = range.cloneRange();
  caret.collapse(true);
  const rect = range.getClientRects()[0] ?? first.getBoundingClientRect();
  const pane = first.closest(".table-scroll, pre > code");
  if (pane) {
    const box = pane.getBoundingClientRect();
    if (rect.left < box.left || rect.right > box.right) {
      pane.scrollLeft += rect.left - box.left - box.width / 3;
    }
  }
  if (rect.height) scrollBy(0, rect.top - (innerHeight - Math.min(rect.height, innerHeight / 2)) / 2);
}

async function searchDocument(query, backwards, repeat, interaction) {
  if (!query) return;
  const token = ++navigation;
  const origin = currentVisible() ? current : +(visibleBlock()?.dataset.id ?? current);
  const previous = lastFind?.hit;
  let index;
  if (repeat && previous && previous.block === origin && lastFind.query === query) {
    index = (previous.index + (backwards ? -1 : 1) + previous.total) % previous.total;
  }
  findBar.hidden = false;
  $("#find-toggle").setAttribute("aria-expanded", true);
  findQuery.value = query;
  findCount.textContent = "…";
  try {
    const response = await fetch("search", {
      method: "POST", headers: {"Content-Type": "application/json"},
      body: JSON.stringify({query, from: origin, backwards, index})
    });
    if (!response.ok) throw Error();
    const hit = await response.json();
    if (token !== navigation) return;
    lastFind = {query, hit, backwards: findBackwards};
    if (!hit) {
      clearHit();
      findCount.textContent = "无结果";
      return;
    }
    if (!await jump(hit.block, true, interaction, "", token)) {
      if (navigation === token) findCount.textContent = "加载失败";
      return;
    }
    if (navigation !== token) return;
    showHit(blocks[hit.block], hit);
    rememberPosition(interaction);
    findCount.textContent = hit.index + 1 + " / " + hit.total;
  } catch {
    if (token === navigation) findCount.textContent = "搜索失败";
  }
}

function submitFind(backwards) {
  const query = findQuery.value.trim();
  if (!query || new TextEncoder().encode(query).length > 512) {
    findCount.textContent = query ? "搜索词过长" : "";
    findQuery.focus();
    return;
  }
  cancelMotions();
  const repeat = lastFind?.query === query && findCount.textContent !== "";
  article.focus({preventScroll: true});
  keyQueue = searchDocument(query, backwards, repeat, performance.now());
}
$("#find-toggle").onclick = () => toggleFind(true);
$("#find-close").onclick = () => toggleFind(false);
$("#find-prev").onclick = () => submitFind(true);
findBar.onsubmit = event => { event.preventDefault(); submitFind(false); };
findQuery.oninput = () => {
  cancelMotions();
  findCount.textContent = "";
};

document.addEventListener("keydown", async event => {
  if (widthPanel.matches(":popover-open") || event.isComposing) return;
  const mod = event.ctrlKey || event.metaKey;
  if (mod && !event.altKey && !event.shiftKey && event.key.toLowerCase() === "f") {
    event.preventDefault();
    toggleFind(true);
    return;
  }
  if (!findBar.hidden && event.key === "Escape" && (findBar.contains(event.target) || (!mode && !inReader()))) {
    event.preventDefault();
    toggleFind(false);
    return;
  }
  if (event.target === findQuery || (!findBar.hidden && event.target === article && !mode)) {
    if (event.key === "Enter" && !mod && !event.altKey) {
      event.preventDefault();
      submitFind(findBackwards !== event.shiftKey);
      return;
    }
    if (event.target === findQuery) return;
  }
  if (!mod && !event.altKey && (event.key === "/" || event.key === "?")) {
    event.preventDefault();
    toggleFind(true, event.key === "?");
    return;
  }
  if ((virtual || keysPending) && (event.ctrlKey || event.metaKey) && !event.altKey &&
      !event.shiftKey && event.key.toLowerCase() === "c") {
    event.preventDefault();
    // During a cold ggVG, the native range may still be just the first block.
    const motions = keyQueue;
    try {
      await motions;
      if (motions !== keyQueue || !mode) return;
      const requested = await publishedId();
      if (motions !== keyQueue || requested === identifier.dataset.session) return;
      const result = await (await fetch("selection")).json();
      if (motions !== keyQueue) return;
      if (!result || result.selection_id !== requested || requested !== identifier.textContent) {
        return message("选区已变化，请重新复制");
      }
      await navigator.clipboard.writeText(result.text);
      message("已复制选区");
    } catch { message("无法复制选区"); }
    return;
  }
  if (!totalBlocks || mod || event.altKey) return;
  const key = ({ArrowLeft: "h", ArrowRight: "l", ArrowDown: "j", ArrowUp: "k"})[event.key] || event.key;
  if (key === "t" && headings.length) {
    event.preventDefault();
    pendingG = false;
    if (!event.repeat) showOutline(toc.hidden);
    return;
  }
  if (key === "Escape" && narrow.matches && !toc.hidden) {
    showOutline(false);
    return;
  }
  if (key === "Escape") {
    cancelMotions();
    reset();
    return;
  }
  if (!["h", "j", "k", "l", "v", "V", "y", "g", "G", "[", "]", "o", "0", "$", "Backspace", "n", "N"].includes(key)) {
    if (!event.repeat && key !== "Shift") pendingG = false;
    return;
  }
  event.preventDefault();
  // Use the time of the key, even if its destination chunk loads later.
  const interaction = performance.now();
  const epoch = generation;
  keysPending++;
  keyQueue = keyQueue.then(() => {
    if (epoch === generation) return motion(key, event.repeat, epoch, interaction);
  }).catch(error => {
    console.error(error);
    message("移动失败，请重试");
  }).finally(() => {
    if (epoch === generation) keysPending--;
  });
});

async function motion(key, repeat, epoch, interaction) {
  if (!mode && ["j", "k", "h", "l", "v", "V", "[", "]", "g", "G"].includes(key)) syncViewport();
  const goStart = key === "g" && pendingG;
  pendingG = key === "g" && !goStart;
  if (key === "y") return repeat ? undefined : yank(epoch);
  if (key === "n" || key === "N") {
    if (!lastFind) return message("请先按 / 搜索");
    findBackwards = lastFind.backwards;
    return searchDocument(lastFind.query, lastFind.backwards !== (key === "N"), true, interaction);
  }
  if (!mode && key === "Backspace" && (history.state || location.pathname.includes("/doc/"))) {
    history.back();
    return;
  }
  if (mode !== "v" && (goStart || key === "G")) {
    const id = goStart ? 0 : totalBlocks - 1;
    if (mode !== "V") return jump(id, true, interaction);
    if (await ensure(id) && epoch === generation && mode === "V") { setCurrent(id); paint(); }
    return;
  }
  if (!blocks[current]) return;
  if (key === "v" || key === "V") {
    if (!repeat) visual(key);
  } else if (mode && key === "o") {
    if (mode === "V") {
      const previous = anchor;
      if (!blocks[previous] && !await ensure(previous)) return;
      if (epoch !== generation || mode !== "V") return;
      anchor = current;
      setCurrent(previous);
    } else {
      [head, anchor] = [anchor, head];
      caret = head;
      setCurrent(+blockOf(head.startContainer).dataset.id);
    }
    paint();
  } else if ((!mode && ["h", "l", "0", "$"].includes(key)) ||
             (mode === "v" && ["h", "j", "k", "l", "0", "$"].includes(key))) {
    if (!mode) head = caret ?? startOf(blocks[current]);
    const direction = ["h", "k", "0"].includes(key) ? "backward" : "forward";
    const unit = "jk".includes(key) ? "line" : "0$".includes(key) ? "lineboundary" : "character";
    head = moved(head, direction, unit);
    if (key === "$") head = moved(head, "backward", "character");
    head = characterPoint(head, key === "l");
    caret = head;
    const target = blockOf(head.startContainer);
    if (target) setCurrent(+target.dataset.id);
    if (mode) paint();
    else {
      const end = moved(head, "forward", "character");
      const cursor = head.cloneRange();
      cursor.setEnd(end.startContainer, end.startOffset);
      CSS.highlights?.set("caret", new Highlight(cursor));
      select(head.cloneRange());
    }
  } else if (key === "j" || key === "k") {
    const next = current + (key === "j" ? 1 : -1);
    if (mode === "V") {
      if (!blocks[next] && !await ensure(next)) return;
      if (epoch === generation && mode === "V") { setCurrent(next); paint(); }
    } else return jump(next, false, interaction);
  } else if (!mode && (key === "]" || key === "[")) {
    const target = key === "]" ? headings.find(h => h.i > current) : headings.findLast(h => h.i < current);
    if (target) return jump(target.i, true, interaction);
  }
}

// Initial navigation may synchronously reset a selection in the first chunk.
async function startReading() {
  const initialBlock = new URLSearchParams(location.search).get("block");
  if (location.hash || history.state) return restoreLocation(history.state);
  if (initialBlock !== null && /^\d+$/.test(initialBlock) && +initialBlock < totalBlocks) {
    history.replaceState({block: +initialBlock}, "", location.pathname);
    return restoreLocation(history.state);
  }
  if (!saveProgress) return;
  const token = navigation;
  const saved = await (await fetch("progress")).json();
  if (!saved || token !== navigation || scrollY || !await jump(saved.block)) return;
  const rect = blocks[saved.block].getBoundingClientRect();
  // Keep a short paragraph in view. For long blocks return to the same
  // fraction, even when the size of the viewport or the font has changed.
  if (saved.viewport != null || saved.fraction > 0) {
    const y = saved.viewport != null ? saved.viewport * innerHeight : 90;
    scrollBy(0, rect.top + saved.fraction * rect.height - y);
  }
}
keyQueue = startReading().catch(() => message("无法恢复阅读进度")).finally(() => {
  // Simply opening an existing link or an idle tab must not overwrite a
  // newer position in another window.
  lastPosition = readingPosition();
  tracking = saveProgress;
});
