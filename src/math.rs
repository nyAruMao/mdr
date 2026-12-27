//! Small terminal math boxes, with independent MathML and raster backends.
use latex_rust::{
    BoxContent, Color, Dim, MathBox, MathFont, MathStyle, PngOptions, layout_with_em_size_pt,
    parse, render_png,
};
use lru::LruCache;
use math_core::{LatexToMathML, MathCoreConfig, MathDisplay};
use regex::Regex;
use std::sync::{LazyLock, Mutex};
use unicode_width::UnicodeWidthStr;

pub fn body(tex: &str) -> &str {
    let n = if tex.starts_with("$$") || tex.starts_with('\\') {
        2
    } else {
        1
    };
    tex[n..tex.len() - n].trim()
}
fn allowed(tex: &str) -> bool {
    if tex.is_empty() || tex.len() > 4096 || tex.matches('\\').count() > 128 {
        return false;
    }
    let mut level = 0;
    for c in tex.chars() {
        match c {
            '{' => level += 1,
            '}' => level -= 1,
            _ => {}
        }
        if level > 32 {
            return false;
        }
    }
    ![
        "\\def",
        "\\new",
        "\\renew",
        "\\input",
        "\\href",
        "\\html",
        "\\include",
        "\\url",
    ]
    .iter()
    .any(|cmd| tex.contains(cmd))
}

type MathCache = LruCache<(String, bool), String>;
pub fn mathml(tex: &str, block: bool) -> Option<String> {
    static CACHE: LazyLock<Mutex<MathCache>> =
        LazyLock::new(|| Mutex::new(LruCache::new(128.try_into().unwrap())));
    let src = body(tex);
    if !allowed(src) {
        return None;
    }
    let key = (src.to_owned(), block);
    if let Some(s) = CACHE.lock().unwrap().get(&key) {
        return Some(s.clone());
    }
    let config = MathCoreConfig {
        ignore_unknown_commands: false,
        annotation: false,
        ..Default::default()
    };
    let conv = LatexToMathML::new(config, vec![]).ok()?;
    let mode = if block {
        MathDisplay::Block
    } else {
        MathDisplay::Inline
    };
    let rendered = conv.convert_with_local_state(src, mode).ok()?.mathml;
    CACHE.lock().unwrap().put(key, rendered.clone());
    Some(rendered)
}

pub fn png(src: &str, cell_height: u32) -> Option<Vec<u8>> {
    static FONT: LazyLock<Option<MathFont>> = LazyLock::new(|| MathFont::stix_two_math().ok());
    if !allowed(src) {
        return None;
    }
    // The engine uses fixed point-sized struts and line skips in arrays.
    // Keep their proportions relative to a 10 pt em. Scale only the raster
    // resolution so each em still spans two terminal cell heights in the PNG.
    let em_px = 2 * i64::from(cell_height.clamp(14, 48));
    let options = PngOptions {
        display: true,
        font_size_pt: Dim::from_i64(10),
        dpi: Dim::ratio(em_px * 72, 10),
        color: Color::rgb(33, 137, 157),
        ..PngOptions::default()
    };
    let font = FONT.as_ref()?;
    let mut ast = parse(src).ok()?;
    display_case_fractions(&mut ast, false);
    let mut tree =
        layout_with_em_size_pt(&ast, font, MathStyle::Display, &options.font_size_pt).ok()?;
    separate_root_indices(&mut tree);
    // Check the raster budget before the renderer allocates its pixel buffer.
    let em = Dim::from_i64(em_px);
    let w = (&tree.width * &em).ceil_to_u32().ok()?;
    let h = ((&tree.height + &tree.depth) * &em).ceil_to_u32().ok()?;
    if w > 16384 || h > 8192 || w * h > 8_000_000 {
        return None;
    }
    render_png(&tree, font, &options).ok()
}

