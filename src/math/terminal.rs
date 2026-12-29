//! Lay out the browser's MathML as bounded, baseline-aligned Unicode rows.
//! TeX commands and mathematical alphabets are handled once, by math-core.
use pulldown_cmark::Alignment;
use roxmltree::{Document, Node, ParsingOptions};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

const MAX_ROWS: usize = 16;
const MAX_COLUMNS: usize = 256;

#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    #[default]
    Normal,
    Calligraphic,
    Super,
    Sub,
}

impl Format {
    pub fn width(self, s: &str) -> usize {
        match self {
            Self::Calligraphic => 2 * s.graphemes(true).count(),
            _ => s.width(),
        }
    }
}

#[derive(Default)]
pub struct Line {
    pub runs: Vec<(Format, String)>,
    pub width: usize,
}
impl Line {
    fn text(s: &str) -> Self {
        let mut line = Self::default();
        line.push(Format::Normal, s);
        line
    }
    fn push(&mut self, format: Format, s: &str) {
        if s.is_empty() {
            return;
        }
        self.width += format.width(s);
        if let Some((kind, text)) = self.runs.last_mut()
            && *kind == format
        {
            text.push_str(s);
        } else {
            self.runs.push((format, s.to_owned()));
        }
    }
    fn append(&mut self, other: Self) {
        for (kind, s) in other.runs {
            self.push(kind, &s);
        }
    }
    fn spaces(&mut self, n: usize) {
        if n != 0 {
            self.push(Format::Normal, &" ".repeat(n));
        }
    }
    pub(super) fn plain(&self) -> String {
        self.runs.iter().map(|(_, t)| t.as_str()).collect()
    }
    fn trim_spaces(&mut self) {
        if let Some((Format::Normal, s)) = self.runs.first_mut() {
            let n = s.len() - s.trim_start_matches(' ').len();
            self.width -= n;
            s.drain(..n);
        }
        self.trim_end();
    }
    fn trim_end(&mut self) {
        if let Some((Format::Normal, s)) = self.runs.last_mut() {
            let n = s.trim_end_matches(' ').len();
            self.width -= s.len() - n;
            s.truncate(n);
        }
    }
    fn aligned(self, width: usize, align: Alignment) -> Self {
        let space = width.saturating_sub(self.width);
        let left = match align {
            Alignment::Center => space / 2,
            Alignment::Right => space,
            _ => 0,
        };
        let mut line = Self::default();
        line.spaces(left);
        line.append(self);
        line.spaces(space - left);
        line
    }
}

pub struct Formula {
    pub rows: Vec<Line>,
    base: usize,
    pub prefer_graphic: bool,
}
impl Formula {
    fn new(rows: Vec<Line>, base: usize) -> Self {
        Self {
            rows,
            base,
            prefer_graphic: false,
        }
    }
    fn line(line: Line) -> Self {
        Self::new(vec![line], 0)
    }
    fn one(mut self) -> Option<Line> {
        (self.rows.len() == 1).then(|| self.rows.pop().unwrap())
    }
    pub fn width(&self) -> usize {
        self.rows.iter().map(|r| r.width).max().unwrap_or(0)
    }
    fn stacked(top: Line, middle: Line, bottom: Line) -> Self {
        let w = top.width.max(middle.width).max(bottom.width);
        let base = usize::from(top.width > 0);
        let rows = [top, middle, bottom]
            .into_iter()
            .filter(|l| l.width > 0)
            .map(|line| line.aligned(w, Alignment::Center))
            .collect();
        Self::new(rows, base)
    }
    fn join(&mut self, other: Self) -> Option<()> {
        let pos = self.width();
        let height = self.base.max(other.base)
            + (self.rows.len() - self.base).max(other.rows.len() - other.base);
        if pos + other.width() > MAX_COLUMNS || height > MAX_ROWS {
            return None;
        }
        if self.base < other.base {
            self.rows
                .splice(0..0, (self.base..other.base).map(|_| Line::default()));
            self.base = other.base;
        }
        self.rows.resize_with(height, Line::default);
        for (row, line) in self.rows[self.base - other.base..]
            .iter_mut()
            .zip(other.rows)
        {
            row.spaces(pos - row.width);
            row.append(line);
        }
        Some(())
    }
}

