//! Block-local terminal layout. Positions use display cells, never UTF-8 offsets.
mod table;

use crate::{
    document::alt_text,
    links::{external, relative},
    math,
    picture::{self, Bounds, Picture},
    session::Session,
};
use pulldown_cmark::{Event, Tag, TagEnd};
use std::{
    fmt::Write,
    io::{self, Write as IoWrite},
    sync::Arc,
};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Config {
    pub width: usize,
    pub height: usize,
    pub cell: (u32, u32),
    pub images: bool,
    pub style: bool,
}
impl Config {
    pub fn bounds(&self, indent: usize) -> Bounds {
        Bounds {
            cols: self.width.saturating_sub(indent),
            rows: self.height.saturating_sub(1).clamp(1, 20),
            cell: self.cell,
        }
    }
}
pub fn clean(s: &str) -> String {
    s.chars()
        .filter(|c| !c.is_control() || matches!(*c, '\n' | '\t'))
        .collect::<String>()
        .replace('\t', "    ")
}
pub fn truncate(s: &str, cols: usize) -> &str {
    let mut n = 0;
    for (i, c) in s.grapheme_indices(true) {
        n += c.width();
        if n > cols {
            return &s[..i];
        }
    }
    s
}
const BOLD: u16 = 1;
const DIM: u16 = 2;
const EM: u16 = 4;
const UNDER: u16 = 8;
const STRIKE: u16 = 16;
const CYAN: u16 = 32;
const INVERT: u16 = 64;
const WEB: u16 = 128;
const FILE: u16 = 256;
const DECORATION: u16 = 512;

#[derive(Default, Clone, PartialEq)]
struct Style {
    attrs: u16,
    link: Option<Arc<str>>,
}
#[derive(Clone)]
struct Run {
    style: Style,
    text: String,
}
#[derive(Clone)]
pub struct Graphic {
    pub image: Arc<Picture>,
    pub offset: usize,
    pub indent: usize,
    pub label: Arc<str>,
}
#[derive(Clone, Default)]
pub struct Row {
    runs: Vec<Run>,
    pub width: usize,
    pub soft: bool,
    pub graphic: Option<Graphic>,
}
impl Row {
    fn append(&mut self, text: &str, w: usize, style: &Style) {
        if self.runs.last().is_none_or(|r| r.style != *style) {
            self.runs.push(Run {
                style: style.clone(),
                text: String::new(),
            });
        }
        self.runs.last_mut().unwrap().text.push_str(text);
        self.width += w;
    }
    pub fn blank(&self) -> bool {
        self.graphic.is_none() && self.runs.iter().all(|r| r.text.trim().is_empty())
    }
    // Like Vim, separate identifiers from runs of punctuation. CJK and emoji
    // provide individual stops. A soft wrap is not itself a word boundary.
    pub fn word_starts(&self, previous: Option<&Row>) -> impl Iterator<Item = usize> {
        fn class(g: &str) -> u8 {
            let c = g.chars().next().unwrap();
            if c.is_whitespace() {
                0
            } else if g.width() > 1 && !c.is_ascii() {
                3
            } else if c.is_alphanumeric() || c == '_' {
                1
            } else {
                2
            }
        }
        let mut last = previous
            .filter(|_| self.soft)
            .and_then(|r| r.content_cells().last())
            .map_or(0, |(_, g, _)| class(g));
        self.content_cells().filter_map(move |(x, g, _)| {
            let kind = class(g);
            let start = kind > 0 && (kind == 3 || kind != last);
            last = kind;
            start.then_some(x)
        })
    }
    fn cells(&self) -> impl Iterator<Item = (usize, &str, &Style)> {
        self.runs
            .iter()
            .flat_map(|r| r.text.graphemes(true).map(move |s| (s, &r.style)))
            .scan(0, |pos, (g, style)| {
                let start = *pos;
                *pos += g.width();
                Some((start, g, style))
            })
    }
    // Link indicators have screen coordinates for mouse hits but do not
    // participate in keyboard motions or become part of selected text.
    fn content_cells(&self) -> impl Iterator<Item = (usize, &str, &Style)> {
        self.cells().filter(|(_, _, s)| s.attrs & DECORATION == 0)
    }
    pub fn snap(&self, x: usize) -> usize {
        self.content_cells()
            .take_while(|(n, _, _)| *n <= x)
            .last()
            .map_or(0, |t| t.0)
    }
    pub fn next_col(&self, x: usize) -> usize {
        self.content_cells()
            .find(|t| t.0 > x)
            .map_or_else(|| self.snap(x), |t| t.0)
    }
    pub fn link(&self, x: usize) -> Option<Arc<str>> {
        self.cells()
            .find(|(n, c, _)| x >= *n && x < n + c.width())?
            .2
            .link
            .clone()
    }
    pub fn targets(&self) -> impl Iterator<Item = Arc<str>> + '_ {
        self.runs
            .iter()
            .filter_map(|r| r.style.link.clone())
            .filter(|s| s.starts_with('#') || external(s) || relative(s).is_some())
    }
    pub fn draw(&self, out: &mut String, style: bool, highlight: Option<(usize, usize)>) {
        let mut active = 0;
        let mut link = None;
        for (x, g, run) in self.cells() {
            let mut flags = if style { run.attrs } else { 0 };
            if highlight.is_some_and(|(a, b)| x >= a && x <= b) {
                flags |= INVERT
            }
            let target = run.link.as_deref().filter(|href| style && external(href));
            if link != target {
                if link.is_some() {
                    out.push_str("\x1b]8;;\x1b\\")
                }
                if let Some(url) = target {
                    write!(out, "\x1b]8;;{url}\x1b\\").unwrap()
                }
                link = target;
            }
            if flags != active {
                if active != 0 {
                    out.push_str("\x1b[0m")
                }
                for (flag, seq) in [
                    (BOLD, 1),
                    (DIM, 2),
                    (EM, 3),
                    (UNDER, 4),
                    (STRIKE, 9),
                    (CYAN, 36),
                    (WEB, 35),
                    (FILE, 34),
                    (INVERT, 7),
                ] {
                    if flags & flag != 0 {
                        write!(out, "\x1b[{seq}m").unwrap();
                    }
                }
                active = flags;
            }
            out.push_str(g);
        }
        if active != 0 {
            out.push_str("\x1b[0m")
        }
        if link.is_some() {
            out.push_str("\x1b]8;;\x1b\\")
        }
    }
}

