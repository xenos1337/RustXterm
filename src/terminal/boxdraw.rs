//! Pixel-exact drawing of box-drawing, block and powerline characters so that
//! lines connect seamlessly between cells regardless of the font.

use egui::{pos2, Color32, Mesh, Pos2, Rect, Shape, Stroke};

const NONE: u8 = 0;
const LIGHT: u8 = 1;
const HEAVY: u8 = 2;
const DOUBLE: u8 = 3;

/// Arm weights in order (up, right, down, left).
fn box_arms(c: char) -> Option<[u8; 4]> {
    const L: u8 = LIGHT;
    const H: u8 = HEAVY;
    const D: u8 = DOUBLE;
    const N: u8 = NONE;
    let arms = match c {
        '─' | '┄' | '┈' | '╌' => [N, L, N, L],
        '━' | '┅' | '┉' | '╍' => [N, H, N, H],
        '│' | '┆' | '┊' | '╎' => [L, N, L, N],
        '┃' | '┇' | '┋' | '╏' => [H, N, H, N],
        '┌' | '╭' => [N, L, L, N],
        '┍' => [N, H, L, N],
        '┎' => [N, L, H, N],
        '┏' => [N, H, H, N],
        '┐' | '╮' => [N, N, L, L],
        '┑' => [N, N, L, H],
        '┒' => [N, N, H, L],
        '┓' => [N, N, H, H],
        '└' | '╰' => [L, L, N, N],
        '┕' => [L, H, N, N],
        '┖' => [H, L, N, N],
        '┗' => [H, H, N, N],
        '┘' | '╯' => [L, N, N, L],
        '┙' => [L, N, N, H],
        '┚' => [H, N, N, L],
        '┛' => [H, N, N, H],
        '├' => [L, L, L, N],
        '┝' => [L, H, L, N],
        '┞' => [H, L, L, N],
        '┟' => [L, L, H, N],
        '┠' => [H, L, H, N],
        '┡' => [H, H, L, N],
        '┢' => [L, H, H, N],
        '┣' => [H, H, H, N],
        '┤' => [L, N, L, L],
        '┥' => [L, N, L, H],
        '┦' => [H, N, L, L],
        '┧' => [L, N, H, L],
        '┨' => [H, N, H, L],
        '┩' => [H, N, L, H],
        '┪' => [L, N, H, H],
        '┫' => [H, N, H, H],
        '┬' => [N, L, L, L],
        '┭' => [N, L, L, H],
        '┮' => [N, H, L, L],
        '┯' => [N, H, L, H],
        '┰' => [N, L, H, L],
        '┱' => [N, L, H, H],
        '┲' => [N, H, H, L],
        '┳' => [N, H, H, H],
        '┴' => [L, L, N, L],
        '┵' => [L, L, N, H],
        '┶' => [L, H, N, L],
        '┷' => [L, H, N, H],
        '┸' => [H, L, N, L],
        '┹' => [H, L, N, H],
        '┺' => [H, H, N, L],
        '┻' => [H, H, N, H],
        '┼' => [L, L, L, L],
        '┽' => [L, L, L, H],
        '┾' => [L, H, L, L],
        '┿' => [L, H, L, H],
        '╀' => [H, L, L, L],
        '╁' => [L, L, H, L],
        '╂' => [H, L, H, L],
        '╃' => [H, L, L, H],
        '╄' => [H, H, L, L],
        '╅' => [L, L, H, H],
        '╆' => [L, H, H, L],
        '╇' => [H, H, L, H],
        '╈' => [L, H, H, H],
        '╉' => [H, L, H, H],
        '╊' => [H, H, H, L],
        '╋' => [H, H, H, H],
        '═' => [N, D, N, D],
        '║' => [D, N, D, N],
        '╒' => [N, D, L, N],
        '╓' => [N, L, D, N],
        '╔' => [N, D, D, N],
        '╕' => [N, N, L, D],
        '╖' => [N, N, D, L],
        '╗' => [N, N, D, D],
        '╘' => [L, D, N, N],
        '╙' => [D, L, N, N],
        '╚' => [D, D, N, N],
        '╛' => [L, N, N, D],
        '╜' => [D, N, N, L],
        '╝' => [D, N, N, D],
        '╞' => [L, D, L, N],
        '╟' => [D, L, D, N],
        '╠' => [D, D, D, N],
        '╡' => [L, N, L, D],
        '╢' => [D, N, D, L],
        '╣' => [D, N, D, D],
        '╤' => [N, D, L, D],
        '╥' => [N, L, D, L],
        '╦' => [N, D, D, D],
        '╧' => [L, D, N, D],
        '╨' => [D, L, N, L],
        '╩' => [D, D, N, D],
        '╪' => [L, D, L, D],
        '╫' => [D, L, D, L],
        '╬' => [D, D, D, D],
        '╴' => [N, N, N, L],
        '╵' => [L, N, N, N],
        '╶' => [N, L, N, N],
        '╷' => [N, N, L, N],
        '╸' => [N, N, N, H],
        '╹' => [H, N, N, N],
        '╺' => [N, H, N, N],
        '╻' => [N, N, H, N],
        '╼' => [N, H, N, L],
        '╽' => [L, N, H, N],
        '╾' => [N, L, N, H],
        '╿' => [H, N, L, N],
        _ => return None,
    };
    Some(arms)
}