// These substitutions are for portable terminal text, independent of TeX.
// Never turn just the representable half of a script into raised characters.
fn script(s: &str, kind: Format) -> Option<String> {
    if kind == Format::Super && s.chars().all(|c| matches!(c, '′' | '″' | '‴' | '⁗')) {
        return Some(s.to_owned());
    }
    let (from, to) = if kind == Format::Super {
        (
            "0123456789+-−=()abcdefghijklmnoprstuvwxyz",
            "⁰¹²³⁴⁵⁶⁷⁸⁹⁺⁻⁻⁼⁽⁾ᵃᵇᶜᵈᵉᶠᵍʰⁱʲᵏˡᵐⁿᵒᵖʳˢᵗᵘᵛʷˣʸᶻ",
        )
    } else {
        (
            "0123456789+-−=()aehijklmnoprstuvx",
            "₀₁₂₃₄₅₆₇₈₉₊₋₋₌₍₎ₐₑₕᵢⱼₖₗₘₙₒₚᵣₛₜᵤᵥₓ",
        )
    };
    s.chars()
        .map(|c| to.chars().nth(from.chars().position(|a| a == c)?))
        .collect()
}

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Display,
    Inline,
    Compact,
    Script,
}

impl Mode {
    // A fraction or root uses tighter spacing. Only scripts nested inside
    // another script need portable grouping, since OSC 66 cannot nest.
    fn compact(self) -> Self {
        if self == Self::Script {
            self
        } else {
            Self::Compact
        }
    }
}

struct Renderer {
    sizing: bool,
    prefer_graphic: bool,
    roots_and_fractions: usize,
}

impl Renderer {
    fn render(&mut self, node: Node, mode: Mode) -> Option<Formula> {
        let tag = node.tag_name().name();
        let value = node.text().unwrap_or_default();
        let args = || node.children().filter(Node::is_element);
        let line = match tag {
            "math" | "mrow" | "mstyle" | "mtd" | "mpadded" => return self.row(node, mode),
            "mi" => {
                // Math-core marks script capitals with VS1/VS2, which some
                // fallback fonts cannot display. Lowercase uses Mathematical
                // Script Small letters, with three in Letterlike Symbols.
                let mut line = Line::default();
                for g in value.graphemes(true) {
                    let letter = g.trim_end_matches(['\u{fe00}', '\u{fe01}']);
                    let is_script = letter != g
                        || matches!(letter.chars().next(), Some('𝒶'..='𝓏' | 'ℯ' | 'ℊ' | 'ℴ'));
                    let format = if self.sizing && is_script {
                        Format::Calligraphic
                    } else {
                        Format::Normal
                    };
                    line.push(format, letter);
                }
                line
            }
            "mtext" | "mn" | "ms" => Line::text(&value.replace('\u{a0}', " ")),
            "mo" => Line::text(match value {
                "\u{2061}" if node.attribute("lspace").is_some() => " ",
                "\u{2061}" | "\u{2062}" | "\u{2063}" => "",
                _ => value,
            }),
            "mspace" => {
                let em = node
                    .attribute("width")
                    .and_then(|w| w.strip_suffix("em"))
                    .and_then(|s| s.parse::<f32>().ok())
                    .unwrap_or(0.);
                let n = (em * 2.).ceil().clamp(0., 8.) as usize;
                Line::text(&" ".repeat(n))
            }
            "mfrac" => {
                self.roots_and_fractions += 1;
                let mut a = args();
                let num = self.render(a.next()?, mode.compact())?.one()?;
                let den = self.render(a.next()?, mode.compact())?.one()?;
                if num.width == 0 || den.width == 0 {
                    return None;
                }
                if node.attribute("linethickness") == Some("0") {
                    self.prefer_graphic = true;
                    let mut line = num;
                    line.push(Format::Normal, " choose ");
                    line.append(den);
                    line
                } else if mode == Mode::Display {
                    let bar = Line::text(&"─".repeat(num.width.max(den.width)));
                    return Some(Formula::stacked(num, bar, den));
                } else {
                    let mut line = Line::text("(");
                    line.append(num);
                    line.push(Format::Normal, ")/(");
                    line.append(den);
                    line.push(Format::Normal, ")");
                    line
                }
            }
            "msqrt" | "mroot" => {
                self.roots_and_fractions += 1;
                let mut a = args();
                let body = self.render(a.next()?, mode.compact())?.one()?;
                let mut line = Line::default();
                if tag == "mroot" {
                    self.prefer_graphic = true;
                    let index = self.render(a.next()?, Mode::Script)?.one()?.plain();
                    self.attach(&mut line, &index, Format::Super, mode);
                }
                line.push(Format::Normal, "√(");
                line.append(body);
                line.push(Format::Normal, ")");
                line
            }
            "msup" | "msub" | "msubsup" | "mover" | "munder" | "munderover" => {
                return self.scripts(node, mode);
            }
            "mtable" => return self.table(node, mode),
            _ => return None,
        };
        (line.width <= MAX_COLUMNS).then(|| Formula::line(line))
    }

