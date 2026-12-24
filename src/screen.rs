//! Last steps before the display: colors of the original screen, and filters.
use crate::{flow::{enlarge, parallel}, ppu::H};
use std::borrow::Cow;

/// Filters: name in the settings file, label.
pub const FILTERS: [(&str, &str); 4] = [("NONE", "aucun"), ("ROUND", "contours lissés"), ("GRID", "grille LCD"), ("BLUR", "flou GBA")];
pub const ROUND: usize = 1;
pub const GRID: usize = 2;
pub const BLUR: usize = 3;
/// Half of the width that the blur mixes, in GBA pixels: also in show.frag.
const SPREAD: f32 = 0.4;
/// Points per GBA pixel that suit the size of a pixel in the window, within what a processor can draw.
pub(crate) fn fineness(zoom: f32, filter: usize) -> usize { (zoom.ceil() as usize).clamp(1, if filter == ROUND { 4 } else { 5 }) }

/// ARGB color of each GBA color.
pub(crate) fn colors(gba: bool) -> Vec<u32> {
    (0..0x8000u32).map(|c| {
        let v = [c & 31, c >> 5 & 31, c >> 10 & 31];
        let [r, g, b] = if gba {
            // The colors of the GBA screen ran into each other (measures by Pokefan531), and it was a bit darker
            let [r, g, b] = v.map(|v| (v as f32 / 31.0).powf(2.5));
            [0.82 * r + 0.24 * g - 0.06 * b, 0.125 * r + 0.665 * g + 0.21 * b, 0.195 * r + 0.075 * g + 0.73 * b]
                .map(|v| ((v * 0.94).clamp(0.0, 1.0).powf(1.0 / 2.2) * 255.0) as u32)
        } else { v.map(|v| v << 3 | v >> 2) };
        0xFF << 24 | r << 16 | g << 8 | b
    }).collect()
}

/// Rounds the corners of the pixels: each point takes the color most seen around it. It needs no alignment with
/// the GBA pixels, so it also works on pictures that move by a fraction of a pixel.
fn round(fb: &[u16], row: usize, scale: usize) -> Vec<u16> {
    let r = (scale as f32 * 0.62).round() as i32;
    let d = (r * 5 / 7).max(1);
    let near = [(0, 0), (r, 0), (-r, 0), (0, r), (0, -r), (d, d), (d, -d), (-d, d), (-d, -d), (d / 2 + 1, 0), (-d / 2 - 1, 0), (0, d / 2 + 1), (0, -d / 2 - 1)];
    let rows = fb.len() / row;
    let mut out = fb.to_vec();
    parallel(&mut out, row, |y, line| {
        let border = r as usize;
        if y < border || y + border >= rows { return }
        // One slice for each neighbor: no more checks inside the loop
        let n = row - 2 * border;
        let at = near.map(|(dx, dy)| &fb[((y as i32 + dy) * row as i32 + dx + r) as usize..][..n]);
        for (i, o) in line[border..row - border].iter_mut().enumerate() {
            let v = at[0][i];
            if at[1..9].iter().fold(0, |d, a| d | a[i] ^ v) == 0 { continue }
            let c = at.map(|a| a[i]);
            let votes = |v: u16| c.iter().filter(|c| **c == v).count();
            let mut best = (votes(c[0]), c[0]);
            for &v in &c[1..9] { if v != best.1 { let n = votes(v); if n > best.0 { best = (n, v) } } }
            *o = best.1;
        }
    });
    out
}

/// What is left of the old picture after `time` seconds. The original screen is slow: about half after a frame of the
/// game. Games use it to show things that blink as if they were transparent.
pub(crate) fn kept(time: f32) -> f32 { 0.5f32.powf(time * 60.0) }

/// Mixes the picture with what the screen still shows, kept in `old` with 10 bits per color so that it does fade out.
/// The card does it in show.frag.
pub(crate) fn trail(fb: &mut [u32], row: usize, old: &mut Vec<u32>, keep: f32) {
    let fine = |c: u32| [c >> 16 & 255, c >> 8 & 255, c & 255].map(|v| v << 2 | v >> 6);
    let pack = |c: [u32; 3]| c[0] << 20 | c[1] << 10 | c[2];
    if old.len() != fb.len() { *old = fb.iter().map(|c| pack(fine(*c))).collect(); return }
    let k = (keep * 256.0).round() as u32;
    parallel(old, row, |y, line| for (o, c) in line.iter_mut().zip(&fb[y * row..]) {
        let (a, b) = (fine(*c), [*o >> 20, *o >> 10 & 1023, *o & 1023]);
        *o = pack(std::array::from_fn(|i| (a[i] * (256 - k) + b[i] * k + if a[i] > b[i] { 255 } else { 0 }) >> 8));
    });
    parallel(fb, row, |y, line| for (o, c) in line.iter_mut().zip(&old[y * row..]) {
        *o = 0xFF << 24 | (c >> 22) << 16 | (c >> 12 & 255) << 8 | c >> 2 & 255;
    });
}

