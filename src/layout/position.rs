//! A block and a fractional offset can be shared with a reflowable web page.
//! In a terminal also remember a logical line, ignoring soft wraps.
use super::{Point, Row};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub struct Location {
    pub block: usize,
    pub fraction: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub viewport: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    terminal: Option<Caret>,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
struct Caret {
    line: usize,
    column: usize,
    screen_row: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    image: Option<f64>,
}

fn starts_line(row: &Row) -> bool {
    !row.soft && row.graphic.as_ref().is_none_or(|g| g.offset == 0)
}

impl Location {
    pub fn new(block: usize, fraction: f64) -> Self {
        Self {
            block,
            fraction,
            viewport: None,
            terminal: None,
        }
    }

    pub fn screen_row(&self, height: usize) -> usize {
        let row = self.terminal.map_or_else(
            || {
                self.viewport
                    .map_or(height / 3, |v| (v * height as f64) as usize)
            },
            |c| c.screen_row,
        );
        row.min(height.saturating_sub(1))
    }

    pub fn valid_offsets(&self) -> bool {
        let unit = 0.0..=1.;
        unit.contains(&self.fraction)
            && self.viewport.is_none_or(|v| unit.contains(&v))
            && self
                .terminal
                .and_then(|c| c.image)
                .is_none_or(|v| unit.contains(&v))
    }

    pub fn capture(rows: &[Row], cursor: Point, screen_row: usize, spacer: bool) -> Self {
        let row = cursor.row.min(rows.len() - 1);
        let count = rows.len() - usize::from(spacer);
        let mut loc = Self::new(
            cursor.block,
            row.min(count.saturating_sub(1)) as f64 / count.max(1) as f64,
        );
        // A picture may occupy many screen rows. It is one logical line,
        // even when multiple pictures occur within the same paragraph.
        let image = rows[row]
            .graphic
            .as_ref()
            .map(|g| (g.offset as f64 + 0.5) / g.image.rows as f64);
        let line = rows[..=row]
            .iter()
            .filter(|r| starts_line(r))
            .count()
            .saturating_sub(1);
        let mut column = cursor.col;
        let mut i = row;
        while i > 0 && rows[i].soft {
            i -= 1;
            column += rows[i].width + rows[i].wrap_spaces;
        }
        loc.terminal = Some(Caret {
            line,
            column,
            screen_row,
            image,
        });
        loc
    }

    pub fn resolve(&self, rows: &[Row], spacer: bool) -> Point {
        let count = rows.len() - usize::from(spacer);
        let mut row =
            ((self.fraction * count as f64).round() as usize).min(count.saturating_sub(1));
        let mut col = 0;
        if let Some(caret) = self.terminal
            && let Some((start, first)) = rows
                .iter()
                .enumerate()
                .filter(|(_, r)| starts_line(r))
                .nth(caret.line)
        {
            row = start;
            if let Some(g) = &first.graphic {
                let offset = (caret.image.unwrap_or(0.) * g.image.rows as f64) as usize;
                row += offset.min(g.image.rows - 1);
            } else {
                let mut offset = caret.column;
                while rows.get(row + 1).is_some_and(|r| r.soft) {
                    let width = rows[row].width + rows[row].wrap_spaces;
                    if offset < width {
                        break;
                    }
                    offset -= width;
                    row += 1;
                }
                col = rows[row].snap(offset);
            }
        }
        Point {
            block: self.block,
            row,
            col,
        }
    }
}