struct Lines {
    cfg: Config,
    rows: Vec<Row>,
    current: Row,
    style: Style,
}
impl Lines {
    fn flush(&mut self) {
        if !self.current.runs.is_empty() {
            self.newline()
        }
    }
    fn newline(&mut self) {
        self.rows.push(std::mem::take(&mut self.current));
    }
    fn text(&mut self, text: &str) {
        // Keep words together where possible. Never discard whitespace:
        // joining soft rows must reconstruct the original selection.
        if self.current.width + text.len() > self.cfg.width && text.contains(' ') {
            for word in text.split_word_bounds() {
                let width = word.width();
                if width <= self.cfg.width
                    && self.current.width + width > self.cfg.width
                    && !word.trim().is_empty()
                {
                    self.newline();
                    self.current.soft = true;
                }
                self.graphemes(word);
            }
        } else {
            self.graphemes(text);
        }
    }
    fn graphemes(&mut self, text: &str) {
        for g in text.graphemes(true) {
            if g == "\n" {
                self.newline();
                continue;
            }
            let w = g.width();
            if self.current.width > 0 && self.current.width + w > self.cfg.width {
                self.newline();
                self.current.soft = true;
            }
            self.current.append(g, w, &self.style);
        }
    }
    fn graphic(&mut self, image: Arc<Picture>, indent: usize, label: String) {
        self.flush();
        let label: Arc<str> = label.into();
        for offset in 0..image.rows {
            self.rows.push(Row {
                graphic: Some(Graphic {
                    image: image.clone(),
                    indent,
                    offset,
                    label: label.clone(),
                }),
                ..Default::default()
            });
        }
    }
    fn formula(&mut self, raw: &str) {
        self.flush();
        let bounds = self.cfg.bounds(2);
        let rendered = math::unicode(raw, Some(bounds.cols));
        let source = math::body(raw);
        if self.cfg.images
            && (rendered.is_none()
                || source.matches("frac").count() + source.matches("\\sqrt").count() > 1)
            && let Some(pic) = bounds.formula(source)
        {
            self.graphic(pic, 2, clean(raw));
            return;
        }
        let old = self.style.attrs;
        self.style.attrs |= CYAN;
        for line in clean(rendered.as_deref().unwrap_or(raw)).lines() {
            self.text("  ");
            self.text(line);
            self.newline();
        }
        self.style.attrs = old;
    }
}

pub fn render(s: &Session, i: usize, cfg: Config) -> Vec<Row> {
    render_events(s, s.doc.events(i), cfg, false)
}