/// Lets each GBA pixel run into its neighbors, as on the original screen: average of the points around, one way then the other.
fn blur(fb: &mut Vec<u32>, row: usize, scale: usize) {
    let half = scale as f32 * SPREAD;
    let r = (half + 0.5).ceil() as usize - 1;
    // The points at the ends count in part; 256 in all
    let part = |i: usize| (half + 0.5 - i as f32).clamp(0.0, 1.0);
    let side: Vec<u32> = (1..=r).map(|i| (part(i) / (half * 2.0) * 256.0).round() as u32).collect();
    let middle = 256 - 2 * side.iter().sum::<u32>();
    let rows = fb.len() / row;
    // Red and blue together, then green: they do not meet in 32 bits
    let mix = |at: &dyn Fn(isize) -> u32| {
        let c = at(0);
        let (mut rb, mut g) = ((c & 0xFF00FF) * middle, (c >> 8 & 0xFF) * middle);
        for (i, w) in side.iter().enumerate() {
            for c in [at(i as isize + 1), at(-(i as isize) - 1)] { rb += (c & 0xFF00FF) * w; g += (c >> 8 & 0xFF) * w }
        }
        0xFF << 24 | rb >> 8 & 0xFF00FF | g & 0xFF00
    };
    let mut across = vec![0; fb.len()];
    parallel(&mut across, row, |y, line| {
        let from = &fb[y * row..][..row];
        for (x, o) in line.iter_mut().enumerate() { *o = mix(&|d| from[(x as isize + d).clamp(0, row as isize - 1) as usize]) }
    });
    parallel(fb, row, |y, line| {
        for (x, o) in line.iter_mut().enumerate() { *o = mix(&|d| across[(y as isize + d).clamp(0, rows as isize - 1) as usize * row + x]) }
    });
}

/// Final picture and its scale. `fb` is `width` x 160 GBA pixels, each `scale` points wide; `fine` is the scale
/// that suits the window.
pub(crate) fn finish(fb: &[u16], width: usize, scale: usize, fine: usize, filter: usize, colors: &[u32]) -> (Vec<u32>, usize) {
    let (mut fb, mut scale) = (Cow::Borrowed(fb), scale);
    if filter != 0 && scale == 1 && fine > 1 { fb = enlarge(&fb, width, fine).into(); scale = fine }
    if filter == ROUND && scale > 2 { fb = round(&fb, width * scale, scale).into() }
    let mut out = vec![0; fb.len()];
    let grid = filter == GRID && scale > 2;
    parallel(&mut out, width * scale, |y, line| {
        let dark = |c: u32| (c >> 1 & 0x7F7F7F) + (c >> 2 & 0x3F3F3F) | 0xFF << 24; // three quarters
        for (x, (o, c)) in line.iter_mut().zip(&fb[y * width * scale..]).enumerate() {
            let c = colors[(c & 0x7FFF) as usize];
            *o = if grid && (x % scale == scale - 1 || y % scale == scale - 1) { dark(c) } else { c };
        }
    });
    if filter == BLUR && scale > 1 { blur(&mut out, width * scale, scale) }
    debug_assert_eq!(out.len(), width * H * scale * scale);
    (out, scale)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn old_pictures_fade_out() {
        let mut old = Vec::new();
        let mut show = |c: u32| { let mut fb = vec![c; 8]; trail(&mut fb, 4, &mut old, kept(1.0 / 60.0)); fb[5] };
        assert_eq!(show(0xFFFFFFFF), 0xFFFFFFFF);
        let half = show(0xFF000000) & 255;
        assert!((126..130).contains(&half), "{half}");
        for _ in 0..12 { show(0xFF000000); }
        assert_eq!(show(0xFF000000), 0xFF000000);
        for _ in 0..12 { show(0xFFFFFFFF); }
        assert_eq!(show(0xFFFFFFFF), 0xFFFFFFFF);
        assert!((kept(1.0 / 120.0).powi(2) - kept(1.0 / 60.0)).abs() < 1e-6); // the same at any speed of the display
    }
    #[test]
    fn filters_keep_flat_areas_and_size() {
        let mut fb = vec![0x7FFF; 240 * H];
        fb[100 * 240 + 100..100 * 240 + 120].fill(0);
        for filter in 0..FILTERS.len() {
            let (out, s) = finish(&fb, 240, 1, 5, filter, &colors(false));
            assert_eq!(out.len(), 240 * H * s * s);
            assert_eq!(out[2 * 240 * s + 2], 0xFFFFFFFF);
            let line = out[(100 * s + s / 2) * 240 * s + 110 * s + s / 2];
            assert!(line == 0xFF000000, "{filter}: {line:x}"); // thin lines survive
            let edge = out[100 * s * 240 * s + 110 * s + s / 2] & 255;
            assert!(if filter == BLUR { (40..200).contains(&edge) } else { edge == 0 }, "{filter}: {edge}");
        }
        let gba = colors(true);
        assert!(gba[0] == 0xFF000000 && gba[0x7FFF] > 0xFFE00000 && gba[31] >> 16 & 255 > gba[31] & 255);
    }
}
