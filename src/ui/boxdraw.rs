//! Box-drawing and block characters drawn as rectangles.

use crate::config::{Color, with_alpha};
use crate::draw::{Clip, DrawList};

/// Arms (up, right, down, left) for U+2500..U+254B: 0 none, 1 light, 2 heavy. 255 = not handled.
const BOX: [[u8; 4]; 76] = [
    [0, 1, 0, 1],
    [0, 2, 0, 2],
    [1, 0, 1, 0],
    [2, 0, 2, 0],
    [255; 4],
    [255; 4],
    [255; 4],
    [255; 4],
    [255; 4],
    [255; 4],
    [255; 4],
    [255; 4],
    [0, 1, 1, 0],
    [0, 2, 1, 0],
    [0, 1, 2, 0],
    [0, 2, 2, 0],
    [0, 0, 1, 1],
    [0, 0, 1, 2],
    [0, 0, 2, 1],
    [0, 0, 2, 2],
    [1, 1, 0, 0],
    [1, 2, 0, 0],
    [2, 1, 0, 0],
    [2, 2, 0, 0],
    [1, 0, 0, 1],
    [1, 0, 0, 2],
    [2, 0, 0, 1],
    [2, 0, 0, 2],
    [1, 1, 1, 0],
    [1, 2, 1, 0],
    [2, 1, 1, 0],
    [1, 1, 2, 0],
    [2, 1, 2, 0],
    [2, 2, 1, 0],
    [1, 2, 2, 0],
    [2, 2, 2, 0],
    [1, 0, 1, 1],
    [1, 0, 1, 2],
    [2, 0, 1, 1],
    [1, 0, 2, 1],
    [2, 0, 2, 1],
    [2, 0, 1, 2],
    [1, 0, 2, 2],
    [2, 0, 2, 2],
    [0, 1, 1, 1],
    [0, 1, 1, 2],
    [0, 2, 1, 1],
    [0, 2, 1, 2],
    [0, 1, 2, 1],
    [0, 1, 2, 2],
    [0, 2, 2, 1],
    [0, 2, 2, 2],
    [1, 1, 0, 1],
    [1, 1, 0, 2],
    [1, 2, 0, 1],
    [1, 2, 0, 2],
    [2, 1, 0, 1],
    [2, 1, 0, 2],
    [2, 2, 0, 1],
    [2, 2, 0, 2],
    [1, 1, 1, 1],
    [1, 1, 1, 2],
    [1, 2, 1, 1],
    [1, 2, 1, 2],
    [2, 1, 1, 1],
    [1, 1, 2, 1],
    [2, 1, 2, 1],
    [2, 1, 1, 2],
    [2, 2, 1, 1],
    [1, 1, 2, 2],
    [1, 2, 2, 1],
    [2, 2, 1, 2],
    [1, 2, 2, 2],
    [2, 1, 2, 2],
    [2, 2, 2, 1],
    [2, 2, 2, 2],
];

/// Arms for U+2574..U+257F.
const BOX_HALF: [[u8; 4]; 12] = [
    [0, 0, 0, 1],
    [1, 0, 0, 0],
    [0, 1, 0, 0],
    [0, 0, 1, 0],
    [0, 0, 0, 2],
    [2, 0, 0, 0],
    [0, 2, 0, 0],
    [0, 0, 2, 0],
    [0, 2, 0, 1],
    [1, 0, 2, 0],
    [0, 1, 0, 2],
    [2, 0, 1, 0],
];

