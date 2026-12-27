//! Terminal viewport. A position is always relative to one document block,
//! so jumping or dragging across evicted layouts does not pin the entire range.
use crate::{
    STOP,
    layout::{self, Config, Point, Row, Selection},
    session::{Session, Span},
};
use crossterm::{
    event::{
        self, Event, KeyCode as Key, KeyEvent, KeyEventKind, KeyModifiers as Mods, MouseButton,
        MouseEvent, MouseEventKind as Mouse,
    },
    terminal,
};
use lru::LruCache;
use std::{
    collections::{HashMap, VecDeque},
    fmt::Write as _,
    io::{self, Write as _},
    sync::{Arc, atomic::Ordering},
    time::Duration,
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
    }
}

pub(crate) struct Screen(bool);
impl Screen {
    pub(crate) fn enter(mouse: bool) -> io::Result<Self> {
        terminal::enable_raw_mode()?;
        let screen = Self(mouse);
        let mut out = io::stdout().lock();
        out.write_all(b"\x1b[?1049h\x1b[?25l")?;
        if mouse {
            // Button + drag reporting, SGR coordinates. No idle motion events.
            out.write_all(b"\x1b[?1002h\x1b[?1006h")?;
        }
        out.flush()?;
        Ok(screen)
    }
}
impl Drop for Screen {
    fn drop(&mut self) {
        let mut out = io::stdout().lock();
        if self.0 {
            let _ = out.write_all(b"\x1b[?1006l\x1b[?1002l");
        }
        let _ = out.write_all(b"\x1b[0m\x1b[?25h\x1b[?1049l");
        let _ = out.flush();
        let _ = terminal::disable_raw_mode();
    }
}

