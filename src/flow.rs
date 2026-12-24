//! Frame generation: finds how each part of a picture moved until the next one, then draws the moments between
//! them. For games that draw the whole screen again (3D, videos), where no sprite or scrolling can be followed.
use crate::ppu::H;
use std::sync::Arc;

const B: usize = 8; // a vector per block of 8x8 pixels, found from the 16x16 pixels around it
const REACH: i32 = 8; // half of the longest movement, in half-size pixels: 32 pixels between the two pictures
const PAD: usize = 32;
/// Mean difference (out of 124) between the matched parts above which the two pictures have nothing in common.
const CUT: u32 = 14;

/// Brightness of a picture, with its borders repeated all around so that searches never leave it.
struct Plane { px: Vec<u8>, stride: usize }
impl Plane {
    fn new(w: usize, h: usize, at: impl Fn(usize, usize) -> u8) -> Plane {
        let stride = w + PAD * 2;
        let px = (0..stride * (h + PAD * 2)).map(|i| {
            at((i % stride).saturating_sub(PAD).min(w - 1), (i / stride).saturating_sub(PAD).min(h - 1))
        }).collect();
        Plane { px, stride }
    }
    fn row(&self, x: i32, y: i32, n: usize) -> &[u8] {
        &self.px[(y + PAD as i32) as usize * self.stride + (x + PAD as i32) as usize..][..n]
    }
    fn at(&self, x: i32, y: i32) -> i32 { self.row(x, y, 1)[0] as i32 }
}

/// Difference between the `n` x `n` squares of `a` and `b` that meet at (x, y) halfway of the movement 2 * `v`.
fn difference(a: &Plane, b: &Plane, x: i32, y: i32, v: (i32, i32), n: usize) -> u32 {
    (0..n as i32).map(|k| {
        let (p, q) = (a.row(x - v.0, y - v.1 + k, n), b.row(x + v.0, y + v.1 + k, n));
        p.iter().zip(q).map(|(p, q)| p.abs_diff(*q) as u32).sum::<u32>()
    }).sum()
}

pub(crate) fn luma(c: u16) -> u8 { ((c & 31) + 2 * (c >> 5 & 31) + (c >> 10 & 31)) as u8 }

/// Movement between two pictures: half vectors, in pixels; `still`: what belongs to a score or a text.
pub(crate) struct Flow { half: Vec<(i32, i32)>, still: Vec<bool>, cols: usize, a: Plane, b: Plane, pub cut: bool }

/// Runs `f` on numbered parts of `out`, `rows` rows of `len` items each, on several processors.
pub(crate) fn parallel<T: Send>(out: &mut [T], len: usize, f: impl Fn(usize, &mut [T]) + Sync) {
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get().min(8));
    let rows = (out.len() / len).div_ceil(threads);
    std::thread::scope(|s| for (n, part) in out.chunks_mut(rows * len).enumerate() {
        let f = &f;
        s.spawn(move || for (i, row) in part.chunks_mut(len).enumerate() { f(n * rows + i, row) });
    });
}

