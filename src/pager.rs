//! Terminal viewport. A position is always relative to one document block,
//! so jumping or dragging across evicted layouts does not pin the entire range.
mod find;
mod keys;
mod toc;
use crate::{
    STOP,
    layout::{self, Config, Location, Point, Row, Selection},
    links, progress,
    session::{Session, Span},
    tty::Screen,
    web,
};
use base64::{display::Base64Display, engine::general_purpose::STANDARD};
use crossterm::{
    event::{Event, KeyEventKind, MouseButton, MouseEvent, MouseEventKind as Mouse},
    terminal,
};
use keys::Action;
use lru::LruCache;
use std::{
    collections::{HashMap, VecDeque},
    fmt::Write as _,
    io::{self, Write as _},
    sync::{Arc, atomic::Ordering},
    time::{Duration, Instant},
};

pub fn measure(style: bool, images: bool) -> Config {
    let (cols, rows) = terminal::size().unwrap_or((80, 24));
    let cell = terminal::window_size()
        .ok()
        .and_then(|s| {
            let cw = s.width.checked_div(s.columns)?;
            let ch = s.height.checked_div(s.rows)?;
            (cw > 0 && ch > 0 && cw <= 256 && ch <= 512).then_some((cw.into(), ch.into()))
        })
        .unwrap_or((10, 20));
    Config {
        width: cols.saturating_sub(1).max(2) as usize,
        height: rows.saturating_sub(1).max(1) as usize,
        cell,
        images,
        style,
        text_sizing: false,
    }
}

struct PendingPosition {
    cursor: Point,
    screen_row: usize,
    changed_us: u64,
    due: Instant,
}