pub fn is_special(c: char) -> bool {
    matches!(c as u32, 0x2500..=0x259F | 0xE0B0..=0xE0B3)
}

/// Keep the points inline until submission. An egui polygon owns its
/// point vector, so caching the polygon itself would allocate on each clone.
#[derive(Clone, Copy)]
pub enum Powerline {
    Triangle([Pos2; 3], Color32),
    Edge([Pos2; 2], Stroke),
}

impl Powerline {
    pub fn shape(self) -> Shape {
        match self {
            Self::Triangle(points, color) => Shape::convex_polygon(points.to_vec(), color, Stroke::NONE),
            Self::Edge(points, stroke) => Shape::line_segment(points, stroke),
        }
    }
}

/// Draw `c` into the cell `rect`. Axis-aligned parts are appended to `mesh` as
/// pixel-snapped, non-anti-aliased quads (so thin lines stay solid); the
/// diagonal Powerline glyphs emit separate shapes in draw order. Returns
/// false if the character is not handled.
pub fn draw(emit: impl FnMut(Powerline), mesh: &mut Mesh, c: char, rect: Rect, color: Color32, ppp: f32) -> bool {
    let px = PxCell::new(rect, ppp);
    if let Some(arms) = box_arms(c) {
        draw_lines(&px, mesh, arms, color);
        return true;
    }
    draw_block(emit, mesh, &px, c, rect, color)
}

/// A cell in physical pixels (edges rounded to whole pixels).
struct PxCell {
    ppp: f32,
    x0: f32,
    y0: f32,
    x1: f32,
    y1: f32,
}

impl PxCell {
    fn new(rect: Rect, ppp: f32) -> Self {
        let ppp = ppp.max(0.01);
        PxCell {
            ppp,
            x0: (rect.left() * ppp).round(),
            y0: (rect.top() * ppp).round(),
            x1: (rect.right() * ppp).round(),
            y1: (rect.bottom() * ppp).round(),
        }
    }