impl Flow {
    /// The card does the same in shaders/search.comp.
    pub(crate) fn new(a: &[u16], b: &[u16], w: usize) -> Flow {
        let full = |fb: &[u16]| Plane::new(w, H, |x, y| luma(fb[y * w + x]));
        let small = |fb: &[u16]| Plane::new(w / 2, H / 2, |x, y| {
            let i = y * 2 * w + x * 2;
            ((luma(fb[i]) as u16 + luma(fb[i + 1]) as u16 + luma(fb[i + w]) as u16 + luma(fb[i + w + 1]) as u16) / 4) as u8
        });
        let (sa, sb, a, b) = (small(a), small(b), full(a), full(b));
        let cols = w.div_ceil(B);
        let mut found = vec![((0, 0), 0u32); cols * H.div_ceil(B)];
        parallel(&mut found, cols, |r, row| for (c, out) in row.iter_mut().enumerate() {
            let (x, y) = ((c * B) as i32 - 4, (r * B) as i32 - 4);
            // Short movements are preferred: plain areas match everywhere
            let best = |list: &mut dyn Iterator<Item = (i32, i32)>, cost: &dyn Fn((i32, i32)) -> u32| {
                list.map(|v| (cost(v) + (v.0.abs() + v.1.abs()) as u32 * 2, v)).min().unwrap()
            };
            let (_, v) = best(&mut (-REACH..=REACH).flat_map(|y| (-REACH..=REACH).map(move |x| (x, y))), &|v| difference(&sa, &sb, x / 2, y / 2, v, 8));
            let near = (-1..=1).flat_map(|dy| (-1..=1).map(move |dx| (v.0 * 2 + dx, v.1 * 2 + dy)));
            let (_, v) = best(&mut near.chain([(0, 0)]), &|v| difference(&a, &b, x, y, v, 16));
            // A wrong movement is much uglier than a missing one: it must be clearly better than none
            let (moved, still) = (difference(&a, &b, x, y, v, 16), difference(&a, &b, x, y, (0, 0), 16));
            *out = if moved < 10 * 256 && moved * 3 < still * 2 { (v, moved) } else { ((0, 0), still) };
        });
        let cut = found.iter().map(|f| f.1 as u64).sum::<u64>() / (found.len() * 256) as u64 > CUT as u64;
        // Vectors unlike all their neighbors are mistakes: take the one closest to the others
        let rows = found.len() / cols;
        let half = (0..found.len()).map(|i| {
            let (c, r) = (i % cols, i / cols);
            let near = || (r.saturating_sub(1)..(r + 2).min(rows)).flat_map(move |r| (c.saturating_sub(1)..(c + 2).min(cols)).map(move |c| r * cols + c)).map(|j| found[j].0);
            near().min_by_key(|v| near().map(|u| (v.0 - u.0).abs() + (v.1 - u.1).abs()).sum::<i32>()).unwrap()
        }).collect();
        // Outlines that did not move, at each point and then around it
        let mut fixed = vec![0i32; w * H];
        for y in 0..H as i32 { for x in 0..w as i32 {
            let edge = |p: &Plane| (p.at(x, y) - p.at(x + 1, y)).abs().max((p.at(x, y) - p.at(x, y + 1)).abs()) > 20;
            let same = a.at(x, y) == b.at(x, y) && a.at(x + 1, y) == b.at(x + 1, y) && a.at(x, y + 1) == b.at(x, y + 1);
            fixed[y as usize * w + x as usize] = if same { edge(&a) as i32 } else { -((edge(&a) || edge(&b)) as i32) };
        } }
        let mut still = vec![false; w * H];
        parallel(&mut still, w, |y, row| {
            let column = |x: usize| (y.saturating_sub(4)..(y + 5).min(H)).map(|y| fixed[y * w + x]).fold((0, 0), |(n, sum), f| (n + (f > 0) as i32, sum + f));
            let columns: Vec<(i32, i32)> = (0..w).map(column).collect();
            for (x, out) in row.iter_mut().enumerate() {
                let near = &columns[x.saturating_sub(4)..(x + 5).min(w)];
                *out = near.iter().map(|c| c.0).sum::<i32>() >= 10 && near.iter().map(|c| c.1).sum::<i32>() > 0;
            }
        });
        Flow { half, still, cols, a, b, cut }
    }

    /// The card does the same in shaders/flow.comp.
    /// The moment `t` (0 to 1) between the pictures `a` and `b` given to `new`, `scale` times larger.
    pub(crate) fn between(&self, a: &[u16], b: &[u16], t: f32, scale: usize) -> Vec<u16> {
        let w = a.len() / H;
        if self.cut { return enlarge(if t < 1.0 { a } else { b }, w, scale) }
        // Movement of each pixel: the best of the blocks around it, or none
        let mut moves = vec![(0i32, 0i32); a.len()];
        let shift = |v: (i32, i32), t: f32| ((v.0 as f32 * 2.0 * t).round() as i32, (v.1 as f32 * 2.0 * t).round() as i32);
        let rows = self.half.len() / self.cols;
        parallel(&mut moves, w, |y, row| for (x, out) in row.iter_mut().enumerate() {
            let (px, py) = (x as i32, y as i32);
            let cost = |v: (i32, i32)| {
                let (p, q) = (shift(v, t), shift(v, 1.0 - t));
                [(0, 0), (1, 0), (-1, 0), (0, 1), (0, -1)].iter().map(|d| {
                    let get = |plane: &Plane, x: i32, y: i32| plane.at(x.clamp(-31, w as i32 + 30), y.clamp(-31, H as i32 + 30));
                    (get(&self.a, px - p.0 + d.0, py - p.1 + d.1) - get(&self.b, px + q.0 + d.0, py + q.1 + d.1)).abs()
                }).sum::<i32>()
            };
            if self.still[y * w + x] || cost((0, 0)) == 0 { continue }
            let (c, r) = ((x + B / 2) / B, (y + B / 2) / B);
            let around = [(c, r), (c.wrapping_sub(1), r), (c, r.wrapping_sub(1)), (c.wrapping_sub(1), r.wrapping_sub(1))];
            *out = around.iter().filter(|(c, r)| *c < self.cols && *r < rows).map(|(c, r)| self.half[r * self.cols + c])
                .min_by_key(|v| cost(*v)).unwrap_or((0, 0));
        });
        let mut fb = vec![0; a.len() * scale * scale];
        let s = scale as f32;
        parallel(&mut fb, w * scale, |y, row| for (x, out) in row.iter_mut().enumerate() {
            let v = moves[y / scale * w + x / scale];
            let get = |fb: &[u16], t: f32| {
                let x = (x as i32 + (v.0 as f32 * 2.0 * t * s).round() as i32).div_euclid(scale as i32).clamp(0, w as i32 - 1);
                let y = (y as i32 + (v.1 as f32 * 2.0 * t * s).round() as i32).div_euclid(scale as i32).clamp(0, H as i32 - 1);
                fb[y as usize * w + x as usize]
            };
            let (p, q) = (get(a, -t), get(b, 1.0 - t));
            // Something hidden on one side: mixing would show ghosts
            *out = if p == q { p } else if luma(p).abs_diff(luma(q)) > 24 { if t < 0.5 { p } else { q } } else {
                (0..3).fold(0, |c, k| {
                    let (p, q) = ((p >> (5 * k) & 31) as f32, (q >> (5 * k) & 31) as f32);
                    c | ((p + (q - p) * t).round() as u16) << (5 * k)
                })
            };
        });
        fb
    }
}

