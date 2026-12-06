//! Dependency-free renderer for the application icon (a terminal prompt `>_`).
//!
//! Shared by the app (`src/icon.rs`, window icon) and `build.rs` (embedded
//! Windows `.ico`), so it must only use `std`.

fn dist_to_segment(p: (f32, f32), a: (f32, f32), b: (f32, f32)) -> f32 {
    let (px, py) = p;
    let (ax, ay) = a;
    let (bx, by) = b;
    let (dx, dy) = (bx - ax, by - ay);
    let len2 = dx * dx + dy * dy;
    let t = if len2 == 0.0 {
        0.0
    } else {
        (((px - ax) * dx + (py - ay) * dy) / len2).clamp(0.0, 1.0)
    };
    let (cx, cy) = (ax + t * dx, ay + t * dy);
    ((px - cx).powi(2) + (py - cy).powi(2)).sqrt()
}

fn blend(dst: &mut [u8], src: [u8; 3], alpha: f32) {
    let a = alpha.clamp(0.0, 1.0);
    for i in 0..3 {
        dst[i] = (dst[i] as f32 * (1.0 - a) + src[i] as f32 * a).round() as u8;
    }
    dst[3] =
        ((dst[3] as f32 / 255.0) + a * (1.0 - dst[3] as f32 / 255.0)).mul_add(255.0, 0.0) as u8;
}

/// Renders the icon as `size * size` RGBA pixels (row-major, top-down).
pub fn render(size: u32) -> Vec<u8> {
    let s = size as f32;
    let mut px = vec![0u8; (size * size * 4) as usize];
    let radius = s * 0.18;
    let margin = s * 0.04;
    for y in 0..size {
        for x in 0..size {
            let fx = x as f32 + 0.5;
            let fy = y as f32 + 0.5;
            // Rounded-rectangle signed distance.
            let half = s / 2.0 - margin;
            let qx = (fx - s / 2.0).abs() - (half - radius);
            let qy = (fy - s / 2.0).abs() - (half - radius);
            let outside = (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt();
            let sd = outside + qx.max(qy).min(0.0) - radius;
            let coverage = (0.5 - sd).clamp(0.0, 1.0);
            if coverage <= 0.0 {
                continue;
            }
            let i = ((y * size + x) * 4) as usize;
            let t = fy / s;
            let top = [30.0, 58.0, 95.0];
            let bottom = [10.0, 22.0, 40.0];
            let c = [
                (top[0] * (1.0 - t) + bottom[0] * t) as u8,
                (top[1] * (1.0 - t) + bottom[1] * t) as u8,
                (top[2] * (1.0 - t) + bottom[2] * t) as u8,
            ];
            px[i..i + 3].copy_from_slice(&c);
            px[i + 3] = (coverage * 255.0) as u8;
            // Border.
            let border = (1.0 - (sd + s * 0.03).abs() / (s * 0.025)).clamp(0.0, 1.0);
            if border > 0.0 {
                blend(&mut px[i..i + 4], [0, 122, 204], border * coverage);
            }
        }
    }
    let stroke = s * 0.075;
    let green = [78, 201, 120];
    let white = [235, 235, 235];
    let chevron = [
        ((s * 0.24, s * 0.30), (s * 0.46, s * 0.48)),
        ((s * 0.46, s * 0.48), (s * 0.24, s * 0.66)),
    ];
    let underscore = ((s * 0.52, s * 0.68), (s * 0.76, s * 0.68));
    for y in 0..size {
        for x in 0..size {
            let p = (x as f32 + 0.5, y as f32 + 0.5);
            let i = ((y * size + x) * 4) as usize;
            if px[i + 3] == 0 {
                continue;
            }
            let d = chevron
                .iter()
                .map(|(a, b)| dist_to_segment(p, *a, *b))
                .fold(f32::MAX, f32::min);
            let a = (stroke / 2.0 + 0.5 - d).clamp(0.0, 1.0);
            if a > 0.0 {
                blend(&mut px[i..i + 4], green, a);
            }
            let d = dist_to_segment(p, underscore.0, underscore.1);
            let a = (stroke / 2.0 + 0.5 - d).clamp(0.0, 1.0);
            if a > 0.0 {
                blend(&mut px[i..i + 4], white, a);
            }
        }
    }
    px
}