struct Pager {
    s: Session,
    cfg: Config,
    cache: LruCache<usize, Vec<Row>>,
    top: Point,
    cursor: Point,
    goal: usize,
    anchor: Option<(Point, bool)>,
    drag: Option<Point>,
    history: VecDeque<(usize, Point, Point)>,
    future: Vec<(usize, Point, Point)>,
    toc: Option<toc::Outline>,
    find: find::Find,
    choice: Option<usize>,
    message: String,
    pending_g: bool,
    visible: HashMap<Point, u32>,
    previous: Vec<String>,
    pending_position: Option<PendingPosition>,
}
impl Pager {
    fn new(s: &Session, cfg: Config) -> Self {
        Self {
            s: s.clone(),
            cfg,
            cache: LruCache::new((cfg.height * 2 + 4).try_into().unwrap()),
            top: Point::default(),
            cursor: Point::default(),
            goal: 0,
            anchor: None,
            drag: None,
            history: VecDeque::new(),
            future: vec![],
            toc: None,
            find: find::Find::default(),
            choice: None,
            message: String::new(),
            pending_g: false,
            visible: HashMap::new(),
            previous: vec![],
            pending_position: None,
        }
    }
    fn rows(&mut self, i: usize) -> &[Row] {
        let s = &self.s;
        let cfg = Config {
            width: self.cfg.width.saturating_sub(self.sidebar_width()).max(2),
            ..self.cfg
        };
        self.cache.get_or_insert(i, || {
            if i >= s.doc.len() {
                return vec![Row::default()];
            }
            let mut rows = layout::render(s, i, cfg);
            if i + 1 < s.doc.len() {
                rows.push(Row::default())
            }
            rows
        })
    }
    fn row(&mut self, p: Point) -> &Row {
        &self.rows(p.block)[p.row]
    }
    fn location(&mut self, point: Point, screen_row: usize) -> Location {
        let spacer = point.block + 1 < self.s.doc.len();
        Location::capture(self.rows(point.block), point, screen_row, spacer)
    }
    fn resolve(&mut self, location: Location) -> Point {
        let spacer = location.block + 1 < self.s.doc.len();
        location.resolve(self.rows(location.block), spacer)
    }
    fn resume(&mut self) {
        if let Some(location) = self
            .s
            .progress
            .as_ref()
            .and_then(|store| store.load(&self.s))
        {
            self.cursor = self.resolve(location);
            self.goal = self.cursor.col;
            self.top = self.advance(self.cursor, false, location.screen_row(self.cfg.height));
        }
    }
    fn flush_progress(&mut self) -> bool {
        let Some(pending) = self.pending_position.take() else {
            return false;
        };
        let location = self.location(pending.cursor, pending.screen_row);
        if let Some(store) = &self.s.progress
            && let Err(e) = store.save(&self.s, location, pending.changed_us)
        {
            self.message = format!("Cannot save position: {e}");
            return true;
        }
        false
    }
    fn clamp(&mut self, mut p: Point) -> Point {
        p.block = p.block.min(self.s.doc.len().saturating_sub(1));
        p.row = p.row.min(self.rows(p.block).len() - 1);
        p.col = self.row(p).snap(p.col);
        p
    }
    fn next(&mut self, p: Point, down: bool) -> Option<Point> {
        let mut q = p.line();
        if down {
            if p.row + 1 < self.rows(p.block).len() {
                q.row += 1
            } else if p.block + 1 < self.s.doc.len() {
                q.block += 1;
                q.row = 0
            } else {
                return None;
            }
        } else if p.row > 0 {
            q.row -= 1
        } else if p.block > 0 {
            q.block -= 1;
            q.row = self.rows(q.block).len() - 1
        } else {
            return None;
        }
        Some(q)
    }
    fn advance(&mut self, p: Point, down: bool, count: usize) -> Point {
        let mut q = p.line();
        for _ in 0..count {
            let Some(r) = self.next(q, down) else { break };
            q = r;
        }
        q
    }
    fn page(&mut self) -> Vec<Point> {
        let mut points = vec![self.preview_start()];
        while points.len() < self.cfg.height {
            let Some(p) = self.next(*points.last().unwrap(), true) else {
                break;
            };
            points.push(p);
        }
        points
    }
    fn follow(&mut self) {
        let at = self.cursor.line();
        if at < self.top {
            self.top = at
        } else if at > self.advance(self.top, true, self.cfg.height - 1) {
            self.top = self.advance(at, false, self.cfg.height - 1);
        }
    }
    fn move_to(&mut self, p: Point) {
        self.cursor = self.clamp(Point {
            col: self.goal,
            ..p
        });
    }
    fn jump_to(&mut self, block: usize) {
        self.remember(Point {
            block,
            ..Point::default()
        });
        self.position(block);
    }
    fn position(&mut self, block: usize) {
        self.goal = 0;
        self.cursor = Point {
            block,
            ..Default::default()
        };
        self.top = self.advance(self.cursor, false, self.cfg.height / 3);
    }
    fn selection(&self) -> Option<Selection> {
        self.anchor
            .map(|(p, linewise)| Selection::new(p, self.cursor, linewise, self.cfg))
    }
    fn yank(&mut self, out: &mut impl io::Write) {
        let Some(range) = self.selection() else {
            return;
        };
        let session = self.s.clone();
        let doc = &session.doc;
        let mut edge = |block| {
            if block >= doc.len() {
                return String::new();
            }
            let rows = self.rows(block);
            // The pager adds a spacer after every block except the last.
            let end = rows.len() - usize::from(block + 1 < doc.len());
            range.copy_edge(doc, block, &rows[..end])
        };
        let mut text = edge(range.a.block);
        if range.a.block < range.b.block {
            doc.append_clipboard_blocks(range.a.block + 1..range.b.block, &mut text);
            crate::document::append_block(&mut text, &edge(range.b.block));
        }
        if text.is_empty() {
            self.message = "Nothing to copy".into();
            return;
        }
        // OSC 52 writes to the system clipboard, even over SSH. Never send
        // an empty payload (clear) or a query (read). The terminal may deny it.
        let encoded = Base64Display::new(text.as_bytes(), &STANDARD);
        if let Err(e) = write!(out, "\x1b]52;c;{encoded}\x1b\\").and_then(|()| out.flush()) {
            self.message = format!("Copy failed: {e}");
            return;
        }
        self.anchor = None;
        self.cursor = range.a;
        self.goal = range.a.col;
        self.message = "Yanked via OSC 52".into();
    }
    fn sync(&mut self) -> String {
        if self.toc.is_some() {
            return self.s.sid.clone();
        }
        let range = self
            .selection()
            .filter(|r| r.a.line() != r.b.line() || !self.row(r.a).blank());
        self.s
            .update(range.map(Span::Terminal), None)
            .unwrap_or_else(|| self.s.sid.clone())
    }
    fn visit(&mut self, href: &str) {
        if links::external(href) {
            self.message = match web::open_browser(href) {
                Ok(()) => format!("Opening {href}"),
                Err(e) => format!("Cannot open link: {e}"),
            };
            return;
        }
        if links::relative(href).is_some() {
            let Some(id) = self.s.library.register(&self.s, href) else {
                self.message = format!("Unavailable file {href}");
                return;
            };
            let Ok(dest) = self.s.document(id) else {
                self.message = format!("Cannot read {href}");
                return;
            };
            let target = match href.find('#') {
                None => 0,
                Some(i) => dest.doc.resolve(&href[i..]).unwrap_or_else(|| {
                    self.message = format!("Missing target {href}");
                    0
                }),
            };
            self.push_history();
            self.switch(dest);
            self.position(target);
            if !href.contains('#') {
                self.resume();
            }
            return;
        }
        let Some(target) = self.s.doc.resolve(href) else {
            self.message = format!("Missing target {href}");
            return;
        };
        self.anchor = None;
        self.jump_to(target);
    }
    fn remember(&mut self, target: Point) {
        if self.anchor.is_some() || target == self.cursor {
            return;
        }
        self.push_history();
    }
    fn switch(&mut self, dest: Session) {
        self.anchor = None;
        self.choice = None;
        if self.s.number != dest.number {
            self.find = find::Find::default();
            self.flush_progress();
            self.clear();
            self.cache.clear();
            self.previous.clear();
            self.s = dest;
            self.s.update(None, None);
        }
    }
    fn push_history(&mut self) {
        if self.history.len() == 128 {
            self.history.pop_front();
        }
        self.history
            .push_back((self.s.number, self.cursor, self.top));
        self.future.clear();
    }
    fn travel(&mut self, forward: bool) {
        self.choice = None;
        let here = (self.s.number, self.cursor, self.top);
        let destination = if forward {
            self.future.last()
        } else {
            self.history.back()
        };
        let Some(&(number, p, top)) = destination else {
            return;
        };
        let Ok(dest) = self.s.document(number) else {
            self.message = "Document no longer available".into();
            return;
        };
        if forward {
            self.future.pop();
            self.history.push_back(here);
        } else {
            self.history.pop_back();
            self.future.push(here);
        }
        self.switch(dest);
        self.cursor = self.clamp(p);
        self.top = self.clamp(top).line();
        self.goal = self.cursor.col;
    }
    fn link(&mut self, cycle: bool) {
        let cursor = self.cursor;
        let mut links = Vec::<Arc<str>>::new();
        for href in self.rows(cursor.block).iter().flat_map(Row::targets) {
            if !links.contains(&href) {
                links.push(href)
            }
        }
        if links.is_empty() {
            self.message = "No supported link in this block".into();
            return;
        }
        if cycle {
            let n = self.choice.map_or(0, |i| (i + 1) % links.len());
            self.choice = Some(n);
            self.message = format!("{}/{} {}  Enter follow", n + 1, links.len(), links[n]);
        } else {
            // Only launch an external application for an explicit target.
            // Keep the current-line and block shortcuts for local jumps.
            let href = self
                .choice
                .take()
                .and_then(|n| links.get(n).cloned())
                .or_else(|| self.row(cursor).link(cursor.col))
                .or_else(|| self.row(cursor).targets().find(|s| s.starts_with('#')))
                .or_else(|| links.into_iter().find(|s| s.starts_with('#')));
            if let Some(href) = href {
                self.visit(&href);
            } else {
                self.message = "Tab select link, Enter open".into();
            }
        }
    }
    fn resize(&mut self, cfg: Config) {
        self.flush_progress();
        // The outline preview wraps at a different width from the document.
        if self.toc.take().is_some() {
            self.cache.clear();
        }
        let location = self.location(self.cursor, cfg.height / 3);
        self.previous.clear();
        self.cfg = cfg;
        self.cache.clear();
        self.cache.resize((cfg.height * 2 + 4).try_into().unwrap());
        self.drag = None;
        self.choice = None;
        if self.anchor.take().is_some() {
            self.message = "Resized: selection cancelled".into();
        }
        self.cursor = self.resolve(location);
        self.goal = self.cursor.col;
        self.top = self.advance(self.cursor, false, cfg.height / 3);
        self.reflow_match();
    }
    fn action(&mut self, action: Action) -> bool {
        use Action::*;
        self.message.clear();
        self.drag = None;
        if !matches!(action, Tab | CycleLink | Enter) {
            self.choice = None;
        }
        if action == Quit {
            return false;
        }
        if let Find { backwards } = action {
            self.begin_search(backwards);
            return true;
        }
        if let Some(outline) = self.toc {
            self.toc_action(action, outline.index);
            return true;
        }
        let p = self.cursor;
        match action {
            Close => return false,
            Contents => {
                self.toggle_toc();
                return true;
            }
            Tab if self.anchor.is_none() && !self.future.is_empty() => self.travel(true),
            Tab | CycleLink | Enter if self.anchor.is_none() => self.link(action != Enter),
            Back if self.anchor.is_none() => self.travel(false),
            Cancel if self.anchor.is_some() => self.anchor = None,
            Cancel => self.find.mark = None,
            Repeat { reverse } => self.find_next(reverse, false),
            Yank => self.yank(&mut io::stdout().lock()),
            Select { linewise } => {
                self.anchor = match self.anchor {
                    Some((_, old)) if old == linewise => None,
                    Some((a, _)) => Some((a, linewise)),
                    None => Some((p, linewise)),
                };
            }
            Swap => {
                if let Some((a, linewise)) = self.anchor {
                    self.anchor = Some((p, linewise));
                    self.cursor = a;
                    self.goal = a.col;
                }
            }
            Up | Down => {
                if let Some(next) = self.next(p, action == Down) {
                    self.move_to(next);
                }
            }
            Page { down, .. } => {
                let count = action.distance(self.cfg.height).unwrap().unsigned_abs();
                let q = self.advance(p, down, count);
                self.top = self.advance(self.top, down, count);
                if down {
                    let span = self.cfg.height - 1;
                    let bottom = self.advance(self.top, true, span);
                    if self.next(bottom, true).is_none() {
                        self.top = self.advance(bottom, false, span);
                    }
                }
                self.move_to(q);
            }
            NextWord | PreviousWord => self.word(action == NextWord),
            Left | Right | LineStart | LineEnd => {
                let line = self.row(p);
                self.goal = match action {
                    Left => line.snap(p.col.saturating_sub(1)),
                    Right => line.next_col(p.col),
                    LineStart => 0,
                    _ => line.snap(usize::MAX),
                };
                self.cursor.col = self.goal;
            }
            Last => {
                let block = self.s.doc.len().saturating_sub(1);
                let row = self.rows(block).len() - 1;
                let target = self.clamp(Point {
                    block,
                    row,
                    col: self.goal,
                });
                self.remember(target);
                self.cursor = target;
            }
            First => self.jump_to(0),
            PreviousHeading | NextHeading => {
                let heads = &self.s.doc.headings;
                let pos = if action == NextHeading {
                    Some(heads.partition_point(|h| h.0 <= p.block))
                } else {
                    heads
                        .partition_point(|h| h.0 < p.block || h.0 == p.block && p.row > 0)
                        .checked_sub(1)
                };
                if let Some((i, _, _)) = pos.and_then(|n| heads.get(n)) {
                    self.jump_to(*i)
                }
            }
            _ => {}
        }
        self.follow();
        true
    }