/// Draw box-drawing and block characters as pixel-exact rectangles so they always connect.
#[allow(clippy::too_many_arguments)]
pub(super) fn builtin_glyph(list: &mut DrawList, c: char, x: f32, y: f32, cw: f32, ch: f32, color: Color, clip: Clip) -> bool {
    let cp = c as u32;
    let arms = match cp {
        0x2500..=0x254b => BOX[(cp - 0x2500) as usize],
        0x2574..=0x257f => BOX_HALF[(cp - 0x2574) as usize],
        0x2580..=0x259f => return block_element(list, cp, x, y, cw, ch, color, clip),
        _ => return false,
    };
    if arms[0] == 255 {
        return false;
    }
    let light = (ch / 16.0).round().max(1.0);
    let thickness = |w: u8| match w {
        1 => light,
        2 => (light * 2.0 + 1.0).round(),
        _ => 0.0,
    };
    let tmax = arms.iter().map(|&w| thickness(w)).fold(0.0, f32::max);
    let cx = (x + cw / 2.0).floor();
    let cy = (y + ch / 2.0).floor();
    let half_lo = (tmax / 2.0).floor();
    let half_hi = tmax - half_lo;
    let [up, right, down, left] = arms.map(thickness);
    if up > 0.0 {
        let t0 = (up / 2.0).floor();
        list.rect_clipped(cx - t0, y, up, cy + half_hi - y, color, 0.0, clip);
    }
    if down > 0.0 {
        let t0 = (down / 2.0).floor();
        list.rect_clipped(cx - t0, cy - half_lo, down, y + ch - (cy - half_lo), color, 0.0, clip);
    }
    if left > 0.0 {
        let t0 = (left / 2.0).floor();
        list.rect_clipped(x, cy - t0, cx + half_hi - x, left, color, 0.0, clip);
    }
    if right > 0.0 {
        let t0 = (right / 2.0).floor();
        list.rect_clipped(cx - half_lo, cy - t0, x + cw - (cx - half_lo), right, color, 0.0, clip);
    }
    true
}

#[allow(clippy::too_many_arguments)]
fn block_element(list: &mut DrawList, cp: u32, x: f32, y: f32, cw: f32, ch: f32, color: Color, clip: Clip) -> bool {
    let mut r = |fx0: f32, fy0: f32, fx1: f32, fy1: f32, alpha: f32| {
        let x0 = (x + cw * fx0).round();
        let x1 = (x + cw * fx1).round();
        let y0 = (y + ch * fy0).round();
        let y1 = (y + ch * fy1).round();
        list.rect_clipped(x0, y0, x1 - x0, y1 - y0, with_alpha(color, color[3] * alpha), 0.0, clip);
    };
    match cp {
        0x2580 => r(0.0, 0.0, 1.0, 0.5, 1.0),
        0x2581..=0x2588 => {
            let f = (cp - 0x2580) as f32 / 8.0;
            r(0.0, 1.0 - f, 1.0, 1.0, 1.0)
        },
        0x2589..=0x258f => {
            let f = (0x2590 - cp) as f32 / 8.0;
            r(0.0, 0.0, f, 1.0, 1.0)
        },
        0x2590 => r(0.5, 0.0, 1.0, 1.0, 1.0),
        0x2591 => r(0.0, 0.0, 1.0, 1.0, 0.25),
        0x2592 => r(0.0, 0.0, 1.0, 1.0, 0.5),
        0x2593 => r(0.0, 0.0, 1.0, 1.0, 0.75),
        0x2594 => r(0.0, 0.0, 1.0, 0.125, 1.0),
        0x2595 => r(0.875, 0.0, 1.0, 1.0, 1.0),
        0x2596..=0x259f => {
            // Quadrants: upper-left, upper-right, lower-left, lower-right.
            let q: [bool; 4] = match cp {
                0x2596 => [false, false, true, false],
                0x2597 => [false, false, false, true],
                0x2598 => [true, false, false, false],
                0x2599 => [true, false, true, true],
                0x259a => [true, false, false, true],
                0x259b => [true, true, true, false],
                0x259c => [true, true, false, true],
                0x259d => [false, true, false, false],
                0x259e => [false, true, true, false],
                _ => [false, true, true, true],
            };
            if q[0] {
                r(0.0, 0.0, 0.5, 0.5, 1.0);
            }
            if q[1] {
                r(0.5, 0.0, 1.0, 0.5, 1.0);
            }
            if q[2] {
                r(0.0, 0.5, 0.5, 1.0, 1.0);
            }
            if q[3] {
                r(0.5, 0.5, 1.0, 1.0, 1.0);
            }
        },
        _ => return false,
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn box_table_has_expected_entries() {
        assert_eq!(BOX[(0x253c - 0x2500) as usize], [1, 1, 1, 1]);
        assert_eq!(BOX[(0x254b - 0x2500) as usize], [2, 2, 2, 2]);
        assert_eq!(BOX[(0x2518 - 0x2500) as usize], [1, 0, 0, 1]);
    }
}