struct Pager<'a> {
    s: &'a Session,
    cfg: Config,
    cache: LruCache<usize, Vec<Row>>,
    top: Point,
    cursor: Point,
    goal: usize,
    anchor: Option<(Point, bool)>,
    drag: Option<Point>,
    history: VecDeque<(Point, Point)>,
    choice: Option<usize>,
    message: String,
    pending_g: bool,
    visible: HashMap<Point, u32>,
    previous: Vec<String>,
}
impl<'a> Pager<'a> {
    fn new(s: &'a Session, cfg: Config) -> Self {
        Self {
            s,
            cfg,
            cache: LruCache::new((cfg.height * 2 + 4).try_into().unwrap()),
            top: Point::default(),
            cursor: Point::default(),
            goal: 0,
            anchor: None,
            drag: None,
            history: VecDeque::new(),
            choice: None,
            message: String::new(),
            pending_g: false,
            visible: HashMap::new(),
            previous: vec![],
        }
    }
    fn rows(&mut self, i: usize) -> &[Row] {
        let s = self.s;
        let cfg = self.cfg;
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
    fn clamp(&mut self, mut p: Point) -> Point {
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
        let mut points = vec![self.top];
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
    fn jump(&mut self, block: usize) {
        self.goal = 0;
        self.cursor = Point {
            block,
            ..Default::default()
        };
        self.top = self.advance(self.cursor, false, self.cfg.height / 3);
    }
    fn step(&mut self, down: bool) {
        let Some(mut dest) = self.next(self.cursor, down) else {
            return;
        };
        if self.row(dest).blank()
            && let Some(q) = self.next(dest, down)
            && self.row(q).graphic.is_some()
        {
            dest = q
        }
        while let Some(pic) = &self.row(dest).graphic {
            let start = dest.row - pic.offset;
            let end = start + pic.image.rows - 1;
            dest.row = if down { end } else { start };
            let Some(q) = self.next(dest, down) else {
                dest.row = start;
                break;
            };
            dest = q;
            if self.row(q).blank()
                && let Some(r) = self.next(q, down)
            {
                dest = r;
            }
        }
        self.move_to(dest);
    }
    fn selection(&self) -> Option<Selection> {
        self.anchor
            .map(|(p, linewise)| Selection::new(p, self.cursor, linewise, self.cfg))
    }
    fn sync(&mut self) -> String {
        let range = self
            .selection()
            .filter(|r| r.a.line() != r.b.line() || !self.row(r.a).blank());
        self.s
            .update(range.map(Span::Terminal), None)
            .unwrap_or_else(|| self.s.sid.clone())
    }
    fn visit(&mut self, href: &str) {
        let Some(target) = self.s.doc.resolve(href) else {
            self.message = format!("Missing target {href}");
            return;
        };
        if self.history.len() == 128 {
            self.history.pop_front();
        }
        self.history.push_back((self.cursor, self.top));
        self.anchor = None;
        self.jump(target);
    }
    fn back(&mut self) {
        if let Some((p, top)) = self.history.pop_back() {
            self.cursor = self.clamp(p);
            self.top = self.clamp(top).line();
            self.goal = self.cursor.col;
        }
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
            self.message = "No internal link in this block".into();
            return;
        }
        if cycle {
            let n = self.choice.map_or(0, |i| (i + 1) % links.len());
            self.choice = Some(n);
            self.message = format!("{}/{} {}  Enter follow", n + 1, links.len(), links[n]);
        } else {
            let href = self
                .choice
                .take()
                .map(|n| links[n].clone())
                .or_else(|| {
                    self.row(cursor)
                        .link(cursor.col)
                        .filter(|s| s.starts_with('#'))
                })
                .or_else(|| self.row(cursor).targets().next())
                .unwrap_or_else(|| links[0].clone());
            self.visit(&href);
        }
    }
    fn resize(&mut self, cfg: Config) {
        self.previous.clear();
        self.cfg = cfg;
        self.cache.clear();
        self.cache.resize((cfg.height * 2 + 4).try_into().unwrap());
        self.drag = None;
        self.choice = None;
        if self.anchor.take().is_some() {
            self.message = "Resized: selection cancelled".into();
        }
        self.cursor = self.clamp(self.cursor);
        self.top = self.advance(self.cursor, false, cfg.height / 3);
    }
    fn key(&mut self, k: KeyEvent) -> bool {
        let ctrl = k.modifiers.contains(Mods::CONTROL);
        let key = match (k.code, ctrl) {
            (Key::Char('c'), true) | (Key::Char('q'), false) => return false,
            (Key::Char('o' | 'h'), true) => Key::Backspace,
            (Key::Char('f'), true) => Key::PageDown,
            (Key::Char('b'), true) => Key::PageUp,
            (Key::Char('n'), true) => Key::Down,
            (Key::Char('p'), true) => Key::Up,
            (Key::Char('g'), false) if self.pending_g => Key::Home,
            (key, _) => key,
        };
        self.pending_g = key == Key::Char('g');
        self.message.clear();
        self.drag = None;
        if !matches!(key, Key::Tab | Key::Enter) {
            self.choice = None;
        }
        let p = self.cursor;
        match key {
            Key::Tab | Key::Enter if self.anchor.is_none() => self.link(key == Key::Tab),
            Key::Backspace if self.anchor.is_none() => self.back(),
            Key::Esc => self.anchor = None,
            Key::Char(c @ ('v' | 'V')) => {
                let linewise = c == 'V';
                self.anchor = match self.anchor {
                    Some((_, old)) if old == linewise => None,
                    Some((a, _)) => Some((a, linewise)),
                    None => Some((p, linewise)),
                };
            }
            Key::Char('o') => {
                if let Some((a, linewise)) = self.anchor {
                    self.anchor = Some((p, linewise));
                    self.cursor = a;
                    self.goal = a.col;
                }
            }
            Key::Up | Key::Char('k') => self.step(false),
            Key::Down | Key::Char('j') => self.step(true),
            Key::PageDown | Key::PageUp | Key::Char(' ') => {
                let q = self.advance(
                    p,
                    key != Key::PageUp,
                    self.cfg.height.saturating_sub(1).max(1),
                );
                self.move_to(q);
            }
            Key::Char(c @ ('d' | 'u')) if ctrl => {
                let q = self.advance(p, c == 'd', (self.cfg.height / 2).max(1));
                self.move_to(q);
            }
            Key::Left | Key::Right | Key::Char('h' | 'l' | '0' | '$') => {
                let line = self.row(p);
                self.goal = match key {
                    Key::Left | Key::Char('h') => line.snap(p.col.saturating_sub(1)),
                    Key::Right | Key::Char('l') => line.next_col(p.col),
                    Key::Char('0') => 0,
                    _ => line.snap(usize::MAX),
                };
                self.cursor.col = self.goal;
            }
            Key::End | Key::Char('G') => {
                let block = self.s.doc.len().saturating_sub(1);
                let row = self.rows(block).len() - 1;
                self.move_to(Point { block, row, col: 0 });
            }
            Key::Home => self.jump(0),
            Key::Char('[' | ']') => {
                let heads = &self.s.doc.headings;
                let pos = if key == Key::Char(']') {
                    Some(heads.partition_point(|h| h.0 <= p.block))
                } else {
                    heads
                        .partition_point(|h| h.0 < p.block || h.0 == p.block && p.row > 0)
                        .checked_sub(1)
                };
                if let Some((i, _, _)) = pos.and_then(|n| heads.get(n)) {
                    self.jump(*i)
                }
            }
            _ => {}
        }
        self.follow();
        true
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
        p.col = self.row(p).snap(x);
        p
    }
    fn mouse(&mut self, event: MouseEvent) {
        self.message.clear();
        self.pending_g = false;
        self.choice = None;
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
                if p != start || self.anchor.is_some() {
                    self.anchor = Some((start, false));
                } else if up
                    && let Some(href) = self.row(p).link(x)
                    && href.starts_with('#')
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
                    self.back()
                }
                self.follow();
            }
            _ => {}
        }
    }

    fn draw(&mut self) -> io::Result<()> {
        let id = self.sync();
        let sel = self.selection();
        let positions = self.page();
        let mut out = String::from("\x1b[?25l");
        let mut graphics = String::new();
        let mut shown = HashMap::new();
        let mut old = std::mem::take(&mut self.visible);
        let cfg = self.cfg;
        let mut frame = Vec::with_capacity(cfg.height);
        for y in 0..cfg.height {
            let mut text = String::new();
            if let Some(&p) = positions.get(y) {
                let line = self.row(p);
                if let Some(g) = &line.graphic {
                    if g.offset == 0 || y == 0 {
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
                        write!(graphics, "\x1b[{};{}H", y + 1, g.indent + 1).unwrap();
                        g.image.draw(
                            &mut graphics,
                            id,
                            g.offset,
                            (cfg.height - y).min(g.image.rows - g.offset),
                        );
                    }
                } else {
                    line.draw(&mut text, cfg.style, sel.and_then(|s| s.bounds(p)));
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
        let info = if self.message.is_empty() {
            let name = self
                .s
                .path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy();
            format!(
                "{} / {}   {}   q quit",
                (self.cursor.block + 1).min(self.s.doc.len()),
                self.s.doc.len(),
                name
            )
        } else {
            self.message.clone()
        };
        let status = layout::clean(&format!(" {mode}  {id}   {info}")).replace('\n', " ");
        write!(
            out,
            "\x1b[{};1H\x1b[7m\x1b[2K{}\x1b[0m",
            cfg.height + 1,
            layout::truncate(&status, cfg.width)
        )
        .unwrap();
        if let Some(y) = positions.iter().position(|p| *p == self.cursor.line()) {
            write!(out, "\x1b[{};{}H\x1b[?25h", y + 1, self.cursor.col + 1).unwrap();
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
pub fn run(s: &Session, cfg: Config, mouse: bool) -> io::Result<()> {
    let _screen = Screen::enter(mouse)?;
    let mut pager = Pager::new(s, cfg);
    pager.draw()?;
    while !STOP.load(Ordering::Relaxed) {
        if !event::poll(Duration::from_millis(100))? {
            continue;
        }
        match event::read()? {
            Event::Key(k) if k.kind != KeyEventKind::Release => {
                if !pager.key(k) {
                    break;
                }
            }
            Event::Mouse(e) if mouse => pager.mouse(e),
            Event::Resize(..) => {
                pager.clear();
                pager.resize(measure(cfg.style, cfg.images));
            }
            _ => continue,
        }
        pager.draw()?;
    }
    s.update(None, None);
    pager.clear();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::document::Index;
    use MouseButton::{Left, Right};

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
        cell: (10, 20),
    };
    fn key(p: &mut Pager<'_>, code: Key) {
        p.key(KeyEvent::new(code, Mods::empty()));
        p.sync();
    }
    fn keys(p: &mut Pager<'_>, sequence: &str) {
        for c in sequence.chars() {
            key(p, Key::Char(c))
        }
    }
    fn mouse(p: &mut Pager<'_>, kind: Mouse, x: u16, y: u16) {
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
    fn image_skip_and_selection() {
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
            keys(&mut p, "Vj");
            assert_eq!(s.read(None, false).unwrap()["text"], raw);
            keys(&mut p, "k");
            assert_eq!(p.cursor, Point::default());
        }
    }
    #[test]
    fn formula_graphic_keeps_tex() {
        let raw = r"$$\sqrt[3]{x}$$";
        let s = reader(raw);
        let mut p = Pager::new(
            &s,
            Config {
                images: true,
                ..CFG
            },
        );
        assert!(p.row(p.cursor).graphic.is_some());
        keys(&mut p, "V");
        assert_eq!(s.read(None, false).unwrap()["text"], raw);
    }
    #[test]
    fn empty() {
        let s = reader("");
        let mut p = Pager::new(&s, CFG);
        keys(&mut p, "VGggjk[]");
        assert!(s.read(None, false).is_none());
    }
}