    fn row(&mut self, node: Node, mode: Mode) -> Option<Formula> {
        let mut grid = Formula::line(Line::default());
        let mut space = false;
        let mut prev_frac = false;
        let mut children = node.children().filter(Node::is_element);
        // MathML fences surround a whole row, including matrices and
        // parenthesized sums. Do not mistake an infix operator for a fence.
        let fences = if let Some(first) = node.first_element_child()
            && let Some(last) = node.last_element_child()
            && first != last
            && first.has_tag_name("mo")
            && last.has_tag_name("mo")
            && matches!(first.text(), Some("(" | "[" | "{" | "|" | "‖"))
            && matches!(last.text(), Some(")" | "]" | "}" | "|" | "‖" | "\u{2063}"))
            && first.attribute("stretchy") != Some("false")
        {
            children.next();
            children.next_back();
            Some((first.text()?, last.text()?))
        } else {
            None
        };
        for child in children {
            let (before, after) = spacing(child, mode);
            let fraction = child.has_tag_name("mfrac");
            if grid.width() > 0 && (space || before || prev_frac && fraction) {
                grid.join(Formula::line(Line::text(" ")))?;
            }
            grid.join(self.render(child, mode)?)?;
            space = after;
            prev_frac = fraction;
        }
        if let Some((left, right)) = fences {
            self.fence(grid, left, right)
        } else {
            Some(grid)
        }
    }
    fn attach(&self, line: &mut Line, arg: &str, kind: Format, mode: Mode) {
        if let Some(mapped) = script(arg, kind) {
            line.push(Format::Normal, &mapped);
        } else if self.sizing && mode != Mode::Script && !arg.contains(['{', '}']) {
            line.push(kind, arg);
        } else {
            let mark = if kind == Format::Super { '^' } else { '_' };
            line.push(Format::Normal, &format!("{mark}{{{arg}}}"));
        }
    }
    fn scripts(&mut self, node: Node, mode: Mode) -> Option<Formula> {
        let mut args = node.children().filter(Node::is_element);
        let b = args.next()?;
        let tag = node.tag_name().name();
        let mut base = self.render(b, mode)?;
        let mut lower = Line::default();
        let mut upper = Line::default();
        if !matches!(tag, "msup" | "mover") {
            lower = self.render(args.next()?, Mode::Script)?.one()?;
        }
        if !matches!(tag, "msub" | "munder") {
            upper = self.render(args.next()?, Mode::Script)?.one()?;
        }
        // MathML can reserve the width of a label with a second, invisible
        // layer of spaces. It must not become a visible empty script.
        lower.trim_spaces();
        upper.trim_spaces();
        if node.attribute("accent") == Some("true") || node.attribute("accentunder") == Some("true")
        {
            let under = node.has_attribute("accentunder");
            let mark = if under { lower.plain() } else { upper.plain() };
            return accent(base.one()?, &mark, under).map(Formula::line);
        }
        let limits = matches!(tag, "munder" | "mover" | "munderover")
            || b.has_tag_name("mo")
                && b.text()
                    .is_some_and(|s| s.starts_with(['∫', '∬', '∭', '∮']));
        if mode == Mode::Display && limits && base.width() > 0 {
            return Some(Formula::stacked(upper, base.one()?, lower));
        }
        if (b.has_tag_name("mrow")
            && b.children().filter(Node::is_element).count() > 1
            && b.first_element_child()
                .is_some_and(|n| !n.has_tag_name("mspace") && !n.has_tag_name("mo")))
            || b.has_tag_name("mfrac")
        {
            base = self.fence(base, "(", ")")?;
        }
        // Scripts on a multi-row base belong at the outer corners.
        let width = base.width();
        for (arg, kind, row) in [
            (lower, Format::Sub, base.rows.len().checked_sub(1)?),
            (upper, Format::Super, 0),
        ] {
            if arg.width > 0 {
                let line = &mut base.rows[row];
                line.spaces(width.saturating_sub(line.width));
                self.attach(line, &arg.plain(), kind, mode);
            }
        }
        Some(base)
    }
    fn table(&mut self, node: Node, mode: Mode) -> Option<Formula> {
        // A numbered equation is wrapped in a full-width one-row table.
        // Keep the body in display style, with the tag on its baseline.
        if mode == Mode::Display
            && node.attribute("style") == Some("width: 100%")
            && let Some(row) = node.first_element_child()
            && row.next_sibling_element().is_none()
        {
            let mut grid = Formula::line(Line::default());
            for cell in row.children().filter(Node::is_element) {
                let content = self.render(cell, mode)?;
                if content.width() == 0 {
                    continue;
                }
                if grid.width() > 0 {
                    grid.join(Formula::line(Line::text("  ")))?;
                }
                grid.join(content)?;
            }
            return Some(grid);
        }
        let mut rows = Vec::new();
        let mut widths = Vec::new();
        for row in node.children().filter(Node::is_element) {
            if !row.has_tag_name("mtr") || rows.len() == MAX_ROWS {
                return None;
            }
            let mut cells = Vec::new();
            for (i, cell) in row.children().filter(Node::is_element).enumerate() {
                if !cell.has_tag_name("mtd") {
                    return None;
                }
                let cell_mode = if mode == Mode::Script {
                    mode
                } else {
                    Mode::Inline
                };
                let line = self.render(cell, cell_mode)?.one()?;
                let style = cell.attribute("style").unwrap_or_default();
                let align = if style.contains("text-align: right") {
                    Alignment::Right
                } else if style.contains("text-align: left") {
                    Alignment::Left
                } else {
                    Alignment::Center
                };
                if rows.is_empty() {
                    widths.push(0usize);
                }
                let w = widths.get_mut(i)?;
                *w = (*w).max(line.width);
                cells.push((line, align));
            }
            if cells.is_empty() || widths.len() != cells.len() {
                return None;
            }
            rows.push(cells);
        }
        if rows.is_empty() || widths.iter().sum::<usize>() + widths.len() - 1 > MAX_COLUMNS {
            return None;
        }
        let aligned = rows[0][0].1 == Alignment::Right;
        let mut output = vec![];
        let mut line = Line::default();
        for cells in rows {
            if line.width > 0 {
                line.push(Format::Normal, "; ");
            }
            for (i, (cell, align)) in cells.into_iter().enumerate() {
                if mode == Mode::Display {
                    if i > 0 {
                        line.spaces(if aligned { 1 } else { 2 });
                    }
                    line.append(cell.aligned(widths[i], align));
                } else {
                    if i > 0 {
                        line.push(Format::Normal, ", ");
                    }
                    line.append(cell);
                }
            }
            if mode == Mode::Display {
                output.push(std::mem::take(&mut line));
            }
        }
        if mode != Mode::Display {
            output.push(line);
        }
        let base = if aligned { 0 } else { output.len() / 2 };
        Some(Formula::new(output, base))
    }

