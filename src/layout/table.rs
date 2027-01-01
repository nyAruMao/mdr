//! Size columns in terminal cells, then wrap each cell independently.
use super::{BOLD, CYAN, DECORATION, DIM, GENERATED, Lines, Row, Session, Style, render_events};
use pulldown_cmark::{Alignment, Event, Tag, TagEnd};
use std::borrow::Cow;
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

// A cell can contain explicit line breaks. Keep the runs and their links
// until we know column widths, including when a record is shown vertically.
type Cell = Vec<Row>;

pub(super) fn render(
    s: &Session,
    out: &mut Lines,
    align: &[Alignment],
    events: &mut impl Iterator<Item = Event<'static>>,
) {
    out.flush();
    let mut records = Vec::new();
    let mut record = Vec::new();
    let mut widths = vec![1; align.len()];
    let unwrapped = super::Config {
        width: super::Config::UNBOUNDED_WIDTH,
        ..out.cfg
    };
    while let Some(event) = events.next() {
        match event {
            Event::Start(Tag::TableCell) => {
                let inline = events
                    .by_ref()
                    .take_while(|e| !matches!(e, Event::End(TagEnd::TableCell)))
                    .collect();
                let mut cell = render_events(s, inline, unwrapped, true);
                let number = 1 + records.len() * align.len() + record.len();
                for run in cell.iter_mut().flat_map(|row| &mut row.runs) {
                    run.style.cell = number as u32;
                }
                let width = &mut widths[record.len()];
                for line in &cell {
                    *width = (*width).max(line.width);
                }
                record.push(cell);
            }
            Event::End(TagEnd::TableHead | TagEnd::TableRow) => {
                records.push(std::mem::take(&mut record))
            }
            Event::End(TagEnd::Table) => break,
            _ => {}
        }
    }
    let Some((header, body)) = records.split_first_mut() else {
        return;
    };
    let limit = out.width();
    let gaps = widths.len().saturating_sub(1);
    let needed = |cap: usize| widths.iter().map(|&w| w.min(cap)).sum::<usize>();
    // Keep narrow columns intact. Drop separator padding before giving up
    // on the grid, and refuse to squeeze long text below four cells.
    if needed(4) + gaps > limit && widths.len() > 1 {
        stacked(out, header, body);
        return;
    }
    let padded = needed(8) + gaps * 3 <= limit;
    let mut available = limit - gaps * if padded { 3 } else { 1 };
    let mut order: Vec<_> = (0..widths.len()).collect();
    order.sort_by_key(|&i| widths[i]);
    for (n, i) in order.into_iter().enumerate() {
        widths[i] = widths[i].min(available / (widths.len() - n));
        available -= widths[i];
    }
    for (n, record) in records.iter().enumerate() {
        draw_record(
            out,
            record,
            &widths,
            align,
            padded,
            if n == 0 { widths.len() } else { 0 },
        );
        if n == 0 {
            rule(out, &widths, padded);
        }
    }
}

fn rule(out: &mut Lines, widths: &[usize], padded: bool) {
    let line = widths
        .iter()
        .map(|w| "─".repeat(*w))
        .collect::<Vec<_>>()
        .join(if padded { "─┼─" } else { "┼" });
    out.current.append(
        &line,
        line.width(),
        &Style {
            attrs: DIM | GENERATED,
            ..Style::default()
        },
    );
    out.newline();
}

fn stacked(out: &mut Lines, header: &mut [Cell], records: &[Vec<Cell>]) {
    let width = out.width();
    let label = header
        .iter()
        .flatten()
        .map(|line| line.width)
        .max()
        .unwrap_or(1)
        .clamp(2, (width / 3).max(2));
    let widths = [label, width.saturating_sub(label + 3)];
    let align = [Alignment::Left; 2];
    if records.is_empty() {
        for cell in header.iter() {
            draw_record(out, [cell], &[width], &align, false, 1);
        }
    }
    for (n, record) in records.iter().enumerate() {
        if n == 1 {
            // The repeated labels are copies of the first header.
            for run in header.iter_mut().flatten().flat_map(|row| &mut row.runs) {
                run.style.attrs |= GENERATED;
            }
        }
        if n > 0 {
            rule(out, &[width], false);
        }
        for (key, value) in header.iter().zip(record) {
            if widths[1] >= 4 {
                draw_record(out, [key, value], &widths, &align, true, 1);
            } else {
                draw_record(out, [key], &[width], &align, false, 1);
                draw_record(out, [value], &[width], &align, false, 0);
            }
        }
    }
}

