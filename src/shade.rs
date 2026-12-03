//! The shade characters ░▒▓ (U+2591-2593) as the GUIs draw them: dots of the text colour
//! over the cell's background, the CP437 way (user report 2026-12-02: a FANSI MUD's `+c`
//! table showed them as flat grey blocks, where a terminal - and so the console - draws
//! dotted glyphs). One pattern for both GUIs: the native GUI paints `quads` (output.rs
//! `paint_cell`); app.js masks a cell with `tile_url`'s tile (style.css `.blk-shade-*`,
//! pinned to this file by `app_js_draws_shades_by_the_same_pattern`).
//!
//! A pattern is counted in dots from the window's top-left, so it runs on across cells
//! and rows without a seam; a dot is `dot_px` device pixels, one logical pixel on HiDPI.

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Shade {
    /// ░: a quarter of the dots, every other one on every other row, staggered.
    Light,
    /// ▒: half, a checkerboard.
    Medium,
    /// ▓: three quarters, the light shade's complement.
    Dark,
}

impl Shade {
    pub const ALL: [Shade; 3] = [Shade::Light, Shade::Medium, Shade::Dark];

    pub fn of(c: char) -> Option<Shade> {
        match c {
            '░' => Some(Shade::Light),
            '▒' => Some(Shade::Medium),
            '▓' => Some(Shade::Dark),
            _ => None,
        }
    }

    /// Its name in app.js and style.css (`blk-shade-<name>`).
    pub fn name(self) -> &'static str {
        match self {
            Shade::Light => "light",
            Shade::Medium => "medium",
            Shade::Dark => "dark",
        }
    }
}

/// Whether dot (`x`, `y`), counted from the window's top-left, is drawn in the text colour.
pub fn lit(shade: Shade, x: i64, y: i64) -> bool {
    // ░: even rows, alternate dots, every other such row moved along by one.
    let light = y.rem_euclid(2) == 0 && (x + y.div_euclid(2).rem_euclid(2)).rem_euclid(2) == 1;
    match shade {
        Shade::Light => light,
        Shade::Medium => (x + y).rem_euclid(2) == 1,
        Shade::Dark => !light,
    }
}

/// A dot's size in device pixels at `scale`: one logical pixel, never less than one.
pub fn dot_px(scale: f32) -> i64 {
    (scale.round() as i64).max(1)
}

/// The pattern's period in dots: 2 across, and 4 down for ░ and ▓ (2 for ▒).
pub fn period(shade: Shade) -> (i64, i64) {
    match shade {
        Shade::Medium => (2, 2),
        Shade::Light | Shade::Dark => (2, 4),
    }
}

/// One rectangle to paint, in device pixels: in the text colour all over (`checker` false),
/// or as GPUI's `checkerboard(colour, dot)` draws it - a pixel `dot`-sized squares from the
/// rectangle's own corner, drawn where their column and row add up to an odd number.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Quad {
    pub x: i64,
    pub y: i64,
    pub w: i64,
    pub h: i64,
    pub checker: bool,
}

/// The rectangles that draw `shade` over the cell at (`cx`, `cy`), `cw` x `ch` device
/// pixels, with dots of `dot` pixels. A rectangle may start up to a dot before the cell
/// (to keep the window-wide pattern in step): the caller clips to the cell.
pub fn quads(shade: Shade, cx: i64, cy: i64, cw: i64, ch: i64, dot: i64) -> Vec<Quad> {
    let dot = dot.max(1);
    if cw <= 0 || ch <= 0 {
        return Vec::new();
    }
    // The dot column at or before the cell's left edge with the given parity, in pixels.
    let column_with_parity = |parity: i64| {
        let first = cx.div_euclid(dot);
        let col = if first.rem_euclid(2) == parity.rem_euclid(2) { first } else { first - 1 };
        col * dot
    };
    let right = cx + cw;
    let rows = cy.div_euclid(dot)..=(cy + ch - 1).div_euclid(dot);
    match shade {
        // A checkerboard quad lights (column + row) odd, counted from its corner: with the
        // corner on an even (column + row), that is the window's own checkerboard.
        Shade::Medium => {
            let row = cy.div_euclid(dot);
            let x = column_with_parity(row);
            vec![Quad { x, y: row * dot, w: right - x, h: cy + ch - row * dot, checker: true }]
        }
        // One dot tall, a checkerboard quad lights its odd columns: a row of `lit` is a
        // quad whose corner column has the parity that puts the lit dots there.
        Shade::Light | Shade::Dark => {
            let mut out = Vec::new();
            for row in rows {
                if row.rem_euclid(2) == 1 {
                    // ░ draws nothing on odd rows, ▓ all of them.
                    if shade == Shade::Dark {
                        out.push(Quad { x: cx, y: row * dot, w: cw, h: dot, checker: false });
                    }
                    continue;
                }
                // ░ lights x with (x + s) odd, s = (row / 2) % 2: a corner column of parity s.
                // ▓ lights the rest: parity s + 1.
                let s = row.div_euclid(2).rem_euclid(2);
                let x = column_with_parity(if shade == Shade::Light { s } else { s + 1 });
                out.push(Quad { x, y: row * dot, w: right - x, h: dot, checker: true });
            }
            out
        }
    }
}