    fn fence(&mut self, grid: Formula, left: &str, right: &str) -> Option<Formula> {
        let pairs = match (left, right) {
            ("(", ")") => [("⎛", "⎞"), ("⎜", "⎟"), ("⎝", "⎠")],
            ("[", "]") => [("⎡", "⎤"), ("⎢", "⎥"), ("⎣", "⎦")],
            ("{", "\u{2063}") => {
                self.prefer_graphic = true;
                [("⎧", ""), ("⎪", ""), ("⎩", "")]
            }
            _ => [(left, right); 3],
        };
        let n = grid.rows.len();
        let width = grid.width();
        let mut rows = vec![];
        for (i, row) in grid.rows.into_iter().enumerate() {
            let (a, b) = if n == 1 {
                (left, right)
            } else if i == 0 {
                pairs[0]
            } else if i + 1 == n {
                pairs[2]
            } else {
                pairs[1]
            };
            let mut line = Line::text(a);
            if n > 1 {
                line.spaces(1);
            }
            line.append(row.aligned(width, Alignment::Left));
            if !b.is_empty() && b != "\u{2063}" {
                if n > 1 {
                    line.spaces(1);
                }
                line.push(Format::Normal, b);
            }
            rows.push(line);
        }
        Some(Formula::new(rows, grid.base))
    }
}