pub(crate) fn enlarge(fb: &[u16], w: usize, scale: usize) -> Vec<u16> {
    let row = w * scale;
    (0..row * H * scale).map(|i| fb[i / row / scale * w + i % row / scale]).collect()
}

/// Movement of each pixel between two drawings of a small sprite, seen from the middle. None if they do not look alike.
/// Drawings are indexes in a palette, 0 is transparent. The `border` is only there to help: it is not judged.
pub(crate) fn alike(a: &[u8], b: &[u8], w: i32, border: i32, color: impl Fn(u8) -> u16) -> Option<Vec<(i8, i8)>> {
    let h = a.len() as i32 / w;
    let rgb = |d: &[u8]| -> Vec<Option<[i32; 4]>> {
        d.iter().map(|&p| (p != 0).then(|| { let c = color(p) as i32; [c & 31, c >> 5 & 31, c >> 10 & 31, p as i32] })).collect()
    };
    let (ca, cb) = (rgb(a), rgb(b));
    let get = |d: &[Option<[i32; 4]>], x: i32, y: i32| if x < 0 || y < 0 || x >= w || y >= h { None } else { d[(y * w + x) as usize] };
    // Two colors never count as the same: during a fade, they all look alike
    let far = |p: Option<[i32; 4]>, q: Option<[i32; 4]>| match (p, q) {
        _ if p == q => 0,
        (Some(p), Some(q)) => (0..3).map(|k| (p[k] - q[k]).abs()).sum::<i32>().clamp(MISS / 3, MISS),
        _ => MISS,
    };
    // Nearest first: at the same cost, the shortest movement wins
    let mut ways: Vec<(i32, i32)> = (-3..=3).flat_map(|dy| (-4..=4).map(move |dx| (dx, dy))).collect();
    ways.sort_by_key(|(x, y)| x.abs() + y.abs());
    // Movement of each pixel, whether something is there, and whether it does not match
    let mut found = vec![((0i8, 0i8), false, false); (w * h) as usize];
    let find = |x: i32, y: i32| {
        let ends = |(dx, dy): (i32, i32)| ((x - dx.div_euclid(2), y - dy.div_euclid(2)), (x + dx - dx.div_euclid(2), y + dy - dy.div_euclid(2)));
        let mut best = (i32::MAX, (0, 0));
        for v in &ways {
            let ((ax, ay), (bx, by)) = ends(*v);
            let mut cost = (v.0.abs() + v.1.abs()) * 6;
            if cost >= best.0 { break }
            for oy in -2..=2 {
                for ox in -2..=2 { cost += far(get(&ca, ax + ox, ay + oy), get(&cb, bx + ox, by + oy)) * if ox == 0 && oy == 0 { 4 } else { 1 } }
                if cost >= best.0 { break }
            }
            if cost < best.0 { best = (cost, *v) }
        }
        let ((ax, ay), (bx, by)) = ends(best.1);
        let (p, q) = (get(&ca, ax, ay), get(&cb, bx, by));
        ((best.1.0 as i8, best.1.1 as i8), p.is_some() || q.is_some(), far(p, q) > MISS / 2)
    };
    parallel(&mut found, w as usize, |y, row| for (x, o) in row.iter_mut().enumerate() { *o = find(x as i32, y as i32) });
    let inner = |i: usize| { let (x, y) = (i as i32 % w, i as i32 / w); x >= border && y >= border && x < w - border && y < h - border };
    let judged = || found.iter().enumerate().filter(|(i, f)| f.1 && inner(*i));
    let (seen, wrong) = (judged().count(), judged().filter(|(_, f)| f.2).count());
    let mut moves: Vec<(i8, i8)> = found.iter().map(|f| f.0).collect();
    if wrong * 5 > seen { return None }
    // Neighbors move together, or the drawing falls to pieces: each takes the most central movement around it
    for _ in 0..2 {
        moves = (0..w * h).map(|i| {
            let (x, y) = (i % w, i / w);
            let mut near = [(0i8, 0i8); 25];
            let mut n = 0;
            for v in (y - 2).max(0)..(y + 3).min(h) { for u in (x - 2).max(0)..(x + 3).min(w) { near[n] = moves[(v * w + u) as usize]; n += 1 } }
            let near = &near[..n];
            *near.iter().min_by_key(|a| near.iter().map(|b| a.0.abs_diff(b.0) as u32 + a.1.abs_diff(b.1) as u32).sum::<u32>()).unwrap()
        }).collect();
    }
    Some(moves)
}
const MISS: i32 = 30;