    fn word(&mut self, forward: bool) {
        let origin = self.cursor;
        let mut p = origin;
        loop {
            let col = {
                let rows = self.rows(p.block);
                let mut words = rows[p.row].word_starts(p.row.checked_sub(1).map(|i| &rows[i]));
                if forward {
                    words.find(|&x| p.line() != origin.line() || x > p.col)
                } else {
                    words.take_while(|&x| x < p.col).last()
                }
            };
            if let Some(col) = col {
                self.cursor = Point { col, ..p };
                self.goal = col;
                return;
            }
            let Some(next) = self.next(p, forward) else {
                return;
            };
            p = next;
            if !forward {
                p.col = usize::MAX;
            }
        }
    }

    fn scroll(&mut self, down: bool, steps: usize) {
        for _ in 0..steps {
            if down {
                let bottom = self.advance(self.top, true, self.cfg.height - 1);
                if self.next(bottom, true).is_none() {
                    break;
                }
            }
            let Some(top) = self.next(self.top, down) else {
                break;
            };
            self.top = top;
        }
        if self.anchor.is_none() && self.drag.is_none() {
            let bottom = self.advance(self.top, true, self.cfg.height - 1);
            self.move_to(self.cursor.line().clamp(self.top, bottom));
        }
    }
    fn hit(&mut self, x: usize, y: usize) -> Point {
        let mut p = self.advance(self.top, true, y.min(self.cfg.height - 1));
        let row = self.row(p);
        p.col = row.snap(x.saturating_sub(row.inset()));
        p
    }
    fn mouse(&mut self, event: MouseEvent) {
        self.message.clear();
        self.pending_g = false;
        self.choice = None;
        if let Some(outline) = self.toc {
            return self.toc_mouse(event, outline.index);
        }
        let (x, y) = (event.column as usize, event.row as usize);
        use MouseButton::{Left, Right};
        match event.kind {
            Mouse::Down(Left) if y < self.cfg.height => {
                if y >= self.page().len() {
                    return;
                }
                let p = self.hit(x, y);
                self.anchor = None;
                self.drag = Some(p);
                self.cursor = p;
                self.goal = p.col;
            }
            Mouse::Drag(Left) | Mouse::Up(Left) => {
                let Some(start) = self.drag else { return };
                let up = event.kind == Mouse::Up(Left);
                if !up && ((y == 0 && start.line() != self.top) || y >= self.cfg.height) {
                    self.scroll(y != 0, 1);
                }
                let p = self.hit(x, y);
                self.cursor = p;
                self.goal = p.col;
                if up {
                    self.drag = None;
                }
                // A drag across a graphic or a wide glyph can stay on the
                // same logical cell. Do not treat the release as a link click.
                if !up || p != start || self.anchor.is_some() {
                    self.anchor = Some((start, false));
                } else if up
                    && let Some(href) = self.row(p).screen_link(x)
                    && (href.starts_with('#')
                        || links::external(&href)
                        || links::relative(&href).is_some())
                {
                    self.visit(&href);
                }
            }
            Mouse::ScrollUp | Mouse::ScrollDown => {
                self.scroll(event.kind == Mouse::ScrollDown, 3);
                if let Some(start) = self.drag {
                    self.anchor = Some((start, false));
                    self.cursor = self.hit(x, y);
                    self.goal = self.cursor.col;
                }
            }
            Mouse::Down(Right) => {
                self.drag = None;
                if self.anchor.take().is_none() {
                    self.travel(false)
                }
                self.follow();
            }
            _ => {}
        }
    }

    fn draw(&mut self, movement_us: Option<u64>) -> io::Result<()> {
        let id = self.sync();
        let side = self.sidebar_width();
        let sel = if side == 0 { self.selection() } else { None };
        let positions = if side == self.cfg.width {
            vec![]
        } else {
            self.page()
        };
        let mut out = String::from("\x1b[?25l");
        let mut graphics = String::new();
        let mut shown = HashMap::new();
        let mut old = std::mem::take(&mut self.visible);
        let cfg = self.cfg;
        let mut frame = Vec::with_capacity(cfg.height);
        for y in 0..cfg.height {
            let mut text = String::new();
            self.draw_heading(y, side, &mut text);
            if let Some(&p) = positions.get(y) {
                let bounds = match sel {
                    Some(selection) => selection.bounds(p).map(layout::Highlight::Selected),
                    None if side == 0 => self
                        .find
                        .mark
                        .as_ref()
                        .and_then(|m| m.bounds(p))
                        .map(layout::Highlight::Found),
                    _ => None,
                };
                let line = self.row(p);
                line.draw(&mut text, cfg.style, bounds);
                if let Some(g) = &line.graphic
                    && (g.offset == 0 || y == 0)
                {
                    let start = Point {
                        row: p.row - g.offset,
                        ..p
                    };
                    let id = old.remove(&start).unwrap_or_else(|| {
                        let mut bytes = [0; 4];
                        getrandom::fill(&mut bytes).expect("OS randomness");
                        let n = u32::from_ne_bytes(bytes).max(1);
                        g.image.transmit(&mut graphics, Some(n));
                        n
                    });
                    shown.insert(start, id);
                    write!(graphics, "\x1b[{};{}H", y + 1, side + line.inset() + 1).unwrap();
                    g.image.draw(
                        &mut graphics,
                        id,
                        g.offset,
                        (cfg.height - y).min(g.image.rows - g.offset),
                    );
                }
            }
            if self.previous.get(y) != Some(&text) {
                write!(out, "\x1b[{};1H\x1b[2K{text}", y + 1).unwrap();
            }
            frame.push(text);
        }
        self.previous = frame;
        self.visible = shown;
        for id in old.values() {
            write!(out, "\x1b_Ga=d,d=I,i={id},q=2\x1b\\").unwrap();
        }
        out.push_str(&graphics);
        let mode = match self.anchor {
            None => "mdr",
            Some((_, true)) => "V LINE",
            Some(_) => "v VISUAL",
        };
        let info = if !self.message.is_empty() {
            self.message.clone()
        } else if self.anchor.is_some() {
            "y copy  o swap  Esc cancel".into()
        } else {
            let name = self
                .s
                .path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy();
            format!(
                "{} / {}   {}   / find  t TOC  O HTML  q quit",
                (self.cursor.block + 1).min(self.s.doc.len()),
                self.s.doc.len(),
                name
            )
        };
        let prompt = self
            .find
            .input
            .as_ref()
            .map(|input| input.status(cfg.width));
        let status = if let Some((ref line, _)) = prompt {
            line.clone()
        } else if !self.message.is_empty() {
            // Put errors and the match number before the ID on narrow screens.
            let mode = if self.toc.is_some() { "TOC" } else { mode };
            layout::clean(&format!(" {mode}  {info}   {id}")).replace('\n', " ")
        } else if let Some(outline) = self.toc {
            format!(
                " TOC  {}/{}  j/k  Enter jump  t close  O HTML",
                outline.index + 1,
                self.s.doc.headings.len()
            )
        } else {
            layout::clean(&format!(" {mode}  {id}   {info}")).replace('\n', " ")
        };
        write!(
            out,
            "\x1b[{};1H\x1b[7m\x1b[2K{}\x1b[0m",
            cfg.height + 1,
            layout::truncate(&status, cfg.width)
        )
        .unwrap();
        if let Some((_, col)) = prompt {
            write!(out, "\x1b[{};{}H\x1b[?25h", cfg.height + 1, col + 1).unwrap();
        } else if side == 0
            && let Some(y) = positions.iter().position(|p| *p == self.cursor.line())
        {
            let cursor = self.cursor;
            // Record confirmed reading motions only. Delay both the logical
            // offset calculation and disk I/O while moving through a block.
            if let Some(changed_us) = movement_us
                && self.anchor.is_none()
                && self.drag.is_none()
                && self.s.progress.is_some()
            {
                let due = self
                    .pending_position
                    .as_ref()
                    .map_or_else(|| Instant::now() + Duration::from_millis(500), |p| p.due);
                self.pending_position = Some(PendingPosition {
                    cursor,
                    screen_row: y,
                    changed_us,
                    due,
                });
            }
            let col = self.row(cursor).cursor_col(cursor.col);
            write!(out, "\x1b[{};{}H\x1b[?25h", y + 1, col + 1).unwrap();
        }
        io::stdout().lock().write_all(out.as_bytes())?;
        io::stdout().flush()
    }
    fn clear(&mut self) {
        let mut out = io::stdout().lock();
        for (_, id) in self.visible.drain() {
            let _ = write!(out, "\x1b_Ga=d,d=I,i={id},q=2\x1b\\");
        }
    }
}

