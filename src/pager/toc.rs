use super::{Action, Mouse, MouseButton, MouseEvent, Pager, Point, layout};
use std::fmt::Write;
use unicode_width::UnicodeWidthStr;

impl Pager<'_> {
    pub(super) fn sidebar_width(&self) -> usize {
        if self.toc.is_none() {
            return 0;
        }
        if self.cfg.width < 42 {
            return self.cfg.width;
        }
        (self.cfg.width / 3).clamp(19, 42)
    }

    pub(super) fn preview_start(&self) -> Point {
        self.toc.map_or(self.top, |n| Point {
            block: self.s.doc.headings[n].0,
            ..Point::default()
        })
    }

    // The preview has its own layout width. Never move the reading position
    // or republish its selection until a heading is confirmed.
    pub(super) fn toggle_toc(&mut self) {
        let heads = &self.s.doc.headings;
        if heads.is_empty() {
            self.message = "No headings".into();
            return;
        }
        if self.toc.take().is_none() {
            self.toc = Some(
                heads
                    .partition_point(|h| h.0 <= self.cursor.block)
                    .saturating_sub(1),
            );
        }
        self.clear();
        self.cache.clear();
        self.previous.clear();
    }

    fn first_heading(&self, index: usize) -> usize {
        let height = self.cfg.height;
        index
            .saturating_sub(height / 2)
            .min(self.s.doc.headings.len().saturating_sub(height))
    }

    pub(super) fn draw_heading(&self, y: usize, width: usize, text: &mut String) {
        let Some(index) = self.toc else { return };
        let n = self.first_heading(index) + y;
        let active = n == index;
        let mut label = String::new();
        if let Some((_, tag, title)) = self.s.doc.headings.get(n) {
            let level = tag
                .strip_prefix('h')
                .and_then(|s| s.parse::<usize>().ok())
                .unwrap_or(1);
            label.push_str(if active { "> " } else { "  " });
            label.push_str(&"  ".repeat(level.saturating_sub(1)));
            label.push_str(&layout::clean(title).replace('\n', " "));
        }
        let inner = width.saturating_sub(1);
        let label = layout::truncate(&label, inner);
        if active && self.cfg.style {
            text.push_str("\x1b[7m");
        }
        write!(text, "{}{}", label, " ".repeat(inner - label.width())).unwrap();
        if active && self.cfg.style {
            text.push_str("\x1b[0m");
        }
        text.push('│');
    }

    pub(super) fn toc_action(&mut self, action: Action, index: usize) {
        let last = self.s.doc.headings.len() - 1;
        let selected = match action {
            Action::Enter | Action::Right => {
                let block = self.s.doc.headings[index].0;
                self.toggle_toc();
                self.anchor = None;
                self.jump_to(block);
                return;
            }
            Action::Contents | Action::Close | Action::Cancel | Action::Left | Action::Back => {
                self.toggle_toc();
                return;
            }
            Action::First => 0,
            Action::Last => last,
            _ => index
                .saturating_add_signed(action.distance(self.cfg.height).unwrap_or(0))
                .min(last),
        };
        self.toc = Some(selected);
    }

    pub(super) fn toc_mouse(&mut self, event: MouseEvent, index: usize) {
        let x = event.column as usize;
        let y = event.row as usize;
        match event.kind {
            Mouse::Down(MouseButton::Right) => self.toggle_toc(),
            Mouse::Down(MouseButton::Left) if y < self.cfg.height => {
                if x >= self.sidebar_width() {
                    self.toggle_toc();
                } else {
                    let n = self.first_heading(index) + y;
                    if n < self.s.doc.headings.len() {
                        self.toc_action(Action::Enter, n);
                    }
                }
            }
            Mouse::ScrollUp => self.toc = Some(index.saturating_sub(3)),
            Mouse::ScrollDown => self.toc = Some((index + 3).min(self.s.doc.headings.len() - 1)),
            _ => {}
        }
    }
}