fn wrap<'a>(cell: &'a [Row], width: usize) -> Cow<'a, [Row]> {
    if cell.iter().all(|line| line.width <= width) {
        return Cow::Borrowed(cell);
    }
    let mut lines = vec![];
    for line in cell {
        let mut current = Row::default();
        let mut spaces = 0;
        let mut pending = Vec::new();
        for run in &line.runs {
            // A link marker must never occupy a wrapped row of its own.
            if run.style.attrs & DECORATION != 0
                && current.width + spaces + run.style.math.width(&run.text) > width
            {
                continue;
            }
            let mut put = |word: &'a str| {
                if word.bytes().all(|b| b == b' ') {
                    spaces += word.len();
                    pending.push((word, &run.style));
                    return;
                }
                // Delay spaces so wrapping does not leave an extra blank
                // line or shift centered and right-aligned cells.
                if current.width > 0 && current.width + spaces + run.style.math.width(word) > width
                {
                    lines.push(std::mem::take(&mut current));
                }
                // A gap inside a link shares its underline and hit target.
                // Spaces outside it can have a different style, even adjacent ones.
                if current.width > 0 {
                    for &(gap, style) in &pending {
                        current.append(gap, gap.len(), style);
                    }
                }
                pending.clear();
                spaces = 0;
                for g in word.graphemes(true) {
                    let w = run.style.math.width(g);
                    if current.width > 0 && current.width + w > width {
                        lines.push(std::mem::take(&mut current));
                    }
                    current.append(g, w, &run.style);
                }
            };
            // Prefer moving a whole formula, code span or link to the next line.
            if run.style.attrs & (CYAN | DIM) != 0 && run.style.math.width(&run.text) <= width {
                put(&run.text);
            } else {
                run.text.split_word_bounds().for_each(put);
            }
        }
        lines.push(current);
    }
    Cow::Owned(lines)
}