// Cases default to text style, leaving almost no clearance between a nested
// fraction bar and superscripts at terminal resolution. Promote only the
// outer implicit fraction in a cell. Respect explicit \tfrac and \dfrac.
fn display_case_fractions(node: &mut latex_rust::MathNode, in_case: bool) {
    use latex_rust::{EnvRow, FracStyle, MathNode, MatrixStyle};
    match node {
        MathNode::Matrix(style, _, rows) => {
            for row in rows {
                if let EnvRow::Cells { cells, .. } = row {
                    for cell in cells {
                        display_case_fractions(cell, *style == MatrixStyle::Cases);
                    }
                }
            }
        }
        MathNode::Row(items) => {
            for item in items {
                display_case_fractions(item, in_case);
            }
        }
        MathNode::Delimited(_, inner, _) => display_case_fractions(inner, in_case),
        MathNode::Fraction(kind, _, _) if in_case && *kind == FracStyle::Frac => {
            *kind = FracStyle::Dfrac;
        }
        _ => {}
    }
}

// With STIX Two Math the index can touch the hook of a small radical.
// Lift it within the existing ascent so parent boxes never need resizing.
fn separate_root_indices(root: &mut MathBox) {
    use BoxContent::*;
    let mut pending = vec![root];
    while let Some(node) = pending.pop() {
        match &mut node.content {
            HList(items) => {
                // latex-rust packs an indexed radical as kern, index, kern, sign, radicand.
                if let [left, index, right, sign, _] = items.as_mut_slice()
                    && matches!(left.content, Kern(_))
                    && matches!(right.content, Kern(_))
                    && let Glyph {
                        ch: '√', scale, ..
                    } = &sign.content
                {
                    let room = (&node.height - &index.height - &index.shift).clamp_nonneg();
                    index.shift = &index.shift + room.min(&(scale * Dim::ratio(1, 8)));
                }
                pending.extend(items);
            }
            VList(items) | Overlap(items) => pending.extend(items),
            Frame { inner, .. } | Color(_, inner) | BackColor(_, inner) => pending.push(inner),
            _ => {}
        }
    }
}

fn width(s: &str) -> usize {
    s.width()
}
pub fn padded(s: &str, size: usize, align: pulldown_cmark::Alignment) -> String {
    let n = size.saturating_sub(width(s));
    let left = match align {
        pulldown_cmark::Alignment::Center => n / 2,
        pulldown_cmark::Alignment::Right => n,
        _ => 0,
    };
    format!("{}{s}{}", " ".repeat(left), " ".repeat(n - left))
}