// Keep the interior of scripts, roots and fractions compact. At the top
// level, use MathML's spacing overrides and keep punctuation next to its base.
fn spacing(node: Node, mode: Mode) -> (bool, bool) {
    if matches!(mode, Mode::Compact | Mode::Script) {
        return (false, false);
    }
    if matches!(node.tag_name().name(), "munderover" | "munder" | "msubsup")
        && node
            .first_element_child()
            .is_some_and(|n| n.has_tag_name("mo"))
    {
        return (false, true);
    }
    if !node.has_tag_name("mo") {
        return (false, false);
    }
    let op = node.text().unwrap_or_default();
    if op.is_empty()
        || op.starts_with(['\u{2061}', '\u{2062}', '\u{2063}'])
        || "()⟨⟩[]{}⌊⌋⌈⌉|‖/.!′″".contains(op)
        || matches!(node.attribute("form"), Some("prefix" | "postfix"))
    {
        return (false, false);
    }
    let before = node.attribute("lspace") != Some("0") && !matches!(op, "," | ";");
    let after = node.attribute("rspace") != Some("0");
    (before, after)
}

// Convert spacing accents to combining marks only if their scope survives.
fn accent(mut line: Line, mark: &str, under: bool) -> Option<Line> {
    let combining = match mark {
        "ˆ" | "^" => '\u{302}',
        "˜" | "~" if under => '\u{330}',
        "˜" | "~" => '\u{303}',
        "¯" => '\u{304}',
        "˙" => '\u{307}',
        "¨" => '\u{308}',
        "ˇ" => '\u{30c}',
        "˘" => '\u{306}',
        "´" => '\u{301}',
        "\u{332}" if !under => '\u{305}',
        _ if mark.chars().count() == 1 && mark.width() == 0 => mark.chars().next()?,
        _ => return None,
    };
    if line.plain().graphemes(true).count() != 1 {
        return None;
    }
    line.runs.last_mut()?.1.push(combining);
    Some(line)
}

pub(super) fn layout(mut xml: String, block: bool, sizing: bool) -> Option<Formula> {
    // The emitter targets HTML. Resolve the two HTML-only math entities
    // before parsing its output as XML, leaving escaped literal text alone.
    if xml.contains('&') {
        xml = xml
            .replace("&ApplyFunction;", "\u{2061}")
            .replace("&InvisibleTimes;", "\u{2062}");
    }
    let doc = Document::parse_with_options(
        &xml,
        ParsingOptions {
            nodes_limit: 8192,
            ..Default::default()
        },
    )
    .ok()?;
    if doc.descendants().any(|n| n.ancestors().nth(64).is_some()) {
        return None;
    }
    let mut renderer = Renderer {
        sizing,
        prefer_graphic: false,
        roots_and_fractions: 0,
    };
    let mode = if block { Mode::Display } else { Mode::Inline };
    let mut grid = renderer.render(doc.root_element(), mode)?;
    if grid.width() == 0 || grid.width() > MAX_COLUMNS || grid.rows.len() > MAX_ROWS {
        return None;
    }
    for row in &mut grid.rows {
        row.trim_end();
    }
    grid.prefer_graphic = renderer.prefer_graphic || renderer.roots_and_fractions > 1;
    Some(grid)
}