fn draw_record<'a>(
    out: &mut Lines,
    record: impl IntoIterator<Item = &'a Cell>,
    widths: &[usize],
    align: &[Alignment],
    padded: bool,
    bold: usize,
) {
    let columns: Vec<_> = record
        .into_iter()
        .zip(widths)
        .map(|(c, &w)| wrap(c, w))
        .collect();
    let sep = if padded { " │ " } else { "│" };
    let normal = Style::default();
    let border = Style {
        attrs: DIM | GENERATED,
        ..Style::default()
    };
    for y in 0..columns.iter().map(|c| c.len()).max().unwrap_or_default() {
        for (x, column) in columns.iter().enumerate() {
            if x > 0 {
                out.current.append(sep, sep.width(), &border);
            }
            let line = column.get(y);
            let space = widths[x].saturating_sub(line.map_or(0, |l| l.width));
            let left = match align[x] {
                Alignment::Right => space,
                Alignment::Center => space / 2,
                _ => 0,
            };
            if left > 0 {
                out.current.append(&" ".repeat(left), left, &normal);
            }
            if let Some(line) = line {
                for run in &line.runs {
                    let mut style = run.style.clone();
                    if x < bold {
                        style.attrs |= BOLD;
                    }
                    let width = run.text.graphemes(true).map(|s| style.math.width(s)).sum();
                    out.current.append(&run.text, width, &style);
                }
            }
            if x + 1 < columns.len() && space > left {
                out.current
                    .append(&" ".repeat(space - left), space - left, &normal);
            }
        }
        out.newline();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        document::Index,
        layout::{self, Config},
    };

    fn render_rows(text: &str, width: usize) -> Vec<Row> {
        render_with_sizing(text, width, false)
    }
    fn render_with_sizing(text: &str, width: usize, text_sizing: bool) -> Vec<Row> {
        let doc = Session::new(
            Index::build(text.into(), 64),
            "table.md".into(),
            ".".into(),
            "terminal",
        );
        let cfg = Config {
            width,
            height: 20,
            cell: (10, 20),
            images: false,
            style: true,
            text_sizing,
        };
        layout::render(&doc, 0, cfg)
    }

    fn lines(text: &str, width: usize) -> Vec<String> {
        render_rows(text, width)
            .iter()
            .map(|line| {
                let mut output = String::new();
                line.draw(&mut output, false, None);
                assert_eq!(line.width, output.width(), "{output:?}");
                assert!(line.width <= width, "{width} columns: {output:?}");
                output
            })
            .collect()
    }

    #[test]
    fn alignment_and_escaped_pipes() {
        let table = "|left|middle|right|\n|:--|:--:|--:|\n|中|`a\\|b`|12|\n||x||";
        let rows = lines(table, 60);
        assert_eq!(rows[0], "left │ middle │ right");
        assert_eq!(rows[1], "─────┼────────┼──────");
        assert_eq!(rows[2], "中   │  a|b   │    12");
        assert_eq!(rows[3].trim_end(), "     │   x    │");
    }

    #[test]
    fn narrow_grids_do_not_wrap_border_or_split_graphemes() {
        let raw = "|项目|数量|详情|链接|\n|--|--:|:-:|--|\n|👩‍💻é|326|**中文** abcdefghijklmnopqrstuvwxyz|[here](#end)|\n|B|1||🇨🇳|";
        for width in 2..=96 {
            let rows = lines(raw, width);
            let content = rows.join("\n");
            for g in ["👩‍💻", "é", "🇨🇳"] {
                assert_eq!(content.matches(g).count(), 1, "{content}");
            }
            if let Some(border) = rows.iter().find(|row| row.contains('┼')) {
                let positions = |row: &str| {
                    row.match_indices(['│', '┼'])
                        .map(|(n, _)| row[..n].width())
                        .collect::<Vec<_>>()
                };
                assert_eq!(positions(border).len(), 3);
                for row in &rows {
                    assert_eq!(positions(row), positions(border), "{content}");
                }
            }
        }
    }

    #[test]
    fn records_keep_labels_at_small_widths() {
        let rows = lines(
            "|名字|来源|描述|数量|\n|--|--|--|--|\n|例子|书籍|文字|1000|\n|test|PDF|abc|2|",
            16,
        );
        assert_eq!(rows[0], "名字 │ 例子");
        assert_eq!(rows[3], "数量 │ 1000");
        assert_eq!(rows[5], "名字 │ test");
    }

    #[test]
    fn wrapping_keeps_link_spaces_but_not_the_separator_clickable() {
        let table = "|Book|\n|---|\n|[Effective Modern C++](https://example.org) · more text|";
        let rows = render_rows(table, 24);
        let first = &rows[2];
        let mut ansi = String::new();
        first.draw(&mut ansi, true, None);
        assert!(ansi.contains("Effective Modern C++"));
        for col in [9, 16] {
            assert_eq!(
                first.screen_link(col).as_deref(),
                Some("https://example.org")
            );
        }
        assert_eq!(first.screen_link(21), None);
    }

    #[test]
    fn sized_math_preserves_cell_boundaries_and_link_targets() {
        let table = "|a|b|\n|---|---|\n|[$\\mathcal{Xy}$](#test)|$e^{i\\pi}$|\n|c|d|";
        for width in 8..=20 {
            let rows = render_with_sizing(table, width, true);
            let separator = |row: &Row| row.cells().find(|(_, g, _)| *g == "│").unwrap().0;
            assert_eq!(rows.len(), 4);
            assert!(rows.iter().all(|r| r.width <= width));
            assert_eq!(separator(&rows[0]), separator(&rows[2]));
            assert_eq!(separator(&rows[3]), separator(&rows[2]));
            for x in 0..4 {
                assert_eq!(rows[2].screen_link(x).as_deref(), Some("#test"));
            }
            assert_eq!(rows[2].screen_link(4), None);
        }
    }

    #[test]
    fn link_marker_never_wraps_onto_a_separate_row() {
        let table = "|a|b|\n|---|---|\n|[long](https://example.org)|1234|";
        assert_eq!(lines(table, 9)[2..], ["long│1234"]);
        assert_eq!(lines(table, 10)[2..], ["long↗│1234"]);
    }

    #[test]
    fn wrap_words_formula_and_explicit_breaks() {
        let table = "|key|value|\n|---|---|\n|A|alpha beta<br/>测试过 $x^2$|";
        let rows = lines(table, 12);
        assert!(rows.iter().any(|s| s.ends_with("alpha")), "{rows:?}");
        assert!(rows.iter().any(|s| s.ends_with("beta")));
        assert!(rows.iter().any(|s| s.ends_with("测试过")));
        assert!(rows.iter().any(|s| s.ends_with("x²")));
    }
}