/// Offset in output pixels of each movement, -4 to 4, in the first drawing and in the second one.
pub(crate) fn shifts(t: f32, scale: i32) -> [[i32; 9]; 2] {
    // Rounded once: the pixels of both drawings have the same edges
    let first: [i32; 9] = std::array::from_fn(|i| ((i as f32 - 4.0) * -t * scale as f32).round() as i32);
    [first, std::array::from_fn(|i| first[i] + (i as i32 - 4) * scale)]
}

/// A drawing between two others. Only colors of the drawings: nothing is blended.
pub(crate) struct Drawing {
    pub from: Vec<u8>, pub moves: Arc<Vec<(i8, i8)>>, pub w: i32,
    pub origin: [i32; 2], // from the corner of the sprite that it replaces, in GBA pixels
    pub shift: [i32; 9], // offset in output pixels of each movement, -4 to 4
}
impl Drawing {
    /// The drawing `t` of the way from `a` to `b`, `scale` times larger.
    pub(crate) fn new(a: &[u8], b: &[u8], w: i32, moves: Arc<Vec<(i8, i8)>>, t: f32, scale: i32) -> Drawing {
        Drawing { from: if t < 0.5 { a } else { b }.to_vec(), moves, w, origin: [0; 2], shift: shifts(t, scale)[(t >= 0.5) as usize] }
    }
    pub(crate) fn still(from: Vec<u8>, w: i32) -> Drawing { Drawing { moves: Arc::new(vec![(0, 0); from.len()]), from, w, origin: [0; 2], shift: [0; 9] } }
    pub(crate) fn height(&self) -> i32 { self.from.len() as i32 / self.w }
    /// Index of the color of an output pixel.
    pub(crate) fn pixel(&self, x: i32, y: i32, scale: i32) -> u8 {
        let (dx, dy) = self.moves[(y / scale * self.w + x / scale) as usize];
        let at = |p: i32, d: i8| (p + self.shift[(d + 4) as usize]).div_euclid(scale);
        let (x, y) = (at(x, dx), at(y, dy));
        if x < 0 || y < 0 || x >= self.w { 0 } else { self.from.get((y * self.w + x) as usize).copied().unwrap_or(0) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Large random tiles moving over the screen, under a still strip of small ones.
    fn picture(dx: usize) -> Vec<u16> {
        let noise = |x: usize, y: usize| ((x * 7919 + y * 104729 + 13) * 2654435761 >> 7) as u16 & 0x7FFF;
        (0..240 * H).map(|i| if i / 240 < 16 { noise(i % 240 / 3, i / 240 / 3) } else { noise((i % 240 + 100 - dx) / 5, i / 240 / 5) }).collect()
    }
    #[test]
    fn generated_frame_is_halfway() {
        let (a, b, want) = (picture(0), picture(12), picture(6));
        let got = Flow::new(&a, &b, 240).between(&a, &b, 0.5, 1);
        let wrong = |rows: std::ops::Range<usize>| rows.flat_map(|y| (20..220).map(move |x| y * 240 + x)).filter(|&i| got[i] != want[i]).count();
        assert_eq!(wrong(0..14), 0); // the strip
        assert!(wrong(24..160) < 136 * 200 / 50, "{}", wrong(24..160));
        let other: Vec<u16> = (0..240 * H).map(|i| if i % 3 == 0 { 0x7FFF } else { 0 }).collect();
        assert!(Flow::new(&vec![0x7FFF; 240 * H], &other, 240).cut);
    }
}
