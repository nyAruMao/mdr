use super::{Pager, layout};
use crate::search::{MAX_QUERY, Search};
use crossterm::event::{KeyCode as Key, KeyEvent, KeyModifiers as Mods};
use std::sync::Arc;
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

#[derive(Default)]
pub(super) struct Find {
    pub input: Option<Prompt>,
    results: Option<Arc<Search>>,
    backwards: bool,
    index: usize,
    pub mark: Option<layout::Mark>,
}

#[derive(Default)]
pub(super) struct Prompt {
    backwards: bool,
    text: String,
    position: usize,
    too_long: bool,
}

fn prefix(backwards: bool) -> char {
    if backwards { '?' } else { '/' }
}

impl Prompt {
    pub fn status(&self, width: usize) -> (String, usize) {
        let before = &self.text[..self.position];
        let mut start = self.position;
        let mut column = 1;
        for (i, g) in before.grapheme_indices(true).rev() {
            if column + g.width() >= width {
                break;
            }
            column += g.width();
            start = i;
        }
        let mut line = format!("{}{}", prefix(self.backwards), &self.text[start..]);
        if self.too_long {
            line = format!("Too long (max {MAX_QUERY} bytes)");
            column = 0;
        }
        (line, column)
    }

    pub fn insert(&mut self, text: &str) {
        let clean = text.replace(['\t', '\r', '\n'], " ");
        self.too_long = self.text.len() + clean.len() > MAX_QUERY;
        if self.too_long || clean.chars().any(char::is_control) {
            return;
        }
        self.text.insert_str(self.position, &clean);
        self.position += clean.len();
    }

    fn edit(&mut self, key: KeyEvent, last: Option<&Search>) {
        if key.modifiers.intersects(Mods::ALT | Mods::SUPER) {
            return;
        }
        let ctrl = key.modifiers.contains(Mods::CONTROL);
        let prev = self.text[..self.position]
            .grapheme_indices(true)
            .next_back()
            .map_or(0, |x| x.0);
        let next = self.position
            + self.text[self.position..]
                .graphemes(true)
                .next()
                .map_or(0, str::len);
        self.too_long = false;
        match (key.code, ctrl) {
            (Key::Char(c), false) if !c.is_control() => self.insert(c.encode_utf8(&mut [0; 4])),
            (Key::Left, _) | (Key::Char('b'), true) => self.position = prev,
            (Key::Right, _) | (Key::Char('f'), true) => self.position = next,
            (Key::Home, _) | (Key::Char('a'), true) => self.position = 0,
            (Key::End, _) | (Key::Char('e'), true) => self.position = self.text.len(),
            (Key::Backspace, _) | (Key::Char('h'), true) => {
                self.text.drain(prev..self.position);
                self.position = prev;
            }
            (Key::Delete, _) | (Key::Char('d'), true) => {
                self.text.drain(self.position..next);
            }
            (Key::Char('u'), true) => {
                self.text.drain(..self.position);
                self.position = 0;
            }
            (Key::Up, _) if last.is_some() => {
                self.text.clone_from(&last.unwrap().query);
                self.position = self.text.len();
            }
            _ => {}
        }
    }
}

impl Pager {
    pub(super) fn begin_search(&mut self, backwards: bool) {
        if self.toc.is_some() {
            self.toggle_toc();
        }
        self.find.input = Some(Prompt {
            backwards,
            ..Prompt::default()
        });
    }

    pub(super) fn edit_search(&mut self, key: KeyEvent) {
        let input = self.find.input.as_mut().unwrap();
        match key.code {
            Key::Esc => self.find.input = None,
            Key::Char('c') if key.modifiers.contains(Mods::CONTROL) => self.find.input = None,
            Key::Enter if !input.too_long => {
                let input = self.find.input.take().unwrap();
                if !input.text.trim().is_empty() {
                    self.find.results = Search::new(&self.s.doc, &input.text);
                    self.find.mark = None;
                }
                self.find.backwards = input.backwards;
                self.find_next(false, true);
            }
            Key::Enter => {}
            _ => input.edit(key, self.find.results.as_deref()),
        }
    }

    pub(super) fn find_next(&mut self, reverse: bool, initial: bool) {
        let Some(results) = self.find.results.clone() else {
            self.message = "No previous search".into();
            return;
        };
        let backwards = self.find.backwards ^ reverse;
        let label = prefix(self.find.backwards);
        if results.total() == 0 {
            self.message = format!("Not found: {label}{}", results.query);
            return;
        }
        let cursor = self.cursor;
        let index = if !initial && self.find.mark.as_ref().is_some_and(|m| m.start == cursor) {
            // Distinct occurrences inside a single formula share a screen cell.
            results.step(self.find.index, backwards)
        } else {
            let range = results.in_block(cursor.block);
            let boundary = if range.is_empty() {
                range.start
            } else {
                let at = layout::source_at(self.rows(cursor.block), cursor);
                let offset = if backwards == initial {
                    at.end
                } else {
                    at.start
                };
                results.preceding(&self.s.doc, cursor.block, offset)
            };
            results.index_at(boundary, backwards)
        };
        let Some(hit) = results.hit(&self.s.doc, index) else {
            return;
        };
        let mark = layout::mark(self.rows(hit.block), &hit);
        self.remember(mark.start);
        self.cursor = mark.start;
        self.goal = mark.start.col;
        self.top = self.advance(mark.start, false, self.cfg.height / 3);
        self.find.index = index;
        self.find.mark = Some(mark);
        self.message = format!("[{}/{}] {label}{}", index + 1, hit.total, results.query);
    }

    pub(super) fn reflow_match(&mut self) {
        if self.find.mark.is_some()
            && let Some(hit) = self
                .find
                .results
                .as_ref()
                .and_then(|r| r.hit(&self.s.doc, self.find.index))
        {
            self.find.mark = Some(layout::mark(self.rows(hit.block), &hit));
        }
    }
}
