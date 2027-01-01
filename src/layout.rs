//! Block-local terminal layout. Positions use display cells, never UTF-8 offsets.
mod clipboard;
mod panel;
mod position;
mod search;
mod table;

use crate::{
    document::alt_text,
    links::{external, relative},
    math,
    picture::{self, Bounds, Picture},
    session::Session,
};
use clipboard::Literal;
pub use position::Location;
use pulldown_cmark::{Event, Tag, TagEnd};
pub use search::{Mark, mark, source_at};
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
    pub text_sizing: bool,
}
impl Config {
    pub const UNBOUNDED_WIDTH: usize = usize::MAX / 4;
}
pub fn clean(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut stop = 0;
    for c in s.chars() {
        match c {
            '\n' => {
                out.push(c);
                stop = out.len();
            }
            '\t' => {
                // Keep four-column tab stops in sync with the HTML reader.
                let spaces = 4 - out[stop..].width() % 4;
                out.extend(std::iter::repeat_n(' ', spaces));
                stop = out.len();
            }
            _ if !c.is_control() => out.push(c),
            _ => {}
        }
    }
    out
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
// Layout-only text which remains selectable, e.g. a table's grid lines.
const GENERATED: u16 = 1024;
const FOUND: u16 = 2048;
const MATCH_COLOR: &str = "\x1b[38;2;33;37;31;48;2;255;207;99m";

#[derive(Clone, Copy)]
pub enum Highlight {
    Selected((usize, usize)),
    Found((usize, usize)),
}
impl Highlight {
    fn covers(self, x: usize) -> bool {
        let (lo, hi) = match self {
            Self::Selected(range) | Self::Found(range) => range,
        };
        (lo..=hi).contains(&x)
    }
}

#[derive(Default, Clone, PartialEq)]
struct Style {
    attrs: u16,
    // Wrapped table cells interleave on screen. Retain their reading order.
    cell: u32,
    math: math::Format,
    // Keep one identity across the styles, rows and wraps of a formula.
    object: Option<Literal>,
    tone: crate::code::Tone,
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
    link: Option<Arc<str>>,
}

// Prefixes follow container order. A quote in an item starts with "• │ ",
// while an item in a quote starts with "│ • ". Only the first line has a bullet.
#[derive(Clone, Default, PartialEq)]
struct Margin {
    text: Option<Arc<str>>,
    width: usize,
}
impl Margin {
    fn text(&self) -> &str {
        self.text.as_deref().unwrap_or_default()
    }
    fn append(&self, label: &str) -> Self {
        Self {
            text: Some(format!("{}{label}", self.text()).into()),
            width: self.width + label.width(),
        }
    }
}

#[derive(Clone, Default)]
pub struct Row {
    runs: Vec<Run>,
    panel: Option<Arc<panel::Panel>>,
    margin: Margin,
    // Visual padding for the whole display block, never selected as text.
    indent: usize,
    literal: Option<Literal>,
    pub width: usize,
    pub soft: bool,
    wrap_spaces: usize,
    pub graphic: Option<Graphic>,
}
impl Row {
    pub fn inset(&self) -> usize {
        self.margin.width + self.panel_inset() + self.indent
    }
    pub fn cursor_col(&self, col: usize) -> usize {
        // The Kitty placement covers the terminal cursor. Keep it in the
        // first text column beside the image, after any list or quote prefix.
        if self.graphic.is_some() {
            self.margin.width
        } else {
            self.inset() + col
        }
    }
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
            .filter(|r| self.soft && r.wrap_spaces == 0)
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
                *pos += style.math.width(g);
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
    pub fn screen_link(&self, x: usize) -> Option<Arc<str>> {
        self.link(x.checked_sub(self.inset())?)
    }
    pub fn link(&self, x: usize) -> Option<Arc<str>> {
        if let Some(g) = &self.graphic {
            return g.link.clone().filter(|_| x < g.image.cols);
        }
        self.cells()
            .find(|(n, c, s)| x >= *n && x < n + s.math.width(c))?
            .2
            .link
            .clone()
    }
    pub fn targets(&self) -> impl Iterator<Item = Arc<str>> + '_ {
        self.runs
            .iter()
            .filter_map(|r| r.style.link.clone())
            .chain(self.graphic.iter().filter_map(|g| g.link.clone()))
            .filter(|s| s.starts_with('#') || external(s) || relative(s).is_some())
    }
    pub fn draw(&self, out: &mut String, style: bool, highlight: Option<Highlight>) {
        out.push_str(self.margin.text());
        if self.graphic.is_some() {
            if style && highlight.is_some() {
                out.push_str(if matches!(highlight, Some(Highlight::Found(_))) {
                    MATCH_COLOR
                } else {
                    "\x1b[7m"
                });
                out.push_str(" \x1b[0m");
            }
            return;
        }
        out.extend(std::iter::repeat_n(' ', self.indent));
        if let Some(panel) = &self.panel {
            if style {
                return self.draw_code(out, panel, highlight);
            }
            out.extend(std::iter::repeat_n(' ', self.panel_inset()));
        }
        let mut active = 0;
        let mut link = None;
        for (x, g, run) in self.cells() {
            let mut flags = if style { run.attrs } else { 0 };
            if let Some(mark) = highlight.filter(|h| h.covers(x)) {
                if style && matches!(mark, Highlight::Found(_)) {
                    flags = flags & (BOLD | EM | UNDER | STRIKE) | FOUND;
                } else {
                    flags |= INVERT;
                }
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
                if flags & FOUND != 0 {
                    out.push_str(MATCH_COLOR);
                }
                active = flags;
            }
            let size = match run.math {
                math::Format::Super => "n=2:d=3",
                math::Format::Sub => "n=2:d=3:v=1",
                math::Format::Calligraphic => "w=2",
                math::Format::Normal => "",
            };
            if style && !size.is_empty() {
                write!(out, "\x1b]66;{size};{g}\x1b\\").unwrap();
            } else {
                out.push_str(g);
            }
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
    continuation: Margin,
}
impl Lines {
    fn push_margin(&mut self, label: &str, repeat: bool) -> Margin {
        self.flush();
        let previous = self.continuation.clone();
        let budget = self.cfg.width.saturating_sub(2).min(self.cfg.width / 2);
        if previous.width + label.width() <= budget {
            self.current.margin = self.current.margin.append(label);
            self.continuation = if repeat {
                previous.append(label)
            } else {
                previous.append(&" ".repeat(label.width()))
            };
        } else if !repeat {
            // The marker itself still needs to be readable on very narrow screens.
            self.text(label);
        }
        previous
    }
    fn pop_margin(&mut self, previous: Margin) {
        if !self.current.runs.is_empty() || self.current.margin != self.continuation {
            self.newline();
        }
        self.current.margin = previous.clone();
        self.continuation = previous;
    }
    fn width(&self) -> usize {
        self.cfg.width - self.current.margin.width - self.current.indent
    }
    fn flush(&mut self) {
        if !self.current.runs.is_empty() {
            self.newline()
        }
    }
    fn newline(&mut self) {
        self.rows.push(std::mem::take(&mut self.current));
        self.current.margin = self.continuation.clone();
    }
    fn text(&mut self, text: &str) {
        // Keep words together where possible. Never discard whitespace:
        // joining soft rows must reconstruct the original selection.
        if self.current.width + text.len() > self.width() && text.contains(' ') {
            for word in text.split_word_bounds() {
                let width = self.style.math.width(word);
                let room = self.width().saturating_sub(self.current.width);
                if width > room && word.bytes().all(|b| b == b' ') {
                    // A space after the final cell should not create a blank row.
                    // Restore it when a selection spans the wrap.
                    self.graphemes(&word[..room]);
                    self.current.wrap_spaces += width - room;
                } else {
                    if width > room
                        && width <= self.cfg.width - self.continuation.width
                        && self.current.width > 0
                        && !word.trim().is_empty()
                    {
                        self.newline();
                        self.current.soft = true;
                    }
                    self.graphemes(word);
                }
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
            let w = self.style.math.width(g);
            if self.current.width > 0 && self.current.width + w > self.width() {
                self.newline();
                self.current.soft = true;
            }
            self.current.append(g, w, &self.style);
        }
    }
    fn finish_link(&mut self, mut style: Style) {
        let Some(href) = style.link.as_ref().filter(|s| !s.is_empty()) else {
            return;
        };
        let suffix = if !self.cfg.style || style.attrs & (WEB | FILE | CYAN) == 0 {
            format!(" ({href})")
        } else if style.attrs & (WEB | FILE) != 0 {
            style.attrs |= DECORATION;
            if style.attrs & WEB != 0 { "↗" } else { "→" }.into()
        } else {
            return;
        };
        let marker = style.attrs & DECORATION != 0;
        let width = suffix.width();
        // Images occupy their own rows. Attach a marker to a text placeholder
        // only when it fits, never emit a stray arrow on a line by itself.
        if self.current.runs.is_empty()
            && let Some(row) = self.rows.last_mut()
            && row.literal.is_some()
            && row.graphic.is_none()
            && row.runs.last().and_then(|r| r.style.link.as_ref()) == Some(href)
            && row.width + row.inset() + width <= self.cfg.width
        {
            let mut plain = self.style.clone();
            plain.attrs |= GENERATED;
            row.append(&suffix, width, if marker { &style } else { &plain });
        } else if !marker {
            let old = self.style.attrs;
            self.style.attrs |= GENERATED;
            self.text(if self.current.runs.is_empty() {
                suffix.trim_start()
            } else {
                &suffix
            });
            self.style.attrs = old;
        } else if !self.current.runs.is_empty() && self.current.width + width <= self.width() {
            self.current.append(&suffix, width, &style);
        }
    }
    fn graphic_bounds(&self) -> Bounds {
        // Match the column reserved at the right edge with a cursor gutter.
        Bounds {
            cols: self.width().saturating_sub(1),
            rows: self.cfg.height.saturating_sub(1).clamp(1, 20),
            cell: self.cfg.cell,
        }
    }
    fn centered_indent(&self, cols: usize) -> Option<usize> {
        // Piped output has no centre. In a terminal the last column is
        // outside the layout width, so round the left padding up.
        (self.cfg.width != Config::UNBOUNDED_WIDTH)
            .then(|| self.width().saturating_sub(cols).div_ceil(2))
    }
    fn graphic(&mut self, image: Arc<Picture>, label: Literal) {
        self.flush();
        let indent = self.centered_indent(image.cols).unwrap_or(0);
        for offset in 0..image.rows {
            self.current.indent = indent;
            self.current.literal = Some(label.clone());
            self.current.graphic = Some(Graphic {
                image: image.clone(),
                offset,
                link: self.style.link.clone(),
            });
            self.newline();
        }
    }
    fn math_line(&mut self, line: &math::Line) {
        for (format, text) in &line.runs {
            self.style.math = *format;
            self.text(&clean(text));
        }
        self.style.math = math::Format::Normal;
    }
    fn inline_formula(&mut self, raw: &str) {
        self.style.object = Some(Literal::formula(raw));
        if let Some(formula) = math::unicode(raw, None, self.cfg.text_sizing) {
            let width = formula.width();
            if width <= self.width() && self.current.width + width > self.width() {
                self.newline();
                self.current.soft = true;
            }
            for line in &formula.rows {
                self.math_line(line);
            }
        } else {
            self.text(&clean(raw));
        }
        self.style.object = None;
    }
    fn formula(&mut self, raw: &str) {
        self.flush();
        let bounds = self.graphic_bounds();
        let rendered = math::unicode(raw, Some(bounds.cols), self.cfg.text_sizing);
        if self.cfg.images
            && rendered.as_ref().is_none_or(|f| f.prefer_graphic)
            && let Some(pic) = bounds.formula(math::body(raw))
        {
            self.graphic(pic, Literal::formula(raw));
            return;
        }
        let old = self.style.attrs;
        self.style.attrs |= CYAN;
        self.style.object = Some(Literal::formula(raw));
        // Shift the whole formula together so fractions, matrices and
        // limits keep their internal alignment.
        let indent = rendered
            .as_ref()
            .and_then(|f| self.centered_indent(f.width()))
            .unwrap_or_else(|| 2.min(self.width().saturating_sub(1)));
        if let Some(formula) = rendered {
            for line in &formula.rows {
                self.current.indent = indent;
                self.math_line(line);
                self.newline();
            }
        } else {
            for line in clean(raw).lines() {
                self.current.indent = indent;
                self.text(line);
                self.newline();
            }
        }
        self.style.object = None;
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
        continuation: Margin::default(),
    };
    let mut events = events.into_iter();
    let mut lists = Vec::<Option<u64>>::new();
    let mut margins = vec![];
    let mut stack = vec![];
    while let Some(e) = events.next() {
        match e {
            Event::FootnoteReference(ref label)
            | Event::Start(Tag::FootnoteDefinition(ref label)) => {
                let definition = matches!(e, Event::Start(_));
                let (marker, href) = s.doc.note_marker(label, definition);
                let old = lines.style.clone();
                if let Some(href) = href {
                    lines.style.link = Some(href.into());
                    lines.style.attrs |= CYAN | UNDER;
                }
                lines.text(&marker);
                lines.style = old;
                if definition {
                    lines.text(" ");
                }
            }
            Event::End(TagEnd::FootnoteDefinition) => lines.flush(),
            Event::Start(Tag::CodeBlock(kind)) => {
                let (lang, source) = crate::code::block(kind, &mut events);
                lines.code(&lang, &source);
            }
            Event::Start(Tag::Table(a)) => table::render(s, &mut lines, &a, &mut events),
            Event::Start(Tag::Image { dest_url, .. }) => {
                let alt = clean(&alt_text(&mut events));
                let src = clean(&dest_url);
                let literal = Literal::image(&alt, &src);
                if in_cell {
                    lines.style.object = Some(literal.clone());
                    lines.text(literal.raw());
                    lines.style.object = None;
                    continue;
                }
                lines.flush();
                if cfg.images
                    && let Some(pic) = picture::local(&s.base, &src)
                        .and_then(|img| lines.graphic_bounds().fit(img, false))
                {
                    lines.graphic(pic, literal);
                } else {
                    let first = lines.rows.len();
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
                    for row in &mut lines.rows[first..] {
                        row.literal = Some(literal.clone());
                    }
                }
            }
            Event::Start(t) => {
                stack.push(lines.style.clone());
                match t {
                    Tag::Heading { .. } => lines.style.attrs |= BOLD | UNDER,
                    Tag::Strong => lines.style.attrs |= BOLD,
                    Tag::Emphasis => lines.style.attrs |= EM,
                    Tag::Strikethrough => lines.style.attrs |= STRIKE,
                    Tag::Link { dest_url, .. } => {
                        let url = clean(&dest_url).replace('\n', "");
                        lines.style.attrs |= if external(&url) {
                            UNDER | WEB
                        } else if url.starts_with('#') {
                            UNDER | CYAN
                        } else if relative(&url).is_some() {
                            if cfg.style && s.library.register(s, &url).is_none() {
                                lines.style.attrs |= DIM;
                                continue;
                            }
                            UNDER | FILE
                        } else {
                            DIM
                        };
                        lines.style.link = Some(url.into());
                    }
                    Tag::BlockQuote(_) => margins.push(lines.push_margin("│ ", true)),
                    Tag::List(n) => {
                        lines.flush();
                        lists.push(n);
                    }
                    Tag::Item => {
                        let marker = if let Some(Some(n)) = lists.last_mut() {
                            let marker = format!("{n}. ");
                            *n = n.saturating_add(1);
                            marker
                        } else {
                            "• ".to_owned()
                        };
                        margins.push(lines.push_margin(&marker, false));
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
                    TagEnd::BlockQuote(_) | TagEnd::Item => {
                        lines.pop_margin(margins.pop().unwrap_or_default());
                    }
                    TagEnd::Paragraph | TagEnd::Heading(_) => lines.flush(),
                    TagEnd::Link => lines.finish_link(finished),
                    _ => {}
                }
            }
            Event::Text(t) | Event::Html(t) | Event::InlineHtml(t) => lines.text(&clean(&t)),
            Event::Code(ref t) | Event::InlineMath(ref t) => {
                let old = lines.style.attrs;
                if matches!(e, Event::Code(_)) {
                    lines.style.attrs |= DIM;
                    lines.text(&clean(t))
                } else {
                    lines.style.attrs |= CYAN;
                    lines.inline_formula(t)
                }
                lines.style.attrs = old;
            }
            Event::DisplayMath(t) => lines.formula(&t),
            Event::SoftBreak | Event::HardBreak => lines.flush(),
            Event::Rule => {
                lines.text(&"─".repeat(lines.width().min(40)));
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
// Carry the script through soft wraps. Include the grouping only when
// the base was also selected, so selecting just the exponent still yields iπ.
#[derive(Default)]
struct SelectedScript {
    kind: math::Format,
    grouped: bool,
}
impl SelectedScript {
    fn switch(&mut self, text: &mut String, next: math::Format) {
        if self.kind == next {
            return;
        }
        if self.grouped {
            text.push('}');
        }
        self.kind = next;
        self.grouped = matches!(next, math::Format::Super | math::Format::Sub)
            && !text.is_empty()
            && !text.ends_with(char::is_whitespace);
        if self.grouped {
            text.push_str(if next == math::Format::Super {
                "^{"
            } else {
                "_{"
            });
        }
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
    fn row_prefix(&self, text: &mut String, block: usize, rows: &[Row], row: usize) {
        let line = &rows[row];
        if !text.is_empty() {
            if line.soft && row > 0 {
                text.extend(std::iter::repeat_n(' ', rows[row - 1].wrap_spaces));
            } else {
                text.push('\n');
            }
        }
        let first = (block, row) == (self.a.block, self.a.row);
        if !line.soft && (self.linewise || !first) && line.margin.width > 0 {
            let prefix = line.margin.text().replace("│ ", "");
            text.push_str(if text.is_empty() {
                prefix.trim_start()
            } else {
                &prefix
            });
        }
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
            // Whole tables and code blocks retain source tabs. Partial selections
            // still use the exact cells highlighted on screen.
            let literal_from_start = matches!(s.doc.blocks[i].0, "table" | "fence" | "code_block")
                && (i > self.a.block || (self.a.row == 0 && self.a.col == 0));
            let rows = std::cell::LazyCell::new(|| render(s, i, self.cfg));
            if literal_from_start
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
            let mut script = SelectedScript::default();
            for (row, line) in rows.iter().enumerate() {
                let p = Point {
                    block: i,
                    row,
                    col: 0,
                };
                let Some((lo, hi)) = self.bounds(p) else {
                    continue;
                };
                if let Some(literal) = &line.literal
                    && row > 0
                    && p != self.a.line()
                    && rows[row - 1].literal.as_ref() == Some(literal)
                {
                    continue;
                }
                if !line.soft || row > 0 && rows[row - 1].wrap_spaces > 0 {
                    script.switch(&mut text, math::Format::Normal);
                }
                self.row_prefix(&mut text, i, &rows, row);
                if let Some(literal) = &line.literal {
                    text.push_str(&clean(literal.raw()))
                } else {
                    for (n, c, style) in line.content_cells() {
                        if (lo..=hi).contains(&n) {
                            script.switch(&mut text, style.math);
                            text.push_str(c);
                        }
                    }
                }
            }
            script.switch(&mut text, math::Format::Normal);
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
                buffer.push_str(row.margin.text());
                if g.offset == 0 {
                    buffer.push_str(&" ".repeat(row.indent));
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