/// `shade`'s tile for app.js's mask: one period of `lit`, in dots, as an SVG data URL for
/// CSS (`url("...")`), its size set by `--shade-dot`.
pub fn tile_url(shade: Shade) -> String {
    let (w, h) = period(shade);
    let mut path = String::new();
    for y in 0..h {
        for x in 0..w {
            if lit(shade, x, y) {
                path.push_str(&format!("M{x} {y}h1v1h-1z"));
            }
        }
    }
    format!(
        "data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg' width='{w}' height='{h}' shape-rendering='crispEdges'%3E%3Cpath d='{path}'/%3E%3C/svg%3E"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What `quads` paints at device pixel (`px`, `py`), clipped to the cell, as GPUI draws
    /// a checkerboard: the pixel's centre against the quad's corner.
    fn painted(quads: &[Quad], dot: i64, px: i64, py: i64) -> bool {
        quads.iter().any(|q| {
            let inside = px >= q.x && px < q.x + q.w && py >= q.y && py < q.y + q.h;
            inside && (!q.checker || ((px - q.x).div_euclid(dot) + (py - q.y).div_euclid(dot)).rem_euclid(2) == 1)
        })
    }

    #[test]
    fn the_quads_draw_the_pattern_in_every_cell() {
        for shade in Shade::ALL {
            for dot in [1, 2, 3] {
                // Cells of odd and even sizes, at odd and even places.
                for (cx, cy, cw, ch) in [(0, 0, 8, 16), (9, 19, 9, 19), (17, 3, 10, 21), (5, 38, 7, 17)] {
                    let quads = quads(shade, cx, cy, cw, ch, dot);
                    for py in cy..cy + ch {
                        for px in cx..cx + cw {
                            assert_eq!(
                                painted(&quads, dot, px, py),
                                lit(shade, px.div_euclid(dot), py.div_euclid(dot)),
                                "{shade:?} dot {dot} cell ({cx},{cy},{cw},{ch}) at ({px},{py})"
                            );
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn the_shades_are_a_quarter_half_and_three_quarters() {
        for (shade, want) in [(Shade::Light, 0.25), (Shade::Medium, 0.5), (Shade::Dark, 0.75)] {
            let n = (0..16).flat_map(|y| (0..16).map(move |x| (x, y))).filter(|&(x, y)| lit(shade, x, y)).count();
            assert_eq!(n as f64 / 256.0, want, "{shade:?}");
        }
        // ░ is staggered: its lit rows aren't the same columns.
        assert_ne!(lit(Shade::Light, 1, 0), lit(Shade::Light, 1, 2));
    }

    #[test]
    fn a_tile_repeats_the_pattern() {
        for shade in Shade::ALL {
            let (w, h) = period(shade);
            for y in 0..12 {
                for x in 0..12 {
                    assert_eq!(lit(shade, x, y), lit(shade, x % w, y % h), "{shade:?} at ({x},{y})");
                }
            }
        }
        assert_eq!(tile_url(Shade::Medium), "data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg' width='2' height='2' shape-rendering='crispEdges'%3E%3Cpath d='M1 0h1v1h-1zM0 1h1v1h-1z'/%3E%3C/svg%3E");
        assert_eq!(dot_px(1.0), 1);
        assert_eq!(dot_px(1.25), 1);
        assert_eq!(dot_px(2.0), 2);
        assert_eq!(dot_px(0.5), 1);
    }
}