pub fn run(s: &Session, mut cfg: Config, mouse: bool, html_images: bool) -> io::Result<()> {
    let screen = Screen::enter(
        mouse,
        cfg.style && cfg.width >= 4 && crate::kitty_terminal(),
    )?;
    if STOP.load(Ordering::Relaxed) {
        return Ok(());
    }
    cfg.text_sizing = screen.text_sizing;
    let mut pager = Pager::new(s, cfg);
    pager.resume();
    let result = read_loop(&mut pager, &screen, html_images);
    // A hangup can interrupt a read or a draw between periodic saves.
    pager.flush_progress();
    s.update(None, None);
    pager.clear();
    result
}

fn read_loop(pager: &mut Pager, screen: &Screen, html_images: bool) -> io::Result<()> {
    let cfg = pager.cfg;
    pager.draw(None)?;
    while !STOP.load(Ordering::Relaxed) {
        if pager
            .pending_position
            .as_ref()
            .is_some_and(|p| Instant::now() >= p.due)
            && pager.flush_progress()
        {
            pager.draw(None)?;
        }
        let Some(event) = screen.poll()? else {
            continue;
        };
        // Timestamp the interaction before layout or link I/O can delay it.
        let event_us = progress::now_us();
        let before = (pager.s.number, pager.cursor, pager.top);
        let selecting = pager.anchor.is_some();
        let mut clicked = false;
        match event {
            Event::Key(k) if k.kind != KeyEventKind::Release && pager.find.input.is_some() => {
                pager.edit_search(k);
            }
            Event::Paste(text) if pager.find.input.is_some() => {
                pager.find.input.as_mut().unwrap().insert(&text);
            }
            Event::Key(k) if k.kind != KeyEventKind::Release => {
                let action = keys::decode(k, &mut pager.pending_g);
                if action == Action::Browser {
                    let block = if pager.toc.is_some() {
                        pager.preview_start().block
                    } else {
                        pager.cursor.block
                    };
                    let source = &pager.s;
                    match web::launch(
                        &source.path,
                        &source.library.root,
                        source.doc.text(),
                        html_images,
                        source.progress.is_some(),
                        Some(block),
                    ) {
                        Ok(()) => break,
                        Err(e) => pager.message = format!("HTML: {e}"),
                    }
                } else if !pager.action(action) {
                    break;
                }
            }
            Event::Mouse(e) if screen.mouse && pager.find.input.is_none() => {
                clicked = pager.drag.is_some() && matches!(e.kind, Mouse::Up(MouseButton::Left));
                pager.mouse(e);
            }
            Event::Resize(..) => {
                pager.clear();
                pager.resize(Config {
                    text_sizing: cfg.text_sizing,
                    ..measure(cfg.style, cfg.images)
                });
                pager.draw(None)?;
                continue;
            }
            _ => continue,
        }
        let moved = !selecting && (clicked || before != (pager.s.number, pager.cursor, pager.top));
        pager.draw(moved.then_some(event_us))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::document::Index;
    use MouseButton::{Left, Right};
    use crossterm::event::{KeyCode as Key, KeyEvent, KeyModifiers as Mods};

    fn reader(s: &str) -> Session {
        Session::new(
            Index::build(s.into(), 64),
            "sample.md".into(),
            ".".into(),
            "terminal",
        )
    }
    const CFG: Config = Config {
        width: 50,
        height: 10,
        images: false,
        style: true,
        text_sizing: false,
        cell: (10, 20),
    };
    fn key(p: &mut Pager, code: Key) {
        send(p, KeyEvent::new(code, Mods::empty()));
    }
    fn ctrl(p: &mut Pager, c: char) {
        send(p, KeyEvent::new(Key::Char(c), Mods::CONTROL));
    }
    fn send(p: &mut Pager, event: KeyEvent) {
        if p.find.input.is_some() {
            p.edit_search(event);
        } else {
            let action = keys::decode(event, &mut p.pending_g);
            p.action(action);
        }
        p.sync();
    }
    fn keys(p: &mut Pager, sequence: &str) {
        for c in sequence.chars() {
            key(p, Key::Char(c))
        }
    }
    fn yank(p: &mut Pager) -> String {
        use base64::Engine;
        let mut bytes = Vec::new();
        p.yank(&mut bytes);
        let data = bytes
            .strip_prefix(b"\x1b]52;c;")
            .unwrap()
            .strip_suffix(b"\x1b\\")
            .unwrap();
        assert!(p.anchor.is_none());
        String::from_utf8(STANDARD.decode(data).unwrap()).unwrap()
    }
    fn mouse(p: &mut Pager, kind: Mouse, x: u16, y: u16) {
        p.mouse(MouseEvent {
            kind,
            column: x,
            row: y,
            modifiers: Mods::empty(),
        });
        p.sync();
    }
    fn long() -> String {
        (0..4096)
            .map(|i| format!("**行** {i}"))
            .collect::<Vec<_>>()
            .join("\n\n")
    }
    fn search(p: &mut Pager, term: &str) {
        keys(p, term);
        key(p, Key::Enter);
    }
    #[test]
    fn search_navigates_occurrences_and_preserves_selection_semantics() {
        let s = reader("前言\n\nfoo [A+b](https://example.org) 中文 a+B\n\n末尾 a+b");
        let mut p = Pager::new(&s, CFG);
        search(&mut p, "/a+b");
        assert_eq!((p.cursor.block, p.cursor.col), (1, 4));
        assert!(p.message.contains("1/3"));
        assert!(s.read(None, false).is_none());
        let first = p.cursor;
        keys(&mut p, "n");
        let second = p.cursor;
        assert_eq!((second.block, second.col), (1, 14));
        keys(&mut p, "nn");
        assert_eq!(p.cursor, first);
        keys(&mut p, "N");
        assert_eq!(p.cursor.block, 2);
        ctrl(&mut p, 'o');
        assert_eq!(p.cursor, first);
        keys(&mut p, "l");
        search(&mut p, "/a+b");
        assert_eq!(p.cursor, second);
        keys(&mut p, "h");
        search(&mut p, "?a+b");
        assert_eq!(p.cursor, first);
        keys(&mut p, "n");
        assert_eq!(p.cursor.block, 2);
        keys(&mut p, "N");
        assert_eq!(p.cursor, first);
        keys(&mut p, "vll");
        assert_eq!(s.read(None, false).unwrap()["text"], "A+b");
        assert_eq!(yank(&mut p), "A+b");
        key(&mut p, Key::Esc);
        assert!(p.find.mark.is_none());
        keys(&mut p, "ggv");
        search(&mut p, "/中文");
        assert_eq!(s.read(None, false).unwrap()["text"], "前言\n\nfoo A+b 中");
    }
    #[test]
    fn search_edit_cancel_resize_and_hidden_blocks() {
        let s = reader(&long());
        let mut p = Pager::new(&s, CFG);
        assert!(s.doc.search.lock().unwrap().is_none());
        keys(&mut p, "/qO?n");
        key(&mut p, Key::Esc);
        assert!(p.find.input.is_none());
        assert_eq!(p.cursor, Point::default());
        assert!(s.doc.search.lock().unwrap().is_none());
        keys(&mut p, "/行 405👩‍💻");
        key(&mut p, Key::Backspace);
        key(&mut p, Key::Left);
        keys(&mut p, "9");
        key(&mut p, Key::Enter);
        assert_eq!(p.cursor.block, 4095);
        assert!(!p.cache.contains(&2200));
        assert!(p.cache.len() <= CFG.height + 1);
        p.resize(Config { width: 4, ..CFG });
        let m = p.find.mark.as_ref().unwrap();
        assert_eq!(m.bounds(m.start), Some((0, 1)));
        assert_eq!(m.bounds(Point { row: 1, ..m.start }), Some((0, 3)));
        let pos = p.cursor;
        search(&mut p, "/unmatched");
        assert_eq!(p.cursor, pos);
        assert!(p.message.contains("Not found"));
        assert!(p.find.mark.is_none());
    }
    #[test]
    fn search_maps_objects_wrapped_tables_and_code() {
        let s = reader(
            "中$x^2$[字](file.dat) text\n\n![小猫](cat.png)\n\n| left | right |\n|----|----|\n|hello long text|ALPHA|\n|second|BETA|\n\n~~~rs\nlet x = \"BETA\";\n~~~",
        );
        for width in [7, 12, 46] {
            let mut p = Pager::new(&s, Config { width, ..CFG });
            search(&mut p, "/x^2");
            assert_eq!((p.cursor.block, p.cursor.col), (0, 2));
            search(&mut p, "/text");
            keys(&mut p, "v");
            assert_eq!(yank(&mut p), "t");
            search(&mut p, "/小猫");
            assert_eq!((p.cursor.block, p.cursor.row), (1, 0));
            search(&mut p, "/alpha");
            keys(&mut p, "v");
            assert_eq!(yank(&mut p), "A", "width {width}");
            search(&mut p, "/beta");
            assert_eq!(p.cursor.block, 2);
            keys(&mut p, "v");
            assert_eq!(yank(&mut p), "B");
            keys(&mut p, "nv");
            assert_eq!(p.cursor.block, 3);
            assert_eq!(yank(&mut p), "B");
        }
    }

    #[test]
    fn words_across_runs_lines_and_blocks() {
        let s = reader("one **two**_three, 👩‍💻中文\n\nlast");
        let mut p = Pager::new(&s, CFG);
        keys(&mut p, "vw");
        assert_eq!(s.read(None, false).unwrap()["text"], "one t");
        key(&mut p, Key::Esc);
        for x in [13, 15, 17, 19] {
            keys(&mut p, "w");
            assert_eq!(p.cursor.col, x);
        }
        keys(&mut p, "w");
        assert_eq!(p.cursor.block, 1);
        keys(&mut p, "b");
        assert_eq!((p.cursor.block, p.cursor.col), (0, 19));

        let s = reader("abcdefghij tail");
        let mut p = Pager::new(&s, Config { width: 5, ..CFG });
        keys(&mut p, "w");
        assert_eq!((p.cursor.row, p.cursor.col), (2, 0));
        keys(&mut p, "b");
        assert_eq!(p.cursor, Point::default());
        keys(&mut p, "VG");
        assert_eq!(s.read(None, false).unwrap()["text"], "abcdefghij tail");
    }

    #[test]
    fn half_pages_move_view_and_extend_selection() {
        let s = reader(&long());
        let mut p = Pager::new(&s, CFG);
        keys(&mut p, "jV");
        ctrl(&mut p, 'd');
        assert_eq!((p.top.block, p.top.row), (2, 1));
        assert_eq!((p.cursor.block, p.cursor.row), (3, 0));
        assert!(
            s.read(None, false).unwrap()["text"]
                .as_str()
                .unwrap()
                .contains("行 3")
        );
        ctrl(&mut p, 'u');
        assert_eq!(p.top, Point::default());
        assert_eq!(p.cursor.row, 1);
        key(&mut p, Key::Esc);
        keys(&mut p, "G");
        let bottom = p.top;
        ctrl(&mut p, 'd');
        assert_eq!(p.top, bottom);
    }

    #[test]
    fn toc_opens_on_the_current_passage_and_centers_its_heading() {
        let text: String = (0..80)
            .map(|i| format!("# Part {i}\n\nintro\n\nbody {i}\n\n"))
            .collect();
        let s = reader(&text);
        let mut p = Pager::new(&s, CFG);
        let block = 3 * 57 + 2;
        p.position(block);
        let before = (p.top, p.cursor);
        keys(&mut p, "t");
        let mut label = String::new();
        p.draw_heading(CFG.height / 2, p.sidebar_width(), &mut label);
        assert!(label.contains("> Part 57"));
        assert_eq!(p.page()[0].block, block);
        keys(&mut p, "j");
        assert_eq!(p.page()[0].block, block + 1);
        keys(&mut p, "t");
        assert_eq!((p.top, p.cursor), before);
        keys(&mut p, "jt");
        assert_eq!(p.preview_start(), before.1);
        keys(&mut p, "gg");
        assert_eq!(p.preview_start().block, 0);
        keys(&mut p, "t");
        assert_eq!(p.cursor.row, 1);
    }

    #[test]
    fn toc_and_resize_keep_the_same_text_after_wrapping() {
        let s = reader(&format!(
            "# Title\n\n{}定位{}",
            "文字 ".repeat(55),
            "more ".repeat(30)
        ));
        let mut p = Pager::new(&s, CFG);
        p.position(1);
        for _ in 0..110 {
            keys(&mut p, "w");
        }
        keys(&mut p, "v");
        assert_eq!(s.read(None, false).unwrap()["text"], "定");
        let before = (p.top, p.cursor);
        keys(&mut p, "t");
        let start = p.preview_start();
        let mut line = String::new();
        p.row(start).draw(&mut line, false, None);
        assert!(line.contains('定'), "{line}");
        keys(&mut p, "t");
        assert_eq!((p.top, p.cursor), before);
        key(&mut p, Key::Esc);
        p.resize(Config { width: 26, ..CFG });
        keys(&mut p, "v");
        assert_eq!(s.read(None, false).unwrap()["text"], "定");
    }

    #[test]
    fn follow_footnote_and_return_to_paragraph_anchor() {
        let s = reader("[example](#ex)\n\n**Example**[^x] {#ex}\n\nText\n\n[^x]: Answer.");
        let mut p = Pager::new(&s, CFG);
        for block in [1, 3, 1] {
            key(&mut p, Key::Enter);
            assert_eq!(p.cursor.block, block);
        }
        ctrl(&mut p, 'o');
        assert_eq!(p.cursor.block, 3);
    }

    #[test]
    fn toc_preview_and_jump_history() {
        let s = reader("# One\n\nhello\n\n## Two\n\nworld\n\n# Three");
        let mut p = Pager::new(&s, CFG);
        keys(&mut p, "jjvtj");
        let id = p.sync();
        assert_eq!(p.toc.unwrap().index, 1);
        assert_eq!(p.preview_start().block, 2);
        assert_eq!(p.cursor.block, 1);
        assert_eq!(s.read(None, false).unwrap()["text"], "h");
        key(&mut p, Key::Esc);
        assert!(p.toc.is_none());
        assert_eq!(s.read(None, false).unwrap()["text"], "h");
        assert_eq!(id, s.sid);
        key(&mut p, Key::Esc);
        keys(&mut p, "tj");
        key(&mut p, Key::Enter);
        assert_eq!(p.cursor.block, 2);
        keys(&mut p, "]");
        ctrl(&mut p, 'o');
        assert_eq!(p.cursor.block, 2);
        ctrl(&mut p, 'o');
        assert_eq!(p.cursor.block, 1);
        key(&mut p, Key::Tab);
        assert_eq!(p.cursor.block, 2);
        ctrl(&mut p, 'i');
        assert_eq!(p.cursor.block, 4);
        ctrl(&mut p, 'o');
        keys(&mut p, "gg");
        assert!(p.future.is_empty());
        keys(&mut p, "t");
        mouse(&mut p, Mouse::Down(Left), 1, 2);
        assert_eq!(p.cursor.block, 4);
        assert!(p.toc.is_none());
        keys(&mut p, "t");
        p.resize(Config { width: 20, ..CFG });
        keys(&mut p, "t");
        assert_eq!(p.sidebar_width(), 20);
        keys(&mut p, "t");
        assert_eq!(p.cursor.block, 4);
    }

    #[test]
    fn complete_table_selection_survives_narrow_layout_and_cross_block_reads() {
        let table = "|名称|数量|备注|地址|\n|--|--|--|--|\n|**茶**|32|$x^2$|[目标](#end)|";
        let expected = "名称\t数量\t备注\t地址\n茶\t32\t$x^2$\t目标";
        let s = reader(table);
        for width in [6, 15, 80] {
            let mut p = Pager::new(&s, Config { width, ..CFG });
            keys(&mut p, "VG");
            let selected = s.read(None, true).unwrap();
            assert_eq!(selected["text"], expected);
            assert_eq!(selected["markdown"], table);
        }
        let s = reader(&format!("start\n\n{table}\n\n# end"));
        let mut p = Pager::new(&s, CFG);
        keys(&mut p, "VG");
        assert_eq!(
            s.read(None, false).unwrap()["text"],
            format!("start\n\n{expected}\n\nend")
        );
    }

    #[test]
    fn code_selection_ignores_gutter_label_and_wraps() {
        let source = "def hello():\n\treturn '中文👩‍💻'\n\n# end";
        let s = reader(&format!("~~~python\n{source}\n~~~"));
        for width in [2, 5, 12, 50] {
            let mut p = Pager::new(&s, Config { width, ..CFG });
            let mut line = String::new();
            p.row(Point::default()).draw(&mut line, true, None);
            assert_eq!(line.contains("python"), width == 50);
            assert!(line.ends_with("\x1b[0m"));
            keys(&mut p, "VG");
            assert_eq!(s.read(None, false).unwrap()["text"], source);
        }
        let mut p = Pager::new(&s, CFG);
        mouse(&mut p, Mouse::Down(Left), 6, 0);
        mouse(&mut p, Mouse::Up(Left), 10, 0);
        assert_eq!(s.read(None, false).unwrap()["text"], "hello");
        mouse(&mut p, Mouse::Down(Left), 14, 1);
        mouse(&mut p, Mouse::Up(Left), 17, 1);
        assert_eq!(s.read(None, false).unwrap()["text"], "中文");
        p.resize(Config { width: 7, ..CFG });
        keys(&mut p, "ggvjl");
        assert_eq!(s.read(None, false).unwrap()["text"], "def hel");
    }

    #[test]
    fn wrapped_quotes_lists_and_links_use_display_margins_only() {
        let s = reader("> [文档](#end)\n> - 12345 67890\n>   next\n\n# End");
        let mut p = Pager::new(&s, Config { width: 9, ..CFG });
        let lines: Vec<_> = p
            .rows(0)
            .iter()
            .map(|row| {
                let mut out = String::new();
                row.draw(&mut out, false, None);
                out
            })
            .collect();
        assert_eq!(lines, ["│ 文档", "│ • 12345", "│   67890", "│   next", ""]);
        keys(&mut p, "Vjjj");
        assert_eq!(
            s.read(None, false).unwrap()["text"],
            "文档\n• 12345 67890\n  next"
        );
        key(&mut p, Key::Esc);
        mouse(&mut p, Mouse::Down(Left), 0, 0);
        mouse(&mut p, Mouse::Up(Left), 0, 0);
        assert_eq!(p.cursor.block, 0);
        mouse(&mut p, Mouse::Down(Left), 3, 0);
        mouse(&mut p, Mouse::Up(Left), 3, 0);
        assert_eq!(p.cursor.block, 1);
    }

    #[test]
    fn nested_blocks_fit_narrow_windows() {
        use unicode_width::UnicodeWidthStr;
        let s = reader(
            "> 9. 中文👩‍💻 abcdefghijk\n>    - sublist 文字\n> 10. end\n>\n> ~~~text\n> test\t中\n> ~~~\n>\n> |表|格|\n> |--|--|\n> |1|文字|",
        );
        for width in 2..=64 {
            let cfg = Config { width, ..CFG };
            for row in layout::render(&s, 0, cfg) {
                let mut out = String::new();
                row.draw(&mut out, false, None);
                assert!(out.width() <= width, "{width} columns: {out:?}");
            }
        }
    }

    #[test]
    fn pictures_center_inside_margins_and_only_the_picture_is_clickable() {
        for (prefix, margin) in [("", 0), ("> ", 2), ("> - ", 4)] {
            let s = reader(&format!("{prefix}[![plot](waves.png)](#end)\n\n# End"));
            for width in [12, 40, 51, 80, 99, 140] {
                let cfg = Config {
                    width,
                    images: true,
                    ..CFG
                };
                let rows = layout::render(&s, 0, cfg);
                let x = rows[0].inset();
                for row in &rows {
                    let pic = row.graphic.as_ref().unwrap();
                    let end = x + pic.image.cols;
                    assert_eq!(row.inset(), x);
                    assert_eq!(row.cursor_col(0), margin);
                    assert!(x > margin && end <= width);
                    assert!((x - margin).abs_diff(width + 1 - end) <= 1);
                    assert_eq!(row.screen_link(x - 1), None);
                    assert_eq!(row.screen_link(x).as_deref(), Some("#end"));
                    assert_eq!(row.screen_link(end - 1).as_deref(), Some("#end"));
                    assert_eq!(row.screen_link(end), None);
                }
            }
        }
    }
    #[test]
    fn image_links_handle_mouse_keyboard_and_drag() {
        for images in [true, false] {
            let s = reader("> [![plot](waves.png)](#end)\n\n# End");
            let mut p = Pager::new(&s, Config { images, ..CFG });
            let y = if images { 1 } else { 0 };
            mouse(&mut p, Mouse::Down(Left), 3, y);
            mouse(&mut p, Mouse::Drag(Left), 8, y);
            mouse(&mut p, Mouse::Up(Left), 8, y);
            assert_eq!(p.cursor.block, 0);
            assert_eq!(s.read(None, false).unwrap()["text"], "![plot](waves.png)");
            mouse(&mut p, Mouse::Down(Left), 3, y);
            mouse(&mut p, Mouse::Up(Left), 3, y);
            assert_eq!(p.cursor.block, 1);
            ctrl(&mut p, 'o');
            key(&mut p, Key::Enter);
            assert_eq!(p.cursor.block, 1);
        }
        let s = reader("![a very long label](missing.png)\n\n![a very long label](missing.png)");
        let mut p = Pager::new(&s, Config { width: 8, ..CFG });
        keys(&mut p, "VG");
        assert_eq!(
            s.read(None, true).unwrap()["text"],
            s.read(None, true).unwrap()["markdown"]
        );
    }

    #[test]
    fn keyboard_grapheme_selection() {
        let s = reader("**你👩‍💻好** [link](https://example.org)");
        let mut p = Pager::new(&s, CFG);
        keys(&mut p, "vl");
        assert_eq!(s.read(None, false).unwrap()["text"], "你👩‍💻");
        key(&mut p, Key::Esc);
        keys(&mut p, "lvh");
        assert_eq!(s.read(None, false).unwrap()["text"], "👩‍💻好");
        key(&mut p, Key::Esc);
        keys(&mut p, "$vhhh");
        assert_eq!(s.read(None, false).unwrap()["text"], "link");
    }
    #[test]
    fn ids_track_position_and_not_direction() {
        let s = reader("aaa");
        let mut p = Pager::new(&s, CFG);
        keys(&mut p, "v");
        let a = p.sync();
        keys(&mut p, "l");
        let b = p.sync();
        assert!(s.read(Some(&a), false).is_none());
        keys(&mut p, "o");
        assert_eq!(p.sync(), b);
        keys(&mut p, "l");
        assert_ne!(p.sync(), a);
        assert_eq!(s.read(Some(&s.sid), false).unwrap()["text"], "a");
        keys(&mut p, "v");
        assert!(s.read(None, false).is_none());
    }
    #[test]
    fn wrapped_context() {
        let raw = "# 标题\n\n**中英混排** word with spaces and 许多中文字符\n\n结束";
        let s = reader(raw);
        let mut p = Pager::new(&s, Config { width: 12, ..CFG });
        keys(&mut p, "jjVG");
        assert!(s.read(None, false).unwrap().get("markdown").is_none());
        let a = s.read(None, true).unwrap();
        assert_eq!(a["markdown"], raw.split_once("\n\n").unwrap().1);
        assert_eq!(
            a["text"],
            "中英混排 word with spaces and 许多中文字符\n\n结束"
        );
        assert_eq!(a["start_line"], 3);
        assert_eq!(a["end_line"], 5);
    }
    #[test]
    fn lazy_and_reversible() {
        let raw = long();
        let s = reader(&raw);
        let mut p = Pager::new(&s, CFG);
        keys(&mut p, "VG");
        assert_eq!(p.cursor.block, 4095);
        assert!(!p.cache.contains(&2200));
        let sid = p.sync();
        assert_eq!(s.read(None, true).unwrap()["text"], raw.replace("**", ""));
        assert!(!p.cache.contains(&2200));
        keys(&mut p, "o");
        assert_eq!(sid, p.sync());
        keys(&mut p, "j");
        assert_eq!(s.read(None, false).unwrap()["first_block"], 1);
        assert!(s.read(Some(&sid), false).is_none());
        key(&mut p, Key::Esc);
        for _ in 0..300 {
            key(&mut p, Key::Down)
        }
        assert!(p.cache.len() <= 24);
    }
    #[test]
    fn resize_and_return() {
        let s = reader(&format!(
            "[bad](#missing) [go](#finish)\n\n{}\n\n## End {{#finish}}",
            long()
        ));
        let mut p = Pager::new(&s, CFG);
        key(&mut p, Key::Enter);
        assert!(p.message.contains("Missing"));
        key(&mut p, Key::Tab);
        key(&mut p, Key::Tab);
        key(&mut p, Key::Enter);
        assert_eq!(p.cursor.block, 4097);
        keys(&mut p, "V");
        p.resize(Config { width: 15, ..CFG });
        p.sync();
        assert!(s.read(None, false).is_none());
        assert_eq!(p.cursor.block, 4097);
        key(&mut p, Key::Backspace);
        assert_eq!(p.cursor, Point::default());
    }
    #[test]
    fn click_release_and_link_drag() {
        let s = reader("[第一节](#end)\n\n# End");
        let mut p = Pager::new(&s, CFG);
        mouse(&mut p, Mouse::Down(Left), 0, 0);
        assert_eq!(p.cursor.block, 0);
        mouse(&mut p, Mouse::Drag(Left), 3, 0);
        mouse(&mut p, Mouse::Up(Left), 3, 0);
        assert_eq!(s.read(None, false).unwrap()["text"], "第一");
        assert!(p.history.is_empty());
        mouse(&mut p, Mouse::Down(Left), 2, 0);
        mouse(&mut p, Mouse::Up(Left), 2, 0);
        assert_eq!(p.cursor.block, 1);
        mouse(&mut p, Mouse::Down(Right), 0, 1);
        assert_eq!(p.cursor.col, 2);
        assert_eq!(p.cursor.block, 0);
    }
    #[test]
    fn wheel_drag() {
        let s = reader(&long());
        let mut p = Pager::new(&s, CFG);
        for _ in 0..12 {
            mouse(&mut p, Mouse::ScrollDown, 1, 3);
        }
        assert_eq!(p.top.block, 18);
        mouse(&mut p, Mouse::Down(Left), 0, 0);
        mouse(&mut p, Mouse::Drag(Left), 3, 0);
        assert_eq!(p.top.block, 18);
        for _ in 0..40 {
            mouse(&mut p, Mouse::ScrollDown, 8, 3);
        }
        mouse(&mut p, Mouse::Up(Left), 8, 4);
        let a = s.read(None, false).unwrap();
        assert_eq!(a["first_block"], 18);
        assert_eq!(a["last_block"], 80);
        let old = p.sync();
        mouse(&mut p, Mouse::ScrollUp, 0, 2);
        assert_eq!(p.sync(), old);
        mouse(&mut p, Mouse::Down(Right), 0, 1);
        assert!(s.read(None, false).is_none());
    }
    #[test]
    fn crossing_image_rows_selects_one_reference() {
        for gap in ["\n", "\n\n"] {
            let raw = ["前", "![图](waves.png)", "后"].join(gap);
            let s = reader(&raw);
            let mut p = Pager::new(
                &s,
                Config {
                    images: true,
                    ..CFG
                },
            );
            keys(&mut p, "V");
            let mut steps = 0;
            while let Some(next) = p.next(p.cursor, true) {
                keys(&mut p, "j");
                assert_eq!(p.cursor.line(), next);
                steps += 1;
                if p.row(p.cursor).graphic.is_some() {
                    assert_eq!(
                        s.read(None, false).unwrap()["text"],
                        format!("前{gap}![图](waves.png)")
                    );
                }
            }
            assert_eq!(s.read(None, false).unwrap()["text"], raw);
            keys(&mut p, &"k".repeat(steps));
            assert_eq!(p.cursor, Point::default());
        }
    }
    #[test]
    fn pictures_scroll_one_row_at_a_time_in_both_directions() {
        for gap in ["\n", "\n\n"] {
            let pictures = ["![first](waves.png)", "![last](waves.png)"].join(gap);
            let s = reader(&format!("a\nb\nc\nd\n\n{pictures}"));
            let mut p = Pager::new(
                &s,
                Config {
                    images: true,
                    height: 5,
                    ..CFG
                },
            );
            keys(&mut p, "jjjj");
            assert!(p.row(p.cursor).blank());
            let mut visited = vec![p.cursor];
            for label in ["first", "last"] {
                if label == "last" && gap == "\n\n" {
                    keys(&mut p, "j");
                    assert!(p.row(p.cursor).blank());
                    visited.push(p.cursor);
                }
                for offset in 0..4 {
                    let top = p.next(p.top, true).unwrap();
                    keys(&mut p, "j");
                    assert_eq!(p.top, top);
                    assert_eq!(p.row(p.cursor).graphic.as_ref().unwrap().offset, offset);
                    visited.push(p.cursor);
                }
                keys(&mut p, "V");
                assert_eq!(
                    s.read(None, false).unwrap()["text"],
                    format!("![{label}](waves.png)")
                );
                key(&mut p, Key::Esc);
            }
            keys(&mut p, "j"); // Already on the final row.
            for at in visited.into_iter().rev() {
                assert_eq!(p.cursor, at);
                keys(&mut p, "k");
            }
            keys(&mut p, "V");
            assert_eq!(s.read(None, false).unwrap()["text"], "d");
        }
    }
    #[test]
    fn resize_tracks_the_same_image_within_a_paragraph() {
        let s = reader("# Images\n\n![first](waves.png)\n![second](waves.png)\nend");
        let mut p = Pager::new(
            &s,
            Config {
                images: true,
                height: 5,
                ..CFG
            },
        );
        keys(&mut p, "jjjjjjj");
        for (height, offset) in [(10, 3), (5, 1)] {
            p.resize(Config { height, ..p.cfg });
            assert_eq!(p.row(p.cursor).graphic.as_ref().unwrap().offset, offset);
            keys(&mut p, "V");
            assert_eq!(s.read(None, false).unwrap()["text"], "![second](waves.png)");
            key(&mut p, Key::Esc);
            keys(&mut p, "t");
        }
    }
    #[test]
    fn centered_formula_graphics_keep_tex_and_leave_the_cursor_outside() {
        for raw in [r"$$\sqrt[3]{x}$$", r"\[\frac{1}{1+\frac{1}{x}}\]"] {
            let s = reader(raw);
            for width in [17, 49, 50, 100] {
                let mut p = Pager::new(
                    &s,
                    Config {
                        width,
                        images: true,
                        ..CFG
                    },
                );
                let rows = p.rows(0);
                let left = rows[0].inset();
                let cols = rows[0].graphic.as_ref().unwrap().image.cols;
                assert!(left > 0 && left + cols <= width);
                assert!(left.abs_diff(width + 1 - left - cols) <= 1);
                for row in rows {
                    assert_eq!(row.inset(), left);
                    assert_eq!(row.cursor_col(0), 0);
                }
                keys(&mut p, "VG");
                assert_eq!(s.read(None, false).unwrap()["text"], raw);
            }
        }
    }
    #[test]
    fn kitty_math_cells_survive_wraps_and_selection() {
        let raw = r"前$\mathcal X$后 $e^{i\pi} + 1 = 0$ 和 $\mathcal F_{\theta}$";
        let s = reader(raw);
        for width in 2..=48 {
            let mut p = Pager::new(
                &s,
                Config {
                    width,
                    text_sizing: true,
                    images: true,
                    ..CFG
                },
            );
            for row in p.rows(0) {
                assert!(row.graphic.is_none() && row.width <= width);
            }
            keys(&mut p, "VG");
            let item = s.read(None, true).unwrap();
            assert_eq!(
                item["text"], "前𝒳后 e^{iπ} + 1 = 0 和 ℱ_{θ}",
                "width={width}"
            );
            assert_eq!(item["markdown"], raw);
            assert_eq!(yank(&mut p), raw, "width={width}");
        }
    }

    #[test]
    fn yank_tracks_each_formula_even_when_adjacent_or_wrapped() {
        let raw = r"**甲**\(\alpha\)\(\alpha\)$x_i^2$ [乙](https://example.org)";
        let s = reader(raw);
        for width in 2..=36 {
            let mut p = Pager::new(&s, Config { width, ..CFG });
            keys(&mut p, "VGo");
            assert_eq!(
                yank(&mut p),
                r"甲\(\alpha\)\(\alpha\)$x_i^2$ 乙",
                "width={width}"
            );
        }
        let mut p = Pager::new(&s, CFG);
        keys(&mut p, "lv");
        assert_eq!(yank(&mut p), r"\(\alpha\)");
        keys(&mut p, "llvl");
        assert_eq!(yank(&mut p), "xᵢ");
        keys(&mut p, "vll");
        assert_eq!(yank(&mut p), "$x_i^2$");
    }

    #[test]
    fn yank_uses_display_source_only_when_all_glyphs_are_selected() {
        let raw = "\\[\n\t\\frac{1}{x+1}\n\\]";
        let s = reader(raw);
        let mut p = Pager::new(&s, CFG);
        keys(&mut p, "$v");
        assert_eq!(yank(&mut p), "1");
        keys(&mut p, "vG$");
        assert_eq!(yank(&mut p), raw);
        keys(&mut p, "G0v$");
        assert_eq!(yank(&mut p), "x+1");
        keys(&mut p, "Vgg");
        assert_eq!(yank(&mut p), raw);
    }

    #[test]
    fn yank_handles_plain_text_tables_and_undecorated_images() {
        let table = "|图|公式|\n|---|---|\n|![曲线](hidden.png)|$x^2$|";
        let s = reader(&format!(
            "头部\n\n![](empty.png)\n\n[![波形](waves.png)](https://example.org)\n\n{table}\n\n~~~\n\t$x^2$\n~~~\n\n结尾"
        ));
        let mut p = Pager::new(&s, CFG);
        keys(&mut p, "lVG");
        assert_eq!(
            yank(&mut p),
            "头部\n\n波形\n\n图\t公式\n曲线\t$x^2$\n\n\t$x^2$\n\n结尾"
        );
        let s = reader(table);
        let mut p = Pager::new(&s, CFG);
        keys(&mut p, "VG");
        assert_eq!(yank(&mut p), "图\t公式\n曲线\t$x^2$");
        keys(&mut p, "G0v");
        assert_eq!(yank(&mut p), "曲线");
    }

    #[test]
    fn no_copy_on_empty_selection_and_failed_writes_preserve_it() {
        let mut p = Pager::new(&reader("hello"), CFG);
        let mut data = Vec::new();
        p.yank(&mut data);
        assert!(data.is_empty());
        keys(&mut p, "vll");
        let selected = p.selection();
        p.yank(&mut &mut [][..]);
        assert!(p.message.contains("failed"));
        assert_eq!(p.selection(), selected);
        assert_eq!(yank(&mut p), "hel");
    }

    #[test]
    fn kitty_math_keeps_two_column_letters_clickable_and_centered() {
        let cfg = Config {
            text_sizing: true,
            images: true,
            ..CFG
        };
        let s = reader("[$\\mathcal X$](#end) 后\n\n# end");
        let mut p = Pager::new(&s, cfg);
        let row = p.row(p.cursor);
        assert_eq!(row.next_col(0), 2);
        for x in [0, 1] {
            assert_eq!(row.snap(x), 0);
            assert_eq!(row.screen_link(x).as_deref(), Some("#end"));
        }
        assert_eq!(row.screen_link(2), None);
        let s = reader(r"$$\mathcal X = e^{i\pi}$$");
        let mut p = Pager::new(&s, cfg);
        let row = p.row(p.cursor);
        assert!(row.graphic.is_none());
        assert_eq!(row.width, 8);
        assert_eq!(row.inset(), (cfg.width + 1 - 8) / 2);
        let left = row.inset() as u16;
        mouse(&mut p, Mouse::Down(Left), left + 1, 0);
        mouse(&mut p, Mouse::Up(Left), left + 7, 0);
        assert_eq!(s.read(None, false).unwrap()["text"], "𝒳 = e^{iπ}");
    }

    #[test]
    fn unicode_formula_is_centered_as_one_grid_without_selecting_padding() {
        let s = reader(r"$$x = \frac{1}{x+1}$$");
        let mut p = Pager::new(&s, CFG);
        let left = (CFG.width + 1 - 7) / 2;
        let expected = ["     1", "x = ───", "    x+1"];
        let rows = p.rows(0);
        assert_eq!(rows.len(), expected.len());
        for (row, text) in rows.iter().zip(expected) {
            let mut output = String::new();
            row.draw(&mut output, false, None);
            assert_eq!(output, format!("{}{text}", " ".repeat(left)));
            assert_eq!(row.cursor_col(0), left);
        }
        keys(&mut p, "VG");
        assert_eq!(s.read(None, false).unwrap()["text"], expected.join("\n"));
        key(&mut p, Key::Esc);
        mouse(&mut p, Mouse::Down(Left), left as u16 + 4, 2);
        mouse(&mut p, Mouse::Up(Left), left as u16 + 6, 2);
        assert_eq!(s.read(None, false).unwrap()["text"], "x+1");
    }
    #[test]
    fn empty() {
        let s = reader("");
        let mut p = Pager::new(&s, CFG);
        keys(&mut p, "VGggjk[]");
        assert!(s.read(None, false).is_none());
    }
}
