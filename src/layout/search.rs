//! Project a hit onto the current layout only. Never use a terminal selection
//! as a search highlight: it would also be published on the selection socket.
use super::{DECORATION, GENERATED, Literal, Point, Row, Run};
use crate::search::{Hit, length};
use std::{collections::BTreeMap, ops::Range};
use unicode_segmentation::UnicodeSegmentation;

pub struct Mark {
    pub start: Point,
    spans: BTreeMap<usize, (usize, usize)>,
}
impl Mark {
    pub fn bounds(&self, p: Point) -> Option<(usize, usize)> {
        (p.block == self.start.block)
            .then(|| self.spans.get(&p.row).copied())
            .flatten()
    }
}

// A cell in the source can occupy several display columns or rows. Conversely,
// a whole TeX expression can become a single glyph or a Kitty placement.
pub fn mark(rows: &[Row], hit: &Hit) -> Mark {
    let mut start = None;
    let mut spans = BTreeMap::new();
    visit(rows, |row, col, last, source| {
        if source.start < hit.end && source.end > hit.start && !source.is_empty() {
            start.get_or_insert((row, col));
            let (lo, hi) = spans.entry(row).or_insert((col, last));
            *lo = (*lo).min(col);
            *hi = (*hi).max(last);
        }
    });
    let (row, col) = start.unwrap_or_default();
    Mark {
        start: Point {
            block: hit.block,
            row,
            col,
        },
        spans,
    }
}

pub fn source_at(rows: &[Row], p: Point) -> Range<usize> {
    let mut nearest = None;
    let mut result = 0..0;
    visit(rows, |row, col, last, source| {
        let cell = (row, col);
        if cell <= (p.row, p.col) && nearest.is_none_or(|prev| prev < cell) {
            nearest = Some(cell);
            result = if row == p.row && p.col <= last {
                source
            } else {
                source.end..source.end
            };
        }
    });
    result
}

enum Part<'a> {
    Object(&'a Literal, usize),
    Text(&'a Run),
}

fn visit(rows: &[Row], mut emit: impl FnMut(usize, usize, usize, Range<usize>)) {
    let mut parts = Vec::new();
    let mut table = None;
    for (row, line) in rows.iter().enumerate() {
        if let Some(obj) = &line.literal {
            parts.push(((row, 0), row, 0, Part::Object(obj, line.width)));
            continue;
        }
        let mut col = 0;
        for run in &line.runs {
            let style = &run.style;
            let width = style.math.width(&run.text);
            if style.attrs & (DECORATION | GENERATED) == 0 && !run.text.trim().is_empty() {
                let order = if style.cell == 0 {
                    table = None;
                    (row, 0)
                } else {
                    (*table.get_or_insert(row), style.cell)
                };
                let part = style
                    .object
                    .as_ref()
                    .map_or(Part::Text(run), |o| Part::Object(o, width));
                parts.push((order, row, col, part));
            }
            col += width;
        }
    }
    // Stable order preserves the wrapped fragments of each cell.
    parts.sort_by_key(|p| p.0);
    let mut offset = 0;
    let mut previous = None;
    for (_, row, mut col, part) in parts {
        match part {
            Part::Object(obj, width) => {
                let start = match previous {
                    Some((last, start)) if last == obj => start,
                    _ => {
                        let start = offset;
                        offset += length(obj.clipboard());
                        previous = Some((obj, start));
                        start
                    }
                };
                emit(row, col, col + width.saturating_sub(1), start..offset);
            }
            Part::Text(run) => {
                previous = None;
                for g in run.text.graphemes(true) {
                    let width = run.style.math.width(g);
                    let end = offset + length(g);
                    emit(row, col, col + width.saturating_sub(1), offset..end);
                    col += width;
                    offset = end;
                }
            }
        }
    }
}