    /// Append a rectangle given in physical pixels. Edges are snapped to whole
    /// pixels and clamped to the cell; a sliver thinner than a pixel becomes one pixel.
    fn fill(&self, mesh: &mut Mesh, x0: f32, y0: f32, x1: f32, y1: f32, color: Color32) {
        let snap = |v: f32| (v + 0.5).floor();
        let span = |a: f32, b: f32, lo: f32, hi: f32| -> Option<(f32, f32)> {
            if hi <= lo || a == b || a.max(b) <= lo || a.min(b) >= hi {
                return None;
            }
            let mut start = snap(a.min(b)).clamp(lo, hi);
            let mut end = snap(a.max(b)).clamp(lo, hi);
            if end <= start {
                if end >= hi {
                    start = hi - 1.0;
                } else {
                    end = start + 1.0;
                }
            }
            Some((start, end))
        };
        let (Some((ax, bx)), Some((ay, by))) = (span(x0, x1, self.x0, self.x1), span(y0, y1, self.y0, self.y1)) else {
            return;
        };
        let p = self.ppp;
        mesh.add_colored_rect(Rect::from_min_max(pos2(ax / p, ay / p), pos2(bx / p, by / p)), color);
    }
}

fn draw_lines(px: &PxCell, mesh: &mut Mesh, arms: [u8; 4], color: Color32) {
    // All geometry is in physical pixels; every value is a multiple of 0.5 so
    // snapping in `fill` is exact and symmetric.
    let light = ((px.y1 - px.y0) / 17.0).round().max(1.0);
    let heavy = (light * 2.0).max(light + 1.0);
    let gap = light; // spacing between the two strokes of a double line
    let d = (gap + light) / 2.0 + light / 2.0; // offset of each double stroke from the center line
    // Centers chosen so that a light line has whole-pixel edges.
    let center = |a: f32, b: f32| ((a + b) / 2.0 - light / 2.0).floor() + light / 2.0;
    let cx = center(px.x0, px.x1);
    let cy = center(px.y0, px.y1);
    let [up, right, down, left] = arms;

    let thickness = |w: u8| match w {
        HEAVY => heavy,
        _ => light,
    };
    let any_double = |a: u8, b: u8| a == DOUBLE || b == DOUBLE;
    let mut fill = |x0: f32, y0: f32, x1: f32, y1: f32| px.fill(mesh, x0, y0, x1, y1, color);
    // Where a double stroke starts, relative to the center, along its arm.
    let double_start = |perp: u8, opposite: u8| {
        let start = if perp == DOUBLE {
            d
        } else if opposite == DOUBLE {
            -d
        } else {
            0.0
        };
        // Extend by half a stroke so the stroke closes the corner it forms.
        start - light / 2.0
    };

    // Horizontal arms.
    for (w, dir) in [(right, 1.0f32), (left, -1.0f32)] {
        if w == NONE {
            continue;
        }
        let edge = if dir > 0.0 { px.x1 } else { px.x0 };
        if w == DOUBLE {
            for (side_y, perp, opposite) in [(cy - d, up, down), (cy + d, down, up)] {
                let x0 = cx + dir * double_start(perp, opposite);
                fill(x0, side_y - light / 2.0, edge, side_y + light / 2.0);
            }
        } else {
            let t = thickness(w);
            let ext = if any_double(up, down) {
                d + light / 2.0
            } else {
                thickness(up.max(down)).max(if up == NONE && down == NONE { 0.0 } else { light }) / 2.0
            };
            let x0 = cx - dir * ext;
            fill(x0, cy - t / 2.0, edge, cy + t / 2.0);
        }
    }

    // Vertical arms.
    for (w, dir) in [(down, 1.0f32), (up, -1.0f32)] {
        if w == NONE {
            continue;
        }
        let edge = if dir > 0.0 { px.y1 } else { px.y0 };
        if w == DOUBLE {
            for (side_x, perp, opposite) in [(cx - d, left, right), (cx + d, right, left)] {
                let y0 = cy + dir * double_start(perp, opposite);
                fill(side_x - light / 2.0, y0, side_x + light / 2.0, edge);
            }
        } else {
            let t = thickness(w);
            let ext = if any_double(left, right) {
                d + light / 2.0
            } else {
                thickness(left.max(right)).max(if left == NONE && right == NONE { 0.0 } else { light }) / 2.0
            };
            let y0 = cy - dir * ext;
            fill(cx - t / 2.0, y0, cx + t / 2.0, edge);
        }
    }
}

