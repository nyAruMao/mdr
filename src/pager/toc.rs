use super::{Action, Mouse, MouseButton, MouseEvent, Pager, Point, layout};
use std::fmt::Write;
use unicode_width::UnicodeWidthStr;

#[derive(Clone, Copy)]
pub(super) struct Outline {
    pub index: usize,
    preview: Point,
}

impl Pager {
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
        self.toc.map_or(self.top, |toc| toc.preview)
    }

    fn preview_heading(&mut self, index: usize) {
        self.toc = Some(Outline {
            index,
            preview: Point {
                block: self.s.doc.headings[index].0,
                ..Point::default()
            },
        });
    }

    // The preview has its own layout width. Never move the reading position
    // or republish its selection until a heading is confirmed.
    pub(super) fn toggle_toc(&mut self) {
        if self.s.doc.headings.is_empty() {
            self.message = "No headings".into();
            return;
        }
        let opening = self.toc.take().is_none();
        if opening {
            self.flush_progress();
        }
        let location = opening.then(|| self.location(self.cursor, 0));
        self.clear();
        self.cache.clear();
        self.previous.clear();
        if let Some(location) = location {
            // The left pane follows the containing heading. Keep the right
            // pane on the reader's actual line until the user navigates.
            let index = self.s.doc.section(location.block).unwrap_or(0);
            self.toc = Some(Outline {
                index,
                preview: self.cursor.line(),
            });
            if self.sidebar_width() < self.cfg.width {
                let mut preview = self.resolve(location).line();
                // A synthetic blank after the paragraph belongs to it.
                // Keep some of that paragraph in view when opening there.
                if preview.block + 1 < self.s.doc.len() {
                    preview.row = preview
                        .row
                        .min(self.rows(preview.block).len().saturating_sub(2));
                }
                self.toc = Some(Outline { index, preview });
            }
        }
    }

    fn first_heading(&self, index: usize) -> usize {
        let height = self.cfg.height;
        index
            .saturating_sub(height / 2)
            .min(self.s.doc.headings.len().saturating_sub(height))
    }

    pub(super) fn draw_heading(&self, y: usize, width: usize, text: &mut String) {
        let Some(Outline { index, .. }) = self.toc else {
            return;
        };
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
        if selected != index || matches!(action, Action::First | Action::Last) {
            self.preview_heading(selected);
        }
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
            Mouse::ScrollUp if index > 0 => self.preview_heading(index.saturating_sub(3)),
            Mouse::ScrollDown if index + 1 < self.s.doc.headings.len() => {
                self.preview_heading((index + 3).min(self.s.doc.headings.len() - 1))
            }
            _ => {}
        }
    }
}