fn render_events(s: &Session, events: Vec<Event<'static>>, cfg: Config, in_cell: bool) -> Vec<Row> {
    let mut lines = Lines {
        cfg,
        rows: vec![],
        current: Row::default(),
        style: Style::default(),
    };
    let mut events = events.into_iter();
    let mut lists = Vec::<Option<u64>>::new();
    let mut quotes = 0;
    let mut code = false;
    let mut stack = vec![];
    while let Some(e) = events.next() {
        match e {
            Event::Start(Tag::Table(a)) => table::render(s, &mut lines, &a, &mut events),
            Event::Start(Tag::Image { dest_url, .. }) => {
                let alt = clean(&alt_text(&mut events));
                let src = clean(&dest_url);
                if in_cell {
                    lines.text(&format!("![{alt}]({src})"));
                    continue;
                }
                lines.flush();
                if cfg.images
                    && let Some(pic) =
                        picture::local(&s.base, &src).and_then(|img| cfg.bounds(0).fit(img, false))
                {
                    lines.graphic(pic, 0, format!("![{alt}]({src})"));
                } else {
                    let kind = if cfg.images {
                        "image unavailable"
                    } else {
                        "image"
                    };
                    lines.text(&format!(
                        "[{kind}: {}]",
                        if alt.is_empty() { &src } else { &alt }
                    ));
                    lines.flush();
                }
            }
            Event::Start(t) => {
                stack.push(lines.style.clone());
                match t {
                    Tag::Heading { .. } => lines.style.attrs |= BOLD | UNDER,
                    Tag::Strong => lines.style.attrs |= BOLD,
                    Tag::Emphasis => lines.style.attrs |= EM,
                    Tag::Strikethrough => lines.style.attrs |= STRIKE,
                    Tag::CodeBlock(_) => {
                        lines.flush();
                        code = true;
                        lines.style.attrs |= DIM;
                    }
                    Tag::Link { dest_url, .. } => {
                        let url = clean(&dest_url).replace('\n', "");
                        lines.style.attrs |= if external(&url) {
                            UNDER | WEB
                        } else if url.starts_with('#') {
                            UNDER | CYAN
                        } else if relative(&url).is_some() {
                            UNDER | FILE
                        } else {
                            DIM
                        };
                        lines.style.link = Some(url.into());
                    }
                    Tag::BlockQuote(_) => quotes += 1,
                    Tag::Paragraph if quotes > 0 => lines.text(&"│ ".repeat(quotes)),
                    Tag::List(n) => {
                        lines.flush();
                        lists.push(n);
                    }
                    Tag::Item => {
                        lines.flush();
                        lines.text(&"  ".repeat(lists.len().saturating_sub(1)));
                        if let Some(Some(n)) = lists.last_mut() {
                            lines.text(&format!("{n}. "));
                            *n = n.saturating_add(1);
                        } else {
                            lines.text("• ")
                        }
                    }
                    _ => {}
                }
            }
            Event::End(t) => {
                let finished = std::mem::replace(&mut lines.style, stack.pop().unwrap_or_default());
                match t {
                    TagEnd::List(_) => {
                        lists.pop();
                        lines.flush();
                    }
                    TagEnd::BlockQuote(_) => {
                        quotes -= 1;
                        lines.flush();
                    }
                    TagEnd::CodeBlock => {
                        code = false;
                        lines.flush();
                    }
                    TagEnd::Item | TagEnd::Paragraph | TagEnd::Heading(_) => lines.flush(),
                    TagEnd::Link => {
                        if let Some(href) = finished.link.as_ref().filter(|s| !s.is_empty()) {
                            if !cfg.style || finished.attrs & (WEB | FILE | CYAN) == 0 {
                                lines.text(&format!(" ({href})"))
                            } else if finished.attrs & (WEB | FILE) != 0
                                && lines.current.width < cfg.width
                            {
                                let arrow = if finished.attrs & WEB != 0 {
                                    "↗"
                                } else {
                                    "→"
                                };
                                let mut marker = finished;
                                marker.attrs |= DECORATION;
                                lines.current.append(arrow, arrow.width(), &marker);
                            }
                        }
                    }
                    _ => {}
                }
            }
            Event::Text(t) | Event::Html(t) | Event::InlineHtml(t) => {
                let t = clean(&t);
                if code {
                    for part in t.split_inclusive('\n') {
                        if lines.current.width == 0 {
                            lines.text("  ")
                        }
                        lines.text(part);
                    }
                } else {
                    lines.text(&t)
                }
            }
            Event::Code(ref t) | Event::InlineMath(ref t) => {
                let old = lines.style.attrs;
                if matches!(e, Event::Code(_)) {
                    lines.style.attrs |= DIM;
                    lines.text(&clean(t))
                } else {
                    lines.style.attrs |= CYAN;
                    lines.text(&clean(
                        &math::unicode(t, None).unwrap_or_else(|| t.to_string()),
                    ))
                }
                lines.style.attrs = old;
            }
            Event::DisplayMath(t) => lines.formula(&t),
            Event::SoftBreak | Event::HardBreak => {
                lines.flush();
                if quotes > 0 {
                    lines.text(&"│ ".repeat(quotes));
                }
            }
            Event::Rule => {
                lines.text(&"─".repeat(cfg.width.min(40)));
                lines.flush();
            }
            _ => {}
        }
    }
    lines.flush();
    if lines.rows.is_empty() {
        lines.newline()
    }
    lines.rows
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug, Default, Hash)]
pub struct Point {
    pub block: usize,
    pub row: usize,
    pub col: usize,
}
impl Point {
    pub fn line(mut self) -> Self {
        self.col = 0;
        self
    }
}
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Selection {
    pub a: Point,
    pub b: Point,
    pub linewise: bool,
    pub cfg: Config,
}
impl Selection {
    pub fn new(a: Point, b: Point, linewise: bool, cfg: Config) -> Self {
        let (a, b) = if linewise {
            (a.line(), b.line())
        } else {
            (a, b)
        };
        Self {
            a: a.min(b),
            b: a.max(b),
            linewise,
            cfg,
        }
    }
    pub fn bounds(&self, p: Point) -> Option<(usize, usize)> {
        let p = p.line();
        if p < self.a.line() || p > self.b.line() {
            return None;
        }
        let start = if p == self.a.line() { self.a.col } else { 0 };
        let stop = if !self.linewise && p == self.b.line() {
            self.b.col
        } else {
            usize::MAX
        };
        Some((start, stop))
    }
    pub fn extract(&self, s: &Session) -> Option<(String, usize, usize)> {
        let mut parts = vec![];
        let mut first = None;
        let mut last = 0;
        let mut i = self.a.block;
        while i <= self.b.block {
            if i > self.a.block && i < self.b.block {
                let stop = (i + 64).min(self.b.block);
                if let Some(p) = s.doc.prose(i, stop) {
                    first.get_or_insert(i);
                    last = stop - 1;
                    parts.push(p);
                    i = stop;
                    continue;
                }
            }
            // A complete table is a logical grid, independent of the viewport.
            // Partial selections still use the exact cells highlighted on screen.
            let table_from_start = s.doc.blocks[i].0 == "table"
                && (i > self.a.block || (self.a.row == 0 && self.a.col == 0));
            let rows = std::cell::LazyCell::new(|| render(s, i, self.cfg));
            if table_from_start
                && (i < self.b.block
                    || (self.b.row >= rows.len() - 1
                        && (self.linewise || self.b.col >= rows.last()?.snap(usize::MAX))))
            {
                first.get_or_insert(i);
                last = i;
                parts.push(s.doc.literal(i));
                i += 1;
                continue;
            }
            let mut text = String::new();
            for (row, line) in rows.iter().enumerate() {
                let p = Point {
                    block: i,
                    row,
                    col: 0,
                };
                let Some((lo, hi)) = self.bounds(p) else {
                    continue;
                };
                if let Some(g) = &line.graphic
                    && g.offset > 0
                    && p != self.a.line()
                {
                    continue;
                }
                if !text.is_empty() && !line.soft {
                    text.push('\n')
                }
                if let Some(g) = &line.graphic {
                    text.push_str(&g.label)
                } else {
                    for (n, c, _) in line.content_cells() {
                        if (lo..=hi).contains(&n) {
                            text.push_str(c)
                        }
                    }
                }
            }
            if !text.is_empty() {
                first.get_or_insert(i);
                last = i;
                parts.push(text);
            }
            i += 1;
        }
        Some((parts.join("\n\n"), first?, last))
    }
}
pub fn print(s: &Session, cfg: Config) -> io::Result<()> {
    let mut stdout = io::BufWriter::new(io::stdout().lock());
    for i in 0..s.doc.len() {
        if i > 0 {
            writeln!(stdout)?;
        }
        let mut buffer = String::new();
        for row in render(s, i, cfg) {
            if let Some(g) = row.graphic {
                if g.offset == 0 {
                    buffer.push_str(&" ".repeat(g.indent));
                    g.image.transmit(&mut buffer, None);
                }
            } else {
                row.draw(&mut buffer, cfg.style, None)
            }
            buffer.push('\n');
        }
        stdout.write_all(buffer.as_bytes())?;
    }
    stdout.flush()
}