fn draw_block(emit: impl FnMut(Powerline), mesh: &mut Mesh, px: &PxCell, c: char, rect: Rect, color: Color32) -> bool {
    let (x0, y0, x1, y1) = (px.x0, px.y0, px.x1, px.y1);
    let w = x1 - x0;
    let h = y1 - y0;
    let (mx, my) = (x0 + w / 2.0, y0 + h / 2.0);
    let mut fill = |ax: f32, ay: f32, bx: f32, by: f32, col: Color32| px.fill(mesh, ax, ay, bx, by, col);
    let eighths = |base: u32| (c as u32 - base) as f32 / 8.0;
    match c {
        '▀' => fill(x0, y0, x1, my, color),
        // '▁' ..= '▇': lower one eighth .. seven eighths.
        '▁'..='▇' => fill(x0, y1 - h * eighths(0x2580), x1, y1, color),
        '█' => fill(x0, y0, x1, y1, color),
        // '▉' ..= '▏': left seven eighths .. one eighth.
        '▉'..='▏' => fill(x0, y0, x0 + w * (1.0 - eighths(0x2588)), y1, color),
        '▐' => fill(mx, y0, x1, y1, color),
        '░' => fill(x0, y0, x1, y1, color.gamma_multiply(0.25)),
        '▒' => fill(x0, y0, x1, y1, color.gamma_multiply(0.5)),
        '▓' => fill(x0, y0, x1, y1, color.gamma_multiply(0.75)),
        '▔' => fill(x0, y0, x1, y0 + h / 8.0, color),
        '▕' => fill(x1 - w / 8.0, y0, x1, y1, color),
        '▖' => fill(x0, my, mx, y1, color),
        '▗' => fill(mx, my, x1, y1, color),
        '▘' => fill(x0, y0, mx, my, color),
        '▝' => fill(mx, y0, x1, my, color),
        _ => return draw_powerline(emit, c, rect, color),
    }
    true
}