struct Grid {
    rows: Vec<String>,
    base: usize,
}
impl Grid {
    fn line(s: &str) -> Self {
        Self {
            rows: vec![s.into()],
            base: 0,
        }
    }
    fn one(&self) -> Option<&str> {
        (self.rows.len() == 1).then(|| self.rows[0].as_str())
    }
    fn width(&self) -> usize {
        self.rows.iter().map(|s| width(s)).max().unwrap_or(0)
    }
    fn stacked(a: &str, b: &str, c: &str) -> Self {
        let w = width(a).max(width(b)).max(width(c));
        Self {
            rows: [a, b, c]
                .into_iter()
                .filter(|s| !s.is_empty())
                .map(|s| padded(s, w, pulldown_cmark::Alignment::Center))
                .collect(),
            base: usize::from(!a.is_empty()),
        }
    }
    fn join(&mut self, other: Self) -> Option<()> {
        let gap = self.rows[self.base].ends_with('─') && other.rows[other.base].starts_with('─');
        let pos = self.width() + usize::from(gap);
        if pos + other.width() > 256 {
            return None;
        }
        if self.base < other.base {
            self.rows
                .splice(0..0, vec![String::new(); other.base - self.base]);
            self.base = other.base;
        }
        let start = self.base - other.base;
        if start + other.rows.len() > 16 {
            return None;
        }
        self.rows
            .resize(self.rows.len().max(start + other.rows.len()), String::new());
        for (row, value) in self.rows[start..].iter_mut().zip(other.rows) {
            row.push_str(&" ".repeat(pos - width(row)));
            row.push_str(&value);
        }
        Some(())
    }
}
fn map_chars(text: &str, from: &str, to: &str) -> Option<String> {
    text.chars()
        .map(|c| to.chars().nth(from.chars().position(|a| a == c)?))
        .collect()
}
fn script(mark: &str, arg: &str) -> String {
    let mapped = if mark == "^" {
        map_chars(
            arg,
            "0123456789+-=()abcdefghijklmnoprstuvwxyz",
            "⁰¹²³⁴⁵⁶⁷⁸⁹⁺⁻⁼⁽⁾ᵃᵇᶜᵈᵉᶠᵍʰⁱʲᵏˡᵐⁿᵒᵖʳˢᵗᵘᵛʷˣʸᶻ",
        )
    } else {
        map_chars(
            arg,
            "0123456789+-=()aehijklmnoprstuvx",
            "₀₁₂₃₄₅₆₇₈₉₊₋₌₍₎ₐₑₕᵢⱼₖₗₘₙₒₚᵣₛₜᵤᵥₓ",
        )
    };
    mapped.unwrap_or_else(|| format!("{mark}{{{arg}}}"))
}
struct Tokens<'a>(&'a [&'a str]);
impl<'a> Tokens<'a> {
    fn peek(&self) -> &'a str {
        self.0.first().copied().unwrap_or("")
    }
    fn take(&mut self) -> Option<&'a str> {
        let (t, rest) = self.0.split_first()?;
        self.0 = rest;
        Some(t)
    }
    fn argument(&mut self, depth: usize) -> Option<String> {
        if self.peek().trim().is_empty() {
            self.take()?;
        }
        let s = self.atom(false, depth + 1)?.one()?.trim().to_string();
        (!s.is_empty()).then_some(s)
    }
    fn sequence(&mut self, block: bool, depth: usize, stops: &[&str]) -> Option<Grid> {
        let mut result = Grid::line("");
        while !self.0.is_empty() && !stops.contains(&self.peek()) {
            let token = self.peek();
            let mut base = self.atom(block, depth)?;
            let mut scripts = Vec::new();
            loop {
                if self.peek().trim().is_empty() && matches!(self.0.get(1), Some(&"^" | &"_")) {
                    self.take()?;
                }
                if !matches!(self.peek(), "^" | "_") {
                    break;
                }
                let mark = self.take()?;
                if scripts.iter().any(|(m, _)| *m == mark) || token.trim().is_empty() {
                    return None;
                }
                scripts.push((mark, self.argument(depth)?));
            }
            if !scripts.is_empty() {
                if block
                    && matches!(
                        token,
                        r"\sum" | r"\int" | r"\lim" | r"\prod" | r"\bigcup" | r"\bigcap"
                    )
                {
                    let get = |s| {
                        scripts
                            .iter()
                            .find(|(m, _)| *m == s)
                            .map_or("", |(_, v)| v.as_str())
                    };
                    base = Grid::stacked(get("^"), base.one()?, get("_"));
                } else {
                    let mut txt = base.one()?.to_owned();
                    if txt.chars().count() > 1
                        && matches!(token, "{" | r"\frac" | r"\dfrac" | r"\tfrac")
                    {
                        txt = format!("({txt})")
                    }
                    for (m, arg) in scripts {
                        txt.push_str(&script(m, &arg));
                    }
                    base = Grid::line(&txt);
                }
            }
            result.join(base)?;
        }
        Some(result)
    }
    fn atom(&mut self, block: bool, depth: usize) -> Option<Grid> {
        if depth >= 32 {
            return None;
        }
        let token = self.take()?;
        match token {
            "{" => {
                let g = self.sequence(block, depth + 1, &["}"])?;
                return (self.take()? == "}").then_some(g);
            }
            "}" | "^" | "_" | "&" | "$" | "%" | "#" | "\\" => return None,
            _ if token.trim().is_empty() => return Some(Grid::line(" ")),
            _ if !token.starts_with('\\') => return Some(Grid::line(token)),
            _ => {}
        }
        let name = &token[1..];
        let t = match name {
            "left" | "right" => {
                if self.peek() == "." {
                    self.take()?;
                }
                String::new()
            }
            "frac" | "dfrac" | "tfrac" => {
                let a = self.argument(depth)?;
                let b = self.argument(depth)?;
                if block {
                    return Some(Grid::stacked(&a, &"─".repeat(width(&a).max(width(&b))), &b));
                }
                format!("({a})/({b})")
            }
            "sqrt" if self.peek() != "[" => format!("√({})", self.argument(depth)?),
            "mathrm" | "mathbf" | "mathit" | "text" | "operatorname" => self.argument(depth)?,
            "mathbb" => map_chars(&self.argument(depth)?, "RCNZQPH", "ℝℂℕℤℚℙℍ")?,
            "begin" if block => return self.matrix(depth + 1),
            "hat" | "bar" | "tilde" | "vec" | "dot" | "ddot" => {
                let mut v = self.argument(depth)?;
                if v.chars().count() != 1 {
                    return None;
                }
                v.push(match name {
                    "hat" => '\u{302}',
                    "bar" => '\u{304}',
                    "tilde" => '\u{303}',
                    "vec" => '\u{20d7}',
                    "dot" => '\u{307}',
                    _ => '\u{308}',
                });
                v
            }
            _ => symbol(name)?.into(),
        };
        Some(Grid::line(&t))
    }
    fn matrix(&mut self, depth: usize) -> Option<Grid> {
        use pulldown_cmark::Alignment::*;
        let name = self.argument(depth)?;
        let brackets = match name.as_str() {
            "pmatrix" => "⎛⎞⎜⎟⎝⎠()",
            "bmatrix" => "⎡⎤⎢⎥⎣⎦[]",
            "vmatrix" => "││││││||",
            "aligned" | "matrix" => "",
            _ => return Option::None,
        };
        let mut rows = vec![Vec::new()];
        loop {
            let cell = self
                .sequence(false, depth + 1, &["&", r"\\", r"\end"])?
                .one()?
                .trim()
                .to_owned();
            rows.last_mut()?.push(cell);
            match self.take()? {
                r"\end" => {
                    if self.argument(depth)? != name {
                        return Option::None;
                    }
                    break;
                }
                r"\\" if rows.len() < 16 => rows.push(vec![]),
                "&" => {}
                _ => return Option::None,
            }
        }
        let mut sizes = vec![0; rows[0].len()];
        for row in &rows {
            if row.len() != sizes.len() {
                return Option::None;
            }
            for (w, v) in sizes.iter_mut().zip(row) {
                *w = (*w).max(width(v));
            }
        }
        let aligned = name == "aligned";
        let n = rows.len();
        let mut out = Vec::new();
        for (i, row) in rows.iter().enumerate() {
            let mut line = row
                .iter()
                .enumerate()
                .map(|(j, v)| {
                    padded(
                        v,
                        sizes[j],
                        if !aligned {
                            Center
                        } else if j % 2 == 0 {
                            Right
                        } else {
                            Left
                        },
                    )
                })
                .collect::<Vec<_>>()
                .join(if aligned { " " } else { "  " });
            if !brackets.is_empty() {
                let idx = if n == 1 {
                    6
                } else if i == 0 {
                    0
                } else if i + 1 == n {
                    4
                } else {
                    2
                };
                line = format!(
                    "{} {line} {}",
                    brackets.chars().nth(idx)?,
                    brackets.chars().nth(idx + 1)?
                );
            }
            out.push(line);
        }
        Some(Grid {
            rows: out,
            base: if aligned { 0 } else { n / 2 },
        })
    }
}
pub fn unicode(tex: &str, columns: Option<usize>) -> Option<String> {
    static TOKEN: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?s)\\(?:[a-zA-Z]+|.)|\s+|.").unwrap());
    let src = body(tex);
    if !allowed(src) {
        return None;
    }
    let tokens = TOKEN.find_iter(src).map(|m| m.as_str()).collect::<Vec<_>>();
    let grid = Tokens(&tokens).sequence(columns.is_some(), 0, &[])?;
    if grid.width() == 0 || columns.is_some_and(|w| grid.width() > w) {
        return None;
    }
    Some(
        grid.rows
            .iter()
            .map(|s| s.trim_end())
            .collect::<Vec<_>>()
            .join("\n"),
    )
}
fn symbol(name: &str) -> Option<&str> {
    Some(match name {
        "alpha" => "α",
        "beta" => "β",
        "gamma" => "γ",
        "delta" => "δ",
        "epsilon" => "ϵ",
        "zeta" => "ζ",
        "eta" => "η",
        "theta" => "θ",
        "iota" => "ι",
        "kappa" => "κ",
        "lambda" => "λ",
        "mu" => "μ",
        "nu" => "ν",
        "xi" => "ξ",
        "omicron" => "ο",
        "pi" => "π",
        "rho" => "ρ",
        "sigma" => "σ",
        "tau" => "τ",
        "upsilon" => "υ",
        "phi" => "ϕ",
        "chi" => "χ",
        "psi" => "ψ",
        "omega" => "ω",
        "Gamma" => "Γ",
        "Delta" => "Δ",
        "Theta" => "Θ",
        "Lambda" => "Λ",
        "Xi" => "Ξ",
        "Pi" => "Π",
        "Sigma" => "Σ",
        "Upsilon" => "Υ",
        "Phi" => "Φ",
        "Psi" => "Ψ",
        "Omega" => "Ω",
        "varepsilon" => "ε",
        "varphi" => "φ",
        "vartheta" => "ϑ",
        "ell" => "ℓ",
        "cdot" => "·",
        "times" => "×",
        "div" => "÷",
        "pm" => "±",
        "mp" => "∓",
        "circ" => "∘",
        "le" => "≤",
        "leq" => "≤",
        "ge" => "≥",
        "geq" => "≥",
        "ne" => "≠",
        "neq" => "≠",
        "approx" => "≈",
        "equiv" => "≡",
        "sim" => "∼",
        "propto" => "∝",
        "infty" => "∞",
        "to" => "→",
        "rightarrow" => "→",
        "leftarrow" => "←",
        "mapsto" => "↦",
        "Rightarrow" => "⇒",
        "implies" => "⇒",
        "Leftrightarrow" => "⇔",
        "iff" => "⇔",
        "forall" => "∀",
        "exists" => "∃",
        "neg" => "¬",
        "land" => "∧",
        "lor" => "∨",
        "in" => "∈",
        "notin" => "∉",
        "subset" => "⊂",
        "subseteq" => "⊆",
        "supset" => "⊃",
        "supseteq" => "⊇",
        "cup" => "∪",
        "cap" => "∩",
        "emptyset" => "∅",
        "setminus" => "∖",
        "partial" => "∂",
        "nabla" => "∇",
        "sum" => "∑",
        "int" => "∫",
        "prod" => "∏",
        "oint" => "∮",
        "iint" => "∬",
        "bigcup" => "⋃",
        "bigcap" => "⋂",
        "oplus" => "⊕",
        "otimes" => "⊗",
        "perp" => "⊥",
        "parallel" => "∥",
        "angle" => "∠",
        "lceil" => "⌈",
        "rceil" => "⌉",
        "lfloor" => "⌊",
        "rfloor" => "⌋",
        "lbrace" => "{",
        "rbrace" => "}",
        "vert" => "|",
        "Vert" => "‖",
        "mid" => "∣",
        "ldots" => "…",
        "dots" => "…",
        "cdots" => "⋯",
        "vdots" => "⋮",
        "ddots" => "⋱",
        "langle" => "⟨",
        "rangle" => "⟩",
        "lVert" => "‖",
        "rVert" => "‖",
        "|" => "‖",
        "quad" => "  ",
        "qquad" => "    ",
        "!" => "",
        "," => " ",
        ";" => " ",
        ":" => " ",
        "{" => "{",
        "}" => "}",
        "%" => "%",
        "$" => "$",
        "#" => "#",
        "&" => "&",
        "_" => "_",
        " " => " ",
        "sin" => "sin",
        "cos" => "cos",
        "tan" => "tan",
        "cot" => "cot",
        "arcsin" => "arcsin",
        "arccos" => "arccos",
        "arctan" => "arctan",
        "log" => "log",
        "ln" => "ln",
        "exp" => "exp",
        "lim" => "lim",
        "max" => "max",
        "min" => "min",
        "sup" => "sup",
        "inf" => "inf",
        "det" => "det",
        "gcd" => "gcd",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn simple() {
        assert_eq!(
            unicode(r"$\alpha_i^2 \in \mathbb{R}$", None).unwrap(),
            "αᵢ² ∈ ℝ"
        );
        let formula = unicode(r"$$\sum_{i=1}^n i = \frac{n(n+1)}{2}$$", Some(80)).unwrap();
        assert!(formula.contains("──────"));
        assert!(formula.contains("i=1"));
        assert_eq!(formula.lines().count(), 3);
        assert!(
            unicode(
                r"$$\begin{bmatrix}1 & 22 \\ 333 & 4\end{bmatrix}$$",
                Some(80)
            )
            .unwrap()
            .contains("⎣")
        );
    }
    #[test]
    fn complex() {
        for t in [
            r"\sqrt[3]{x}",
            r"\frac{1}{1+\frac{1}{x}}",
            r"f(x)=\begin{cases}x^2&x>0\\0&x\le0\end{cases}",
            r"\begin{aligned}a&=x\\b&=y\end{aligned}",
        ] {
            let html = mathml(&["$$", t, "$$"].concat(), true).unwrap();
            if t.contains("begin") {
                assert_eq!(html.matches("<mtr").count(), 2, "{html}")
            }
            let image = png(t, 20).expect(t);
            assert!(
                image::load_from_memory(&image)
                    .unwrap()
                    .to_rgba8()
                    .pixels()
                    .any(|p| p[3] > 0)
            );
        }
    }
    #[test]
    fn root_index_is_clear_of_the_hook() {
        for height in [14, 20, 26, 32, 48] {
            let bytes = png(r"\sqrt[3]{x}", height).unwrap();
            let img = image::load_from_memory(&bytes).unwrap().to_rgba8();
            // Only the index and the hook occupy the left quarter. They
            // should form two bands of ink with clear scanlines between.
            let mut ink = img
                .rows()
                .map(|row| row.take((img.width() / 4) as usize).any(|p| p[3] > 48))
                .skip_while(|&filled| !filled);
            assert!(ink.by_ref().take_while(|&filled| filled).count() > 0);
            assert!(
                ink.any(|filled| filled),
                "index touches radical at {height}px"
            );
        }
    }

    #[test]
    fn cases_keep_spacing_and_use_display_fractions() {
        let src = r"f(x)=\begin{cases}\sqrt[3]{x}&x\ge 0\\\frac{1}{1+\frac{1}{x^2}}&x<0\end{cases}";
        let display = src.replacen(r"\frac", r"\dfrac", 1);
        let compact = src.replacen(r"\frac", r"\tfrac", 1);
        let raster = |tex, height| image::load_from_memory(&png(tex, height).unwrap()).unwrap();
        let normal = raster(src, 16);
        assert!(normal == raster(&display, 16));
        assert!(normal.height() > raster(&compact, 16).height());
        // Changing terminal zoom scales the entire layout, including row gaps.
        // Ceiling to integral pixels can account for at most two pixels.
        let zoom = raster(src, 48);
        assert!(zoom.height().abs_diff(normal.height() * 3) <= 2);
        assert!(zoom.width().abs_diff(normal.width() * 3) <= 2);
    }

    #[test]
    fn malformed() {
        for s in [r"$\unknown{x}$", r"\(\frac{x}\)", r"$a^2^3$"] {
            assert!(unicode(s, None).is_none());
            assert!(mathml(s, false).is_none(), "{s}");
        }
    }
}
