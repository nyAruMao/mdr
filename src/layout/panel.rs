//! Keep the gutter, padding and language out of cursor and selection coordinates.
use super::{Highlight, Lines, MATCH_COLOR, Row, clean};
use crate::code::{self, Tone};
use std::{fmt::Write, sync::Arc};
use unicode_width::UnicodeWidthStr;

#[derive(Clone)]
pub(super) struct Panel {
    width: usize,
    inset: usize,
    label: String,
}

impl Lines {
    pub(super) fn code(&mut self, language: &str, source: &str) {
        self.flush();
        let start = self.rows.len();
        let width = self.width();
        let inset = width.saturating_sub(2).min(2);
        self.cfg.width -= inset;
        let source = clean(source);
        if self.cfg.style {
            for (text, tone) in code::spans(language, &source) {
                self.style.tone = tone;
                self.graphemes(text);
            }
            self.style.tone = Tone::Plain;
        } else {
            self.graphemes(&source);
        }
        self.flush();
        self.cfg.width += inset;

        let rows = &mut self.rows[start..];
        let longest = rows.iter().map(|r| r.width).max().unwrap_or_default();
        let panel = Arc::new(Panel {
            width: (longest + inset + 2).max(80).min(width),
            inset,
            label: String::new(),
        });
        for row in rows.iter_mut() {
            row.panel = Some(panel.clone());
        }
        if !language.is_empty()
            && let Some(first) = rows.first_mut()
            && first.width + inset + language.width() + 4 <= panel.width
        {
            first.panel = Some(Arc::new(Panel {
                label: language.to_owned(),
                ..*panel
            }));
        }
    }
}

impl Row {
    pub(super) fn panel_inset(&self) -> usize {
        self.panel.as_ref().map_or(0, |p| p.inset)
    }

    pub(super) fn draw_code(&self, out: &mut String, panel: &Panel, highlight: Option<Highlight>) {
        const BACKGROUND: &str = "\x1b[48;2;26;34;43m";
        out.push_str(BACKGROUND);
        out.push_str("\x1b[38;2;88;173;156m");
        if panel.inset > 0 {
            out.push('▎');
            if panel.inset == 2 {
                out.push(' ');
            }
        }
        let mut active = None;
        let mut selected = false;
        let search = matches!(highlight, Some(Highlight::Found(_)));
        for (x, g, run) in self.cells() {
            let marked = highlight.is_some_and(|h| h.covers(x));
            if marked != selected {
                if search {
                    out.push_str(if marked { MATCH_COLOR } else { BACKGROUND });
                    active = None;
                } else {
                    out.push_str(if marked { "\x1b[7m" } else { "\x1b[27m" });
                }
                selected = marked;
            }
            if !(search && marked) && active != Some(run.tone) {
                let rgb = match run.tone {
                    Tone::Plain => "217;226;235",
                    Tone::Keyword => "206;170;255",
                    Tone::Name => "128;202;255",
                    Tone::Type => "111;220;209",
                    Tone::Literal => "255;196;133",
                    Tone::String => "165;220;160",
                    Tone::Comment => "145;165;184",
                };
                write!(out, "\x1b[38;2;{rgb}m").unwrap();
                active = Some(run.tone);
            }
            out.push_str(g);
        }
        if selected {
            out.push_str(if search { BACKGROUND } else { "\x1b[27m" });
        }
        let free = panel.width.saturating_sub(self.width + panel.inset);
        if panel.label.is_empty() {
            out.extend(std::iter::repeat_n(' ', free));
        } else {
            out.extend(std::iter::repeat_n(' ', free - panel.label.width() - 2));
            write!(out, "\x1b[38;2;117;192;177m{}  ", panel.label).unwrap();
        }
        out.push_str("\x1b[0m");
    }
}
