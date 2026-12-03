//! Menu bar icons, drawn in code with signed distance functions so the repo
//! needs no image assets. Drawn at 2x for Retina (18pt → 36px).

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Glyph {
    /// Outline microphone (ready)
    Idle,
    /// Filled microphone (recording); drawn red
    Recording,
    /// Microphone with three dots below the capsule (transcribing / loading)
    Busy,
    /// Microphone with a slash (stopped / needs attention)
    Off,
}

pub const SIZE: u32 = 36;
pub const SCALE: f64 = 2.0;

fn seg(px: f32, py: f32, ax: f32, ay: f32, bx: f32, by: f32) -> f32 {
    let (pax, pay, bax, bay) = (px - ax, py - ay, bx - ax, by - ay);
    let h = ((pax * bax + pay * bay) / (bax * bax + bay * bay)).clamp(0.0, 1.0);
    ((pax - bax * h).powi(2) + (pay - bay * h).powi(2)).sqrt()
}

/// Signed distance (in points) to the glyph; negative = inside.
fn sdf(g: Glyph, x: f32, y: f32) -> f32 {
    const W: f32 = 0.75; // half stroke width
    // Capsule body: segment (9,5)–(9,8), radius 3.
    let cap = seg(x, y, 9.0, 5.0, 9.0, 8.0) - 3.0;
    let body = match g {
        Glyph::Recording => cap,
        _ => cap.abs() - W,
    };
    // Cradle: lower half of a circle of radius 5.5 centred at (9,8).
    let cradle = if y >= 8.0 {
        (((x - 9.0).powi(2) + (y - 8.0).powi(2)).sqrt() - 5.5).abs() - W
    } else {
        seg(x, y, 3.5, 8.0, 3.5, 7.0).min(seg(x, y, 14.5, 8.0, 14.5, 7.0)) - W
    };
    let stem = seg(x, y, 9.0, 13.5, 9.0, 16.0) - W;
    let base = seg(x, y, 6.0, 16.0, 12.0, 16.0) - W;
    let mut d = body.min(cradle).min(stem).min(base);
    match g {
        Glyph::Off => {
            // Cut a gap around the slash, then draw it.
            let slash = seg(x, y, 2.5, 2.5, 15.5, 15.5);
            d = d.max(-(slash - 1.6)).min(slash - W);
        }
        Glyph::Busy => {
            // Hollow capsule with three dots inside.
            for cx in [7.4, 9.0, 10.6] {
                d = d.min((((x - cx).powi(2) + (y - 6.5).powi(2)).sqrt()) - 0.65);
            }
        }
        _ => {}
    }
    d
}

/// RGBA pixels for a glyph. Template glyphs are black (macOS tints them).
pub fn render(g: Glyph) -> Vec<u8> {
    let color: [u8; 3] = if g == Glyph::Recording { [255, 59, 48] } else { [0, 0, 0] };
    let mut px = Vec::with_capacity((SIZE * SIZE * 4) as usize);
    let s = SCALE as f32;
    for j in 0..SIZE {
        for i in 0..SIZE {
            let (x, y) = ((i as f32 + 0.5) / s, (j as f32 + 0.5) / s);
            let alpha = (0.5 - sdf(g, x, y) * s).clamp(0.0, 1.0);
            px.extend_from_slice(&[color[0], color[1], color[2], (alpha * 255.0) as u8]);
        }
    }
    px
}

/// Template images adapt to light/dark menu bars; the red recording icon doesn't.
pub fn is_template(g: Glyph) -> bool {
    g != Glyph::Recording
}
