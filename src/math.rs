//! Both views use math-core. Only complex display graphics need the raster engine.
mod terminal;
use latex_rust::{
    BoxContent, Color, Dim, MathBox, MathFont, MathStyle, PngOptions, layout_with_em_size_pt,
    parse, render_png,
};
use lru::LruCache;
use math_core::{LatexToMathML, MathCoreConfig, MathDisplay};
use std::sync::{Arc, LazyLock, Mutex};
pub use terminal::{Format, Line};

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

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Target {
    Browser,
    Terminal { sizing: bool },
}
#[derive(Clone)]
enum Output {
    MathML(Arc<str>),
    Unicode(Arc<terminal::Formula>),
}
type MathCache = LruCache<(String, bool, Target), Output>;

pub fn mathml(tex: &str, block: bool) -> Option<Arc<str>> {
    match convert(tex, block, Target::Browser)? {
        Output::MathML(xml) => Some(xml),
        _ => unreachable!(),
    }
}

pub fn unicode(tex: &str, columns: Option<usize>, sizing: bool) -> Option<Arc<terminal::Formula>> {
    let target = Target::Terminal { sizing };
    match convert(tex, columns.is_some(), target)? {
        Output::Unicode(grid) => columns.is_none_or(|w| grid.width() <= w).then_some(grid),
        _ => unreachable!(),
    }
}

// Cache the final representation for each view. Terminal grids have an
// intrinsic width, so resizing only repeats the fit check above.
fn convert(tex: &str, block: bool, target: Target) -> Option<Output> {
    static CACHE: LazyLock<Mutex<MathCache>> =
        LazyLock::new(|| Mutex::new(LruCache::new(128.try_into().unwrap())));
    let src = body(tex);
    if !allowed(src) {
        return None;
    }
    let key = (src.to_owned(), block, target);
    if let Some(s) = CACHE.lock().unwrap().get(&key) {
        return Some(s.clone());
    }
    // The terminal lays out accent marks itself. Let it parse wide accents
    // whose stretching is unreliable in browsers, without changing the web view.
    static ENGINES: LazyLock<[LatexToMathML; 2]> = LazyLock::new(|| {
        [false, true].map(|allow_unreliable_rendering| {
            let config = MathCoreConfig {
                allow_unreliable_rendering,
                ..Default::default()
            };
            LatexToMathML::new(config, vec![]).expect("no custom macros")
        })
    });
    let conv = &ENGINES[usize::from(matches!(target, Target::Terminal { .. }))];
    let mode = if block {
        MathDisplay::Block
    } else {
        MathDisplay::Inline
    };
    let xml = conv.convert_with_local_state(src, mode).ok()?.mathml;
    let rendered = match target {
        Target::Browser => Output::MathML(xml.into()),
        Target::Terminal { sizing } => {
            Output::Unicode(Arc::new(terminal::layout(xml, block, sizing)?))
        }
    };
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

#[cfg(test)]
mod tests {
    use super::*;
    fn plain(tex: &str, columns: Option<usize>) -> Option<String> {
        Some(
            super::unicode(tex, columns, false)?
                .rows
                .iter()
                .map(Line::plain)
                .collect::<Vec<_>>()
                .join("\n"),
        )
    }
    #[test]
    fn simple() {
        assert_eq!(
            plain(r"$\alpha_i^2 \in \mathbb{R}$", None).unwrap(),
            "αᵢ² ∈ ℝ"
        );
        let formula = plain(r"$$\sum_{i=1}^n i = \frac{n(n+1)}{2}$$", Some(80)).unwrap();
        assert!(formula.contains("──────"));
        assert!(formula.contains("i=1"));
        assert_eq!(formula.lines().count(), 3);
        assert!(
            plain(
                r"$$\begin{bmatrix}1 & 22 \\ 333 & 4\end{bmatrix}$$",
                Some(80)
            )
            .unwrap()
            .contains("⎣")
        );
    }
    #[test]
    fn cached_grids_distinguish_terminal_capabilities_and_recheck_width() {
        let tex = r"$$\mathcal{Xyego}$$";
        assert!(unicode(tex, Some(9), true).is_none());
        let wide = unicode(tex, Some(10), true).unwrap();
        assert_eq!(wide.width(), 10);
        assert_eq!(wide.rows[0].plain(), "𝒳𝓎ℯℊℴ");
        assert_eq!(unicode(tex, Some(5), false).unwrap().width(), 5);
        assert!(unicode(tex, Some(9), true).is_none());
        assert!(mathml(tex, true).unwrap().contains('\u{fe00}'));
        let too_wide = ["$", &"x".repeat(257), "$"].concat();
        assert!(unicode(&too_wide, None, true).is_none());
    }

    #[test]
    fn compact_formulas_keep_scripts_and_nested_scripts_keep_grouping() {
        let tex = r"$$\frac{e^{i\pi}}{\sqrt{X_\theta}}$$";
        let grid = unicode(tex, Some(80), true).unwrap();
        assert_eq!(grid.rows[0].runs[1], (Format::Super, "iπ".into()));
        assert!(grid.rows[2].runs.contains(&(Format::Sub, "θ".into())));
        let nested = unicode(r"$z^{e^{i\pi}}$", None, true).unwrap();
        assert_eq!(nested.rows[0].plain(), "z^{e^{iπ}}");
        assert!(unicode(r"$$\frac{}{}$$", Some(80), false).is_none());
        assert!(unicode(r"$\widehat{ABC}$", None, true).is_none());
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
            assert!(plain(s, None).is_none());
            assert!(mathml(s, false).is_none(), "{s}");
        }
    }
}