fn draw_powerline(mut emit: impl FnMut(Powerline), c: char, rect: Rect, color: Color32) -> bool {
    let (base, tip) = match c {
        '\u{E0B0}' | '\u{E0B1}' => (rect.left(), rect.right()),
        '\u{E0B2}' | '\u{E0B3}' => (rect.right(), rect.left()),
        _ => return false,
    };
    let top = pos2(base, rect.top());
    let mid = pos2(tip, (rect.top() + rect.bottom()) / 2.0);
    let bottom = pos2(base, rect.bottom());
    if matches!(c, '\u{E0B0}' | '\u{E0B2}') {
        emit(Powerline::Triangle([top, mid, bottom], color));
    } else {
        let stroke = Stroke::new(1.0, color);
        emit(Powerline::Edge([top, mid], stroke));
        emit(Powerline::Edge([mid, bottom], stroke));
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn every_box_drawing_line_char_is_mapped() {
        // U+2500..U+2570 are all line characters (except the diagonals 2571..2573).
        for cp in 0x2500u32..=0x257F {
            let c = char::from_u32(cp).unwrap();
            let diagonal = (0x2571..=0x2573).contains(&cp);
            assert_eq!(box_arms(c).is_some(), !diagonal, "U+{cp:04X} {c}");
        }
    }

    #[test]
    fn arms_are_consistent() {
        assert_eq!(box_arms('┼'), Some([1, 1, 1, 1]));
        assert_eq!(box_arms('╔'), Some([0, 3, 3, 0]));
        assert_eq!(box_arms('┗'), Some([2, 2, 0, 0]));
        assert!(is_special('█'));
        assert!(!is_special('a'));
    }

    const W: i32 = 20;
    const H: i32 = 40;

    /// Pixels covered by a glyph in a W x H cell at 1 pixel per point.
    fn raster(c: char) -> HashSet<(i32, i32)> {
        let px = PxCell::new(Rect::from_min_size(pos2(0.0, 0.0), egui::vec2(W as f32, H as f32)), 1.0);
        let mut mesh = Mesh::default();
        if let Some(arms) = box_arms(c) {
            draw_lines(&px, &mut mesh, arms, Color32::WHITE);
        } else {
            let mut fill = |x0, y0, x1, y1| px.fill(&mut mesh, x0, y0, x1, y1, Color32::WHITE);
            match c {
                '▄' => fill(0.0, H as f32 / 2.0, W as f32, H as f32),
                _ => unreachable!(),
            }
        }
        let mut set = HashSet::new();
        for quad in mesh.vertices.as_chunks::<4>().0 {
            let r = Rect::from_two_pos(quad[0].pos, quad[3].pos);
            for v in &quad[1..] {
                assert!(r.contains(v.pos), "quad is axis aligned");
            }
            assert_eq!(r.min.x.fract(), 0.0, "{c}: snapped to pixels");
            assert_eq!(r.max.y.fract(), 0.0, "{c}: snapped to pixels");
            for y in r.min.y as i32..r.max.y as i32 {
                for x in r.min.x as i32..r.max.x as i32 {
                    set.insert((x, y));
                }
            }
        }
        set
    }

    /// Covered runs along a row (or column) as (start, end) pairs.
    fn runs(set: &HashSet<(i32, i32)>, row: Option<i32>, col: Option<i32>) -> Vec<(i32, i32)> {
        let n = if row.is_some() { W } else { H };
        let mut out: Vec<(i32, i32)> = Vec::new();
        for i in 0..n {
            let p = match (row, col) {
                (Some(y), _) => (i, y),
                (_, Some(x)) => (x, i),
                _ => unreachable!(),
            };
            if set.contains(&p) {
                match out.last_mut() {
                    Some(last) if last.1 == i => last.1 = i + 1,
                    _ => out.push((i, i + 1)),
                }
            }
        }
        out
    }

    #[test]
    fn double_line_corners_are_closed() {
        // Each corner glyph, and how to mirror it into the orientation of '╔'.
        for (c, flip_x, flip_y) in [('╔', false, false), ('╗', true, false), ('╚', false, true), ('╝', true, true)] {
            let set: HashSet<(i32, i32)> = raster(c)
                .into_iter()
                .map(|(x, y)| (if flip_x { W - 1 - x } else { x }, if flip_y { H - 1 - y } else { y }))
                .collect();
            // Two strokes leave through the right edge and two through the bottom edge.
            let right = runs(&set, None, Some(W - 1));
            let bottom = runs(&set, Some(H - 1), None);
            assert_eq!(right.len(), 2, "{c}: {right:?}");
            assert_eq!(bottom.len(), 2, "{c}: {bottom:?}");
            // Outer corner: where the outer horizontal and vertical strokes meet.
            assert!(set.contains(&(bottom[0].0, right[0].0)), "{c}: notch in outer corner");
            // Inner corner.
            assert!(set.contains(&(bottom[1].0, right[1].0)), "{c}: notch in inner corner");
            // Nothing outside the L shapes.
            assert!(!set.contains(&(bottom[0].0 - 1, right[0].0 - 1)), "{c}");
        }
    }

    #[test]
    fn lines_are_whole_pixels_and_connect() {
        // A horizontal light line spans the full cell width at a constant thickness.
        let set = raster('─');
        let cols: Vec<_> = (0..W).map(|x| runs(&set, None, Some(x))).collect();
        assert!(cols.iter().all(|r| r.len() == 1 && r[0] == cols[0][0]), "{cols:?}");
        let set = raster('│');
        let rows: Vec<_> = (0..H).map(|y| runs(&set, Some(y), None)).collect();
        assert!(rows.iter().all(|r| r.len() == 1 && r[0] == rows[0][0]), "{rows:?}");
        // The vertical line of '┼' lines up with the one of '│'.
        let cross = raster('┼');
        assert_eq!(runs(&cross, Some(0), None), rows[0]);
        // Block elements fill whole pixel rows.
        let lower = raster('▄');
        assert_eq!(lower.len() as i32, W * H / 2);
    }
}
