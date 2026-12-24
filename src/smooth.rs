//! Draws the moments between two frames of the game, at the refresh rate of the display and finer than a GBA
//! pixel. Frames are shown a little late, to know where each background and each sprite is going.
use crate::{field::{Field, Person, COLS, ROWS}, flow::{alike, enlarge, shifts, Drawing, Flow}, ppu::{obj_pixel, ALL, Moving, Tiles, SIZES, fill_margins, Layers, Pose, Regs, View, H}};
use std::{cell::RefCell, collections::{HashMap, VecDeque}, sync::Arc};

/// Everything needed to draw a frame again.
#[derive(Clone, Default)]
pub(crate) struct Scene {
    pub lines: Vec<Regs>,
    pub pals: Vec<[u8; 0x400]>, // one more each time the palette changes during the frame
    pub pal_of: Vec<usize>,
    pub vram: Vec<u8>,
    oam: Vec<u8>,
    pub field: Option<Field>,
    /// False when video memory changed while the screen was being drawn.
    steady: bool,
    /// The margins have nothing to show but a glow.
    pub glow: bool,
}

const KEEP: usize = 12; // frames remembered
const SLOWEST: usize = 4; // frames between two steps of a movement; slower than that, it is a new movement
const SLOWEST_PICTURE: usize = 7; // the same for games that draw the whole screen again: videos can be slow
const FAR: i32 = 32; // a longer jump is a teleportation, not a movement

impl Scene {
    pub(crate) fn capture(&mut self, y: usize, regs: &Regs, vram: &[u8], pal: &[u8; 0x400], oam: &[u8; 0x400], field: &Option<Field>, dirty: &mut bool) {
        if y == 0 {
            self.lines.clear();
            self.pals.clear();
            self.pal_of.clear();
            self.vram.clear();
            self.vram.extend_from_slice(vram);
            self.oam.clear();
            self.oam.extend_from_slice(oam);
            self.field = field.clone();
            (self.steady, *dirty) = (true, false);
        }
        self.steady &= !*dirty;
        if self.pals.last() != Some(pal) { self.pals.push(*pal) }
        self.lines.push(regs.clone());
        self.pal_of.push(self.pals.len() - 1);
    }

    fn oam16(&self, a: usize) -> i32 { u16::from_le_bytes([self.oam[a], self.oam[a + 1]]) as i32 }
    pub(crate) fn sprite(&self, i: usize) -> [i32; 3] { [0, 2, 4].map(|k| self.oam16(i * 8 + k)) }
    /// Drawing of a small sprite as it is shown, and its width. None for the others.
    fn drawing(&self, i: usize) -> Option<(i32, Vec<u8>)> {
        let [a0, a1, a2] = self.sprite(i);
        if a0 & 0x300 != 0 || a0 >> 14 == 3 || (160..192).contains(&(a0 & 255)) { return None }
        let (w, h) = SIZES[a0 as usize >> 14][a1 as usize >> 14];
        if w * h > 32 * 32 { return None }
        let turned = |v: i32, size: i32, bit: i32| (if a1 >> bit & 1 != 0 { size - 1 - v } else { v }) as usize;
        let cnt = self.lines[H / 2].io[0];
        let pixel = |i: i32| obj_pixel(&self.vram, cnt, a0 as usize, a2 as usize, w as usize, turned(i % w, w, 12), turned(i / w, h, 13)) as u8;
        Some((w, (0..w * h).map(pixel).collect()))
    }
    /// Entry of a text background, 0 outside of the map: cells of the wide map if there is one, else of the video memory.
    pub(crate) fn cell(&self, bg: usize, x: i32, y: i32) -> usize {
        if let Some(f) = self.field.as_ref().filter(|f| f.covers(bg)) { return f.cell(bg, x, y) }
        let c = self.lines[H / 2].io[4 + bg] as usize;
        let (wide, tall) = (c >> 14 & 1, c >> 15 & 1);
        let (x, y) = ((x & 63) as usize, (y & 63) as usize);
        let at = ((c >> 8 & 31) * 0x800 + ((x >> 5 & wide) + ((y >> 5 & tall) << wide)) * 0x800 + ((y & 31) * 32 + (x & 31)) * 2) & 0xFFFF;
        self.vram[at] as usize | (self.vram[at + 1] as usize) << 8
    }
    /// Only some backgrounds, and the sprites with some priorities, on the original screen. `none`: color of the rest.
    pub(crate) fn only(&self, none: u16, bgs: u8, prios: u8) -> Vec<u16> {
        let mut s = self.clone();
        for p in &mut s.pals { p[..2].copy_from_slice(&none.to_le_bytes()) }
        for l in &mut s.lines {
            l.io[0] &= !0xF00 | (bgs as u16) << 8;
            l.io[0x28] = 0; // no blending with what is not there
        }
        for i in 0..128 { if prios >> (s.sprite(i)[2] >> 10 & 3) & 1 == 0 { s.oam[i * 8 + 1] = s.oam[i * 8 + 1] & 0xFC | 2 } }
        (s.field, s.glow) = (None, false);
        s.draw(None, 240, 1)
    }
    /// Where each tile of 16 colors is on the screen: background and cell.
    fn cells(&self) -> HashMap<usize, (usize, i32, i32)> {
        let io = &self.lines[H / 2].io;
        let mut all = HashMap::new();
        for bg in (0..if io[0] & 7 == 0 { 4 } else { 2 }).filter(|bg| io[0] >> (8 + bg) & 1 != 0 && io[4 + bg] & 0x80 == 0) {
            let (x0, y0, w, h) = match &self.field {
                Some(f) if f.covers(bg) => (0, 0, COLS, ROWS),
                _ => (io[8 + bg * 2] as i32 >> 3, io[9 + bg * 2] as i32 >> 3, 31, 21),
            };
            for y in y0..y0 + h { for x in x0..x0 + w {
                all.entry((io[4 + bg] as usize >> 2 & 3) * 512 + (self.cell(bg, x, y) & 0x3FF)).or_insert((bg, x, y));
            } }
        }
        all
    }
    /// Movement of each pixel of the tile in this cell until the next drawing. Those around tell what crosses its edges.
    /// Also gives `Moving::mates`. `turn`: video memory at each step, from now on.
    fn tile_moves(&self, turn: &[Vec<u8>], bg: usize, x: i32, y: i32) -> Option<(Vec<(i8, i8)>, [u16; 16])> {
        let base = (self.lines[H / 2].io[4 + bg] as usize >> 2 & 3) * 0x4000;
        let turned = |e: usize, i: i32| (if e & 0x400 != 0 { 7 - i % 8 } else { i % 8 }, if e & 0x800 != 0 { 7 - i / 8 } else { i / 8 });
        let draw = |vram: &[u8]| -> Vec<u8> {
            (0..24 * 24).map(|i| {
                let (u, v) = (i % 24, i / 24);
                let e = self.cell(bg, x - 1 + u / 8, y - 1 + v / 8);
                let (px, py) = turned(e, v % 8 * 8 + u % 8);
                let at = base + (e & 0x3FF) * 32 + (py * 4 + px / 2) as usize;
                let p = if at < 0x10000 { vram[at] >> ((px & 1) * 4) & 15 } else { 0 };
                if p != 0 { (e >> 12) as u8 * 16 + p } else { 0 }
            }).collect()
        };
        let pal = &self.pals[0];
        let seen: Vec<Vec<u8>> = turn.iter().map(|v| draw(v)).collect();
        // The loop is over once everything here is back
        let e = self.cell(bg, x, y);
        let (moves, mates) = match (2..seen.len()).find(|k| seen[*k] == seen[0]).and_then(|n| drift(&seen[..n], 24)) {
            Some((m, family)) => {
                let color = |p: usize| family[(e >> 12) * 16 + p];
                (m, std::array::from_fn(|p| (1..16).filter(|q| color(*q) == color(p)).fold(0, |m, q| m | 1 << q)))
            }
            None => (alike(&seen[0], &seen[1], 24, 8, |p| u16::from_le_bytes([pal[p as usize * 2], pal[p as usize * 2 + 1]]))?, [ALL; 16]),
        };
        // As the tile is in memory: the map may turn it over
        Some(((0..64).map(|i| {
            let (px, py) = turned(e, i);
            let v = moves[((8 + py) * 24 + 8 + px) as usize];
            (if e & 0x400 != 0 { -v.0 } else { v.0 }, if e & 0x800 != 0 { -v.1 } else { v.1 })
        }).collect(), mates))
    }
    fn matrix(&self, i: usize) -> [i32; 4] {
        let m = (self.oam16(i * 8 + 2) >> 9 & 31) as usize;
        std::array::from_fn(|k| self.oam16(m * 32 + k * 8 + 6) as i16 as i32)
    }

    fn draw(&self, moves: Option<&Moves>, width: usize, scale: usize) -> Vec<u16> {
        let row = width * scale;
        let mut fb = vec![0; row * H * scale];
        let oam: &[u8; 0x400] = self.oam[..].try_into().unwrap();
        let threads = std::thread::available_parallelism().map_or(1, |n| n.get().min(8));
        let rows = (H * scale).div_ceil(threads);
        let part = |n: usize, out: &mut [u16]| {
            let mut layers = Layers::new(width, scale);
            for (i, out) in out.chunks_mut(row).enumerate() {
                let at = n * rows + i;
                let y = at / scale;
                let line = moves.map(|m| &m.lines[y]);
                let view = View {
                    regs: line.map_or(&self.lines[y], |l| &l.regs), vram: &self.vram, pal: moves.and_then(|m| m.pal.as_ref()).unwrap_or(&self.pals[self.pal_of[y]]), oam,
                    width, field: self.field.as_ref(), scale, scroll: line.map_or([[0; 2]; 4], |l| l.scroll),
                    step: line.map_or([[0; 4]; 2], |l| l.step), poses: moves.map(|m| &m.poses),
                    people: moves.map_or(&[], |m| &m.people), windows: line.map_or([[0; 2]; 4], |l| l.windows),
                    drawings: moves.map_or([&[]; 2], |m| [&m.drawings[0], &m.drawings[1]]), tiles: moves.and_then(|m| m.tiles.as_ref()),
                };
                view.line(at, &mut layers, out);
            }
        };
        if threads == 1 { part(0, &mut fb) } else {
            std::thread::scope(|s| for (n, out) in fb.chunks_mut(row * rows).enumerate() { let part = &part; s.spawn(move || part(n, out)); });
        }
        if width > 240 && self.glow { fill_margins(&mut fb, width, scale) }
        fb
    }
}

/// What differs from the registers of a frame at a given moment.
pub(crate) struct Line { pub regs: Regs, pub scroll: [[i32; 2]; 4], pub step: [[i32; 4]; 2], pub windows: [[i32; 2]; 4] }
pub(crate) struct Moves {
    pub drawings: [Vec<Option<Drawing>>; 2], pub lines: Vec<Line>, pub poses: [Pose; 128], pub people: Vec<[i32; 2]>, pub pal: Option<[u8; 0x400]>,
    pub tiles: Option<Tiles>,
}

/// How to draw a moment: a frame and its movements, the moment `t` between two pictures
/// (`pair` changes with them), or a picture as it is.
pub(crate) enum Plan<'a> { Scene { scene: &'a Scene, moves: Moves, fb: &'a [u16] }, Between { pair: u32, a: &'a [u16], b: &'a [u16], t: f32 }, Pixels(&'a [u16]) }

/// Finds each sprite of `a` in `b`. Games often sort their sprites again, so the number is only a hint.
fn follow(a: &Scene, b: &Scene) -> [Option<u8>; 128] {
    let seen = |s: &Scene| -> Vec<(usize, [i32; 3])> {
        (0..128).map(|i| (i, s.sprite(i))).filter(|(_, o)| o[0] & 0x300 != 0x200 && !(160..192).contains(&(o[0] & 255))).collect()
    };
    let (from, to) = (seen(a), seen(b));
    let mut pairs = Vec::new();
    for &(i, p) in &from {
        for &(j, q) in &to {
            // Same mode, shape, size and palette
            if p[0] & 0xFF00 != q[0] & 0xFF00 || p[1] & 0xC000 != q[1] & 0xC000 || p[2] >> 12 != q[2] >> 12 { continue }
            let (dx, dy) = (toward(p[1], q[1], 512).abs(), toward(p[0], q[0], 256).abs());
            if dx > FAR || dy > FAR { continue }
            pairs.push((dx + dy + if p[2] & 0x3FF != q[2] & 0x3FF { 12 } else { 0 } + if i != j { 4 } else { 0 }, i, j));
        }
    }
    pairs.sort_unstable();
    let (mut next, mut taken) = ([None; 128], [false; 128]);
    for (_, i, j) in pairs {
        if next[i].is_none() && !taken[j] { (next[i], taken[j]) = (Some(j as u8), true) }
    }
    next
}

/// Shortest way from `a` to `b` on a circle.
fn toward(a: i32, b: i32, size: i32) -> i32 { (b - a + size / 2).rem_euclid(size) - size / 2 }

/// Movement under way at `now` + `phase`: the frame where it ends, and the part already done. `at` holds the
/// position in each frame, None where it is unknown; `ahead` frames are known after `now`.
fn progress<T: PartialEq>(at: &[Option<T>], now: usize, ahead: usize, phase: f32, slowest: usize) -> Option<(usize, f32)> {
    at[now].as_ref()?; // what appears now comes from nowhere
    let end = (now + 1..=now + ahead).take_while(|&j| at[j].is_some()).find(|&j| at[j] != at[now])?;
    let last = (1..=now).rev().find(|&j| at[j] != at[j - 1]).unwrap_or(0);
    // After a rest, the movement only lasts one frame; and it cannot start before it was known
    let start = if end - last > slowest { end - 1 } else { last.max(end.saturating_sub(ahead)) };
    let part = (now as f32 + phase - start as f32) / (end - start) as f32;
    (part > 0.0).then_some((end, part))
}

/// Offset to add to a coordinate, in 1/`scale` pixels.
fn offset(at: &[Option<i32>; KEEP], now: usize, ahead: usize, phase: f32, size: i32, scale: usize) -> i32 {
    let Some((end, part)) = progress(at, now, ahead, phase, SLOWEST) else { return 0 };
    let mut d = toward(at[now].unwrap(), at[end].unwrap(), size);
    // A map drawn again 8 pixels further makes the scrolling jump back: the movement goes on
    let before = (1..=now).rev().find(|&j| at[j] != at[j - 1]).and_then(|j| Some(toward(at[j - 1]?, at[j]?, size))).unwrap_or(0);
    if d * before < 0 && (d - before) % 8 == 0 && before.abs() < d.abs() { d = before }
    if d.abs() > FAR { 0 } else { (d as f32 * part * scale as f32).round() as i32 }
}

/// Sprites that make one character: neighbors in the list, side by side, with the same palette. Games often cut
/// each drawing of an animation in another way, so only the whole can be followed.
struct Group { first: usize, count: usize, kind: [i32; 2], at: [i32; 2], w: i32, pixels: Vec<u8> }
/// A group in the next frame: its number, how far it moved, and whether its sprites move on their own.
#[derive(Clone, Copy)]
struct Link { to: usize, by: [i32; 2], loose: bool }
const WIDEST: i32 = 48; // a character, in pixels

impl Group {
    fn h(&self) -> i32 { self.pixels.len() as i32 / self.w }
    fn pixel(&self, x: i32, y: i32) -> u8 {
        let (x, y) = (x - self.at[0], y - self.at[1]);
        if x < 0 || y < 0 || x >= self.w || y >= self.h() { 0 } else { self.pixels[(y * self.w + x) as usize] }
    }
    /// How far the character moved until `next`, close to `guess`.
    fn moved(&self, next: &Group, guess: [i32; 2]) -> [i32; 2] {
        if self.w == next.w && self.pixels == next.pixels { return [next.at[0] - self.at[0], next.at[1] - self.at[1]] }
        let mut best = (i32::MAX, guess);
        // Nearest first: a good match found early makes the others quick to drop
        let mut ways: Vec<[i32; 2]> = (-6..=6).flat_map(|y| (-6..=6).map(move |x| [x, y])).collect();
        ways.sort_by_key(|w| w[0].abs() + w[1].abs());
        for [x, y] in ways {
            let (dx, dy) = (x + guess[0], y + guess[1]);
            let mut wrong = (x.abs() + y.abs()) * 2;
            if wrong >= best.0 { break }
            // Column in `next` of each column of this one, once for all the rows
            let from = self.at[0] + dx - next.at[0];
            for (row, line) in self.pixels.chunks_exact(self.w as usize).enumerate() {
                let y = self.at[1] + row as i32 + dy - next.at[1];
                let other: &[u8] = if (0..next.h()).contains(&y) { &next.pixels[(y * next.w) as usize..][..next.w as usize] } else { &[] };
                for (x, p) in line.iter().enumerate() {
                    let q = other.get((from + x as i32) as usize).copied().unwrap_or(0); // a negative column is out too
                    if *p != q { wrong += if *p == 0 || q == 0 { 2 } else { 1 } }
                }
                if wrong >= best.0 { break }
            }
            if wrong < best.0 { best = (wrong, [dx, dy]) }
        }
        best.1
    }
}

impl Scene {
    fn groups(&self) -> Vec<Group> {
        let mut out: Vec<(Group, Vec<(usize, i32, i32, i32, Vec<u8>)>)> = Vec::new();
        for i in 0..128 {
            let Some((w, pixels)) = self.drawing(i) else { continue };
            let [a0, a1, a2] = self.sprite(i);
            let h = pixels.len() as i32 / w;
            let (x, y) = (if a1 & 511 >= 404 { (a1 & 511) - 512 } else { a1 & 511 }, if (a0 & 255) + h > 256 { (a0 & 255) - 256 } else { a0 & 255 });
            let kind = [a0 & 0x3C00, a2 & 0xFC00]; // blending, mosaic and depth; palette and priority
            if let Some((g, parts)) = out.last_mut() {
                let (right, bottom) = (g.at[0] + g.w, g.at[1] + g.count as i32); // `count` holds the height for now
                let (l, t) = (g.at[0].min(x), g.at[1].min(y));
                let (nw, nh) = (right.max(x + w) - l, bottom.max(y + h) - t);
                let touches = parts.iter().any(|(_, px, py, pw, p)| x <= px + pw && *px <= x + w && y <= py + p.len() as i32 / pw && *py <= y + h);
                if g.kind == kind && parts.last().unwrap().0 + 1 == i && touches && nw <= WIDEST && nh <= WIDEST {
                    (g.at, g.w, g.count) = ([l, t], nw, nh as usize);
                    parts.push((i, x, y, w, pixels));
                    continue;
                }
            }
            out.push((Group { first: i, count: h as usize, kind, at: [x, y], w, pixels: Vec::new() }, vec![(i, x, y, w, pixels)]));
        }
        out.into_iter().map(|(mut g, parts)| {
            g.pixels = vec![0; g.w as usize * g.count];
            g.count = parts.len();
            // The first sprite of the list is in front
            for (_, x, y, w, p) in parts.iter().rev() {
                for (k, v) in p.iter().enumerate().filter(|(_, v)| **v != 0) {
                    let (px, py) = (x + k as i32 % w - g.at[0], y + k as i32 / w - g.at[1]);
                    g.pixels[(py * g.w + px) as usize] = *v;
                }
            }
            g
        }).collect()
    }
}

/// Finds the groups of `a` in `b`. `before`: how far each group of `a` had just moved.
fn link(a: &Frame, b: &Scene, groups: &[Group], before: &[Option<[i32; 2]>]) -> Vec<Option<Link>> {
    let mut pairs = Vec::new();
    for (i, p) in a.groups.iter().enumerate() {
        for (j, q) in groups.iter().enumerate().filter(|(_, q)| q.kind == p.kind) {
            let middle = |g: &Group| [g.at[0] * 2 + g.w, g.at[1] * 2 + g.h()];
            let guess = before[i].unwrap_or_default();
            let far = (0..2).map(|k| (middle(q)[k] - middle(p)[k] - guess[k] * 2).abs()).sum::<i32>();
            if far <= 48 { pairs.push((far, i, j)) }
        }
    }
    pairs.sort_unstable();
    let (mut links, mut taken) = (vec![None; a.groups.len()], vec![false; groups.len()]);
    for (_, i, j) in pairs {
        if links[i].is_some() || taken[j] { continue }
        taken[j] = true;
        let (p, q) = (&a.groups[i], &groups[j]);
        // The same drawings, but not in the same places: they only happen to touch each other
        let same = p.count == q.count && (0..p.count).all(|k| a.scene.drawing(p.first + k) == b.drawing(q.first + k));
        let loose = same && p.pixels != q.pixels;
        links[i] = Some(Link { to: j, by: if p.count > 1 || q.count > 1 { p.moved(q, before[i].unwrap_or_default()) } else { [0; 2] }, loose });
    }
    links
}

struct Frame {
    scene: Scene, fb: Vec<u16>, good: bool,
    picture: u32, // changes with the picture
    redrawn: bool, // the movements do not explain the change since the previous frame
    next: [Option<u8>; 128], prev: [Option<u8>; 128],
    groups: Vec<Group>, links: Vec<Option<Link>>, // each group in the next frame
    at: u32, // number of the frame
    turning: Vec<Turning>,
}

/// A tile of the backgrounds in a loop that is known: since when it has its drawing, for how long, and the next one.
#[derive(Clone)]
struct Turning { tile: usize, since: u32, lasts: u32, next: Arc<[u8]> }

/// Learns the animations of the backgrounds, that is to say the tiles whose drawings come back in the same order and at
/// the same pace, without a break. Texts also come back, but never like that: guessing them would show ghosts.
#[derive(Default)]
struct Loops { at: u32, tiles: HashMap<usize, Loop> }
/// `past`: the last drawings, and how long each one stayed. `next`: in a loop, after two drawings in a row, how long the
/// last one stays and the one that follows.
#[derive(Default)]
struct Loop { since: u32, past: VecDeque<(Vec<u8>, u32)>, next: HashMap<(Vec<u8>, Vec<u8>), (u32, Arc<[u8]>)> }

const STEPS: usize = 16; // drawings in a loop, at most
const TILES: usize = 256; // more than that at once is another place, not an animation
const LONGEST: u32 = 64; // frames between two steps; slower than that, nobody would see it move

impl Loop {
    /// `old` stayed for `lasts` frames, then came `new`.
    fn learn(&mut self, old: Vec<u8>, lasts: u32, new: &[u8]) {
        if let Some((before, _)) = self.past.back() {
            let key = (before.clone(), old.clone());
            if self.next.get(&key).is_some_and(|n| n.0.abs_diff(lasts) > 1 || n.1[..] != *new) { self.next.remove(&key); }
        }
        self.past.push_back((old, lasts));
        if self.past.len() > 2 * STEPS + 1 { self.past.pop_front(); }
        let (p, n) = (&self.past, self.past.len());
        let same = |i: usize, j: usize| p[i].0 == p[j].0 && p[i].1.abs_diff(p[j].1) <= 1 && p[i].1 <= LONGEST;
        // Everything twice in a row, and 8 steps at least: the same message may come 3 times
        let Some(steps) = (2..=STEPS).find(|&k| n > k + k.max(8) && p[n - k].0 == *new && (n - k.max(8)..n).all(|i| same(i, i - k))) else { return };
        if self.next.len() > 4 * STEPS { self.next.clear() }
        for i in n - steps..n {
            let next = p.get(i + 1).map_or(new, |d| &d.0);
            self.next.insert((p[i - 1].0.clone(), p[i].0.clone()), (p[i].1, next.into()));
        }
    }
}

/// Water, waterfalls: everything that changes slides the same way at every step of the loop, a bit reshaped each time.
/// From one step to the next, that looks like anything but a movement. None if it is something else.
/// Also gives the family of each color.
fn drift(turn: &[Vec<u8>], w: i32) -> Option<(Vec<(i8, i8)>, [u8; 256])> {
    let (n, h) = (turn.len(), turn[0].len() as i32 / w);
    if n < 3 { return None }
    let moving: Vec<bool> = (0..turn[0].len()).map(|i| turn.iter().any(|d| d[i] != turn[0][i])).collect();
    // A point may keep its color by chance: it is water all the same if the rest of the water has that color
    let mut water = [false; 256];
    for d in turn { for (p, _) in d.iter().zip(&moving).filter(|(_, m)| **m) { water[*p as usize] = *p != 0 } }
    let moving: Vec<bool> = moving.iter().zip(&turn[0]).map(|(m, p)| *m || water[*p as usize]).collect();
    // The shadow of a bank on the water does not slide either. It has its own colors: those that follow each other
    // at the same point are of one family
    let mut family: [u8; 256] = std::array::from_fn(|p| p as u8);
    for d in turn { for (p, q) in d.iter().zip(&turn[0]) {
        let (p, q) = (family[*p as usize], family[*q as usize]);
        if p != q { for f in &mut family { if *f == p { *f = q } } }
    } }
    let same = |i: usize, j: usize| moving[i] && moving[j] && family[turn[0][i] as usize] == family[turn[0][j] as usize];
    let at = |x: i32, y: i32| ((0..w).contains(&x) && (0..h).contains(&y)).then_some((y * w + x) as usize);
    let wrong = |dx: i32, dy: i32| {
        let pairs: Vec<(usize, usize)> = (0..w * h).filter_map(|i| Some((i as usize, at(i % w + dx, i / w + dy)?))).filter(|(i, j)| same(*i, *j)).collect();
        let bad: usize = (0..n).map(|k| pairs.iter().filter(|(i, j)| turn[k][*i] != turn[(k + 1) % n][*j]).count()).sum();
        (pairs.len() >= 32).then(|| bad as f32 / (pairs.len() * n) as f32)
    };
    let still = wrong(0, 0)?;
    let (cost, dx, dy) = (-4..=4).flat_map(|dy| (-4..=4).map(move |dx| (dx, dy))).filter(|v| *v != (0, 0))
        .filter_map(|(dx, dy)| Some((wrong(dx, dy)?, dx, dy))).min_by(|a, b| a.0.total_cmp(&b.0))?;
    // Measured on Pokémon: 0.6 for water, 0.85 for flowers. What swings goes both ways
    if cost > still.min(wrong(-dx, -dy)?) * 0.7 { return None }
    Some((moving.iter().map(|m| if *m { (dx as i8, dy as i8) } else { (0, 0) }).collect(), family))
}

impl Loops {
    /// What a tile shows `after` frames, if it goes on turning. `now`: its drawing, for `lasts` more frames.
    fn later(&self, tile: usize, now: &[u8], next: &Arc<[u8]>, mut lasts: i32, after: i32) -> Option<Arc<[u8]>> {
        let known = &self.tiles.get(&tile)?.next;
        let (mut old, mut new) = (now.to_vec(), next.clone());
        if after < lasts { return Some(now.into()) }
        for _ in 0..4 * STEPS {
            let (stays, then) = known.get(&(old, new.to_vec()))?;
            lasts += *stays as i32;
            if after < lasts { return Some(new) }
            (old, new) = (new.to_vec(), then.clone());
        }
        None
    }
    /// Another place: what is known may come back later, but not where each loop was.
    fn pause(&mut self) { for l in self.tiles.values_mut() { l.since = 0; l.past.clear() } }
    fn push(&mut self, last: Option<&Scene>, scene: &Scene) -> Vec<Turning> {
        self.at += 1;
        let Some(last) = last.filter(|_| scene.lines[H / 2].io[0] & 7 < 2) else { self.pause(); return Vec::new() };
        let of = |s: &Scene, i: usize| s.vram[i * 32..][..32].to_vec();
        if last.vram[..0x10000] != scene.vram[..0x10000] {
            let changed: Vec<usize> = (0..2048).filter(|i| last.vram[i * 32..][..32] != scene.vram[i * 32..][..32]).collect();
            if self.tiles.len() > 4 * TILES { self.tiles.clear() }
            if changed.len() > TILES { self.pause(); return Vec::new() }
            for i in changed {
                let (old, new) = (of(last, i), of(scene, i));
                let l = self.tiles.entry(i).or_default();
                if l.since > 0 { l.learn(old, self.at - l.since, &new) }
                l.since = self.at;
            }
        }
        self.tiles.iter().filter(|(_, l)| l.since > 0).filter_map(|(&tile, l)| {
            let (lasts, next) = l.next.get(&(l.past.back()?.0.clone(), of(scene, tile)))?;
            // Late: the loop has stopped
            (self.at <= l.since + lasts + 1).then(|| Turning { tile, since: l.since, lasts: *lasts, next: next.clone() })
        }).collect()
    }
}

#[derive(Default)]
pub(crate) struct Smoother { frames: VecDeque<Frame>, width: usize, pair: (u32, u32, u32), flow: Option<(u32, Flow)>, pub framegen: bool, pub generated: bool, steps: RefCell<Steps>, tile_steps: RefCell<TileSteps>, loops: Loops }
/// Movements between two drawings of an animation, once computed.
type Steps = HashMap<(Vec<u8>, Vec<u8>), Option<Arc<Vec<(i8, i8)>>>>;
type TileSteps = HashMap<(Vec<u8>, Vec<u8>), Option<Arc<(Vec<(i8, i8)>, [u16; 16])>>>;

impl Smoother {
    /// Adds a frame of the game.
    pub(crate) fn push(&mut self, scene: &Scene, fb: &[u16], width: usize) {
        if width != self.width { self.frames.clear(); self.pair = (0, 0, self.pair.2 + 1); self.width = width }
        if scene.lines.len() != H { return }
        let turning = self.loops.push(self.frames.back().map(|f| &f.scene), scene);
        // Memory changed during the frame: check that it can still be drawn again, up to 1% of the pixels
        let good = scene.steady || scene.draw(None, width, 1).iter().zip(fb).filter(|(a, b)| a != b).count() * 100 <= fb.len();
        let mut new = Frame { scene: scene.clone(), fb: fb.to_vec(), good, picture: 0, redrawn: false, next: [None; 128], prev: [None; 128], groups: scene.groups(), links: Vec::new(), at: self.loops.at, turning };
        let before = |frames: &VecDeque<Frame>, n: usize| -> Vec<Option<[i32; 2]>> {
            let mut by = vec![None; n];
            if frames.len() > 1 { for l in frames[frames.len() - 2].links.iter().flatten() { by[l.to] = Some(l.by) } }
            by
        };
        let before = self.frames.back().map_or(Vec::new(), |f| before(&self.frames, f.groups.len()));
        if let Some(last) = self.frames.back_mut() {
            new.picture = last.picture + (last.fb != fb) as u32;
            last.next = follow(&last.scene, scene);
            last.links = link(last, scene, &new.groups, &before);
            for (i, j) in last.next.iter().enumerate() { if let Some(j) = j { new.prev[*j as usize] = Some(i as u8) } }
        }
        if self.frames.len() == KEEP { self.frames.pop_front(); }
        let changed = self.frames.back().is_some_and(|f| f.picture != new.picture);
        let bitmap = scene.lines[H / 2].io[0] & 7 > 2;
        self.frames.push_back(new);
        if self.framegen && changed {
            // Movements alone should give the new frame from the previous one, but for a few animated drawings
            let now = self.frames.len() - 2;
            let f = &self.frames[now];
            // Bigger and bigger blocks are no movement
            let blocks = |s: &Scene| s.lines[H / 2].io[0x26];
            let redrawn = blocks(&f.scene) == blocks(scene) && (bitmap || !good || !f.good || {
                let guess = f.scene.draw(Some(&self.moves(now, 1, 1.0, 1)), width, 1);
                guess.iter().zip(fb).filter(|(a, b)| a != b).count() * 8 > fb.len()
            });
            self.frames.back_mut().unwrap().redrawn = redrawn;
        }
    }

    /// The picture `phase` (0 to 1) after the frame that came `ahead` frames before the last one.
    pub(crate) fn picture(&mut self, ahead: usize, phase: f32, scale: usize) -> Option<Vec<u16>> {
        let width = self.width;
        let mut known = self.flow.take();
        Some(match self.plan(ahead, phase, scale)? {
            Plan::Scene { scene, moves, .. } => scene.draw(Some(&moves), width, scale),
            Plan::Between { pair, a, b, t } => {
                if known.as_ref().is_none_or(|f| f.0 != pair) { known = Some((pair, Flow::new(a, b, width))) }
                let p = known.as_ref().unwrap().1.between(a, b, t, scale);
                self.flow = known;
                p
            }
            Plan::Pixels(p) => enlarge(p, width, scale),
        })
    }
    /// The same, before drawing. `scale` is for movements, `by_hand` for the pictures that no movement explains.
    pub(crate) fn plan(&mut self, ahead: usize, phase: f32, scale: usize) -> Option<Plan<'_>> {
        let now = self.frames.len().checked_sub(ahead + 1)?;
        self.generated = false;
        if self.framegen {
            let at: [_; KEEP] = std::array::from_fn(|j| self.frames.get(j).map(|f| f.picture));
            let step = progress(&at, now, ahead, phase, SLOWEST_PICTURE);
            if let Some((end, part)) = step.filter(|(end, _)| self.frames[*end].redrawn) {
                let (a, b) = (&self.frames[now], &self.frames[end]);
                self.generated = true;
                if (self.pair.0, self.pair.1) != (a.picture, b.picture) { self.pair = (a.picture, b.picture, self.pair.2 + 1) }
                return Some(Plan::Between { pair: self.pair.2, a: &a.fb, b: &b.fb, t: part });
            }
        }
        let f = &self.frames[now];
        if f.good { return Some(Plan::Scene { scene: &f.scene, moves: self.moves(now, ahead, phase, scale), fb: &f.fb }) }
        Some(Plan::Pixels(&f.fb))
    }

    /// The layers of the map, and for each frame what to add to their scroll so that it follows the place on the map: some
    /// games start their scroll again from 0 while walking.
    fn walk(&self) -> Option<(u8, Vec<[i32; 2]>)> {
        let layers = self.frames.front()?.scene.field.as_ref()?.layers;
        let b = layers.trailing_zeros() as usize;
        if b > 3 { return None }
        let (mut add, mut last): (Vec<[i32; 2]>, Option<([i32; 2], [i32; 2])>) = (Vec::new(), None);
        for f in &self.frames {
            let (io, field) = (&f.scene.lines.get(H / 2)?.io, f.scene.field.as_ref()?);
            let now = [io[8 + b * 2] as i32 & 511, io[9 + b * 2] as i32 & 511];
            let by = match last {
                Some((scroll, at)) => { let by = crate::stage::moved(scroll, now, Some(at), Some(field.at)); let a = add.last()?; [0, 1].map(|k| a[k] + by[k] - now[k] + scroll[k]) }
                None => [0; 2],
            };
            add.push(by);
            last = Some((now, field.at));
        }
        Some((layers, add))
    }

    /// Colors on their way to the next step of a fade. Each group of 16 has its own pace.
    /// shortcut: not when the palette changes in the middle of a picture, until a game fades that way.
    fn colors(&self, now: usize, ahead: usize, phase: f32) -> Option<[u8; 0x400]> {
        let [mut pal] = self.frames[now].scene.pals[..] else { return None };
        for group in 0..32 {
            let range = group * 32..group * 32 + 32;
            let at: [_; KEEP] = std::array::from_fn(|j| match &self.frames.get(j)?.scene.pals[..] { [p] => Some(&p[range.clone()]), _ => None });
            let Some((end, part)) = progress(&at, now, ahead, phase, SLOWEST) else { continue };
            for (c, to) in pal[range].chunks_exact_mut(2).zip(at[end].unwrap().chunks_exact(2)) {
                let (a, b) = (u16::from_le_bytes([c[0], c[1]]), u16::from_le_bytes([to[0], to[1]]));
                let d: [i32; 3] = std::array::from_fn(|k| (b >> (k * 5) & 31) as i32 - (a >> (k * 5) & 31) as i32);
                // More than that, it is another color and not a fade
                if d.iter().any(|d| d.abs() > 8) { continue }
                let mix = (0..3).fold(0, |m, k| m | ((a >> (k * 5) & 31) as i32 + (d[k] as f32 * part).round() as i32) << (k * 5));
                c.copy_from_slice(&(mix as u16).to_le_bytes());
            }
        }
        Some(pal)
    }

    /// Drawing on the way to the next step of an animation, given the drawings and their width in each frame.
    fn between(&self, at: &[Option<(i32, Vec<u8>)>; KEEP], now: usize, ahead: usize, phase: f32, scale: usize, color: impl Fn(u8) -> u16) -> Option<Drawing> {
        at[now].as_ref()?;
        // Animations are slow: the change takes as long as it is known in advance
        let (end, part) = progress(at, now, ahead, phase, KEEP)?;
        let ((w, a), (to, b)) = (at[now].as_ref()?, at[end].as_ref()?);
        if w != to || a.len() != b.len() { return None }
        let mut steps = self.steps.borrow_mut();
        if steps.len() > 256 { steps.clear() }
        let moves = steps.entry((a.clone(), b.clone())).or_insert_with(|| alike(a, b, *w, 0, color).map(Arc::new)).clone()?;
        Some(Drawing::new(a, b, *w, moves, part, scale as i32))
    }

    /// Video memory at each step of the loop of tile `t`, from frame `f` on, as far as it is known.
    fn turn(&self, f: &Frame, t: &Turning) -> Vec<Vec<u8>> {
        let mut steps = vec![f.scene.vram.clone()];
        for k in 1..=STEPS as i32 {
            let mut vram = f.scene.vram.clone();
            for o in &f.turning {
                let bytes = o.tile * 32..o.tile * 32 + 32;
                // In the middle of each step: the pace may vary by one frame
                let (left, after) = ((o.since + o.lasts) as i32 - f.at as i32, (t.since + t.lasts / 2) as i32 - f.at as i32 + k * t.lasts as i32);
                match self.loops.later(o.tile, &f.scene.vram[bytes.clone()], &o.next, left, after) {
                    Some(d) => vram[bytes].copy_from_slice(&d),
                    None if k == 1 => vram[bytes].copy_from_slice(&o.next),
                    None => {}
                }
            }
            steps.push(vram);
        }
        steps
    }

    /// Animated tiles of the backgrounds (flowers, water), on their way to their next drawing for as long as the game
    /// keeps each one. shortcut: only tiles of 16 colors, until a game animates those of 256.
    fn tiles(&self, now: usize, ahead: usize, phase: f32, scale: usize) -> Option<Tiles> {
        let f = &self.frames[now];
        let scene = &f.scene;
        if f.turning.is_empty() || scene.lines[H / 2].io[0] & 7 > 1 { return None }
        let mut tiles = Tiles { at: vec![None; 2048], list: Vec::new() };
        let mut steps = self.tile_steps.borrow_mut();
        if steps.len() > 4096 { steps.clear() }
        let mut cells = None;
        let mut turns: Vec<(u32, u32, Vec<Vec<u8>>)> = Vec::new();
        let mut left = 4; // new movements in one picture, not to be late
        for t in &f.turning {
            let bytes = t.tile * 32..t.tile * 32 + 32;
            let change = (now + 1..=now + ahead).find(|&j| self.frames[j].scene.vram[bytes.clone()] != scene.vram[bytes.clone()]);
            let end = match change {
                Some(j) if self.frames[j].scene.vram[bytes.clone()] == t.next[..] => self.frames[j].at,
                Some(_) => continue,
                None => (t.since + t.lasts).max(f.at + ahead as u32 + 1),
            };
            let part = ((f.at - t.since) as f32 + phase) / (end - t.since) as f32;
            let key = (scene.vram[bytes.clone()].to_vec(), t.next.to_vec());
            let moves = match steps.get(&key) {
                Some(m) => m.clone(),
                None if left == 0 => continue,
                None => {
                    let Some(&(bg, x, y)) = cells.get_or_insert_with(|| scene.cells()).get(&t.tile) else { continue };
                    left -= 1;
                    let m = {
                        // The tiles around may have another pace: `turn` follows that of this one
                        let known = turns.iter().position(|(s, l, _)| (*s, *l) == (t.since, t.lasts)).unwrap_or_else(|| { turns.push((t.since, t.lasts, self.turn(f, t))); turns.len() - 1 });
                        scene.tile_moves(&turns[known].2, bg, x, y).map(Arc::new)
                    };
                    steps.insert(key, m.clone());
                    m
                }
            };
            let Some(moves) = moves else { continue };
            tiles.at[t.tile] = Some(tiles.list.len() as u16);
            let part = part.min(1.0);
            tiles.list.push(Moving { shifts: shifts(part, scale as i32), part: (part * 256.0).round() as i32, moves, next: t.next.clone() });
        }
        (!tiles.list.is_empty()).then_some(tiles)
    }

    /// Characters made of several sprites: they move as a whole, and their drawings are joined between two steps.
    fn whole(&self, now: usize, ahead: usize, phase: f32, scale: usize, poses: &mut [Pose; 128], drawings: &mut [Option<Drawing>]) {
        let all = &self.frames;
        for (i, g) in all[now].groups.iter().enumerate() {
            // The same character in each frame, and how far it is from here
            let mut at: [Option<(&Group, [i32; 2])>; KEEP] = [None; KEEP];
            at[now] = Some((g, [0; 2]));
            let (mut k, mut by, mut loose) = (i, [0; 2], false);
            for j in now..now + ahead {
                let Some(l) = all[j].links.get(k).copied().flatten() else { break };
                (k, by) = (l.to, [by[0] + l.by[0], by[1] + l.by[1]]);
                loose |= l.loose;
                at[j + 1] = Some((&all[j + 1].groups[k], by));
            }
            (k, by) = (i, [0; 2]);
            for j in (0..now).rev() {
                let Some((from, l)) = all[j].links.iter().enumerate().find_map(|(n, l)| l.filter(|l| l.to == k).map(|l| (n, l))) else { break };
                (k, by) = (from, [by[0] - l.by[0], by[1] - l.by[1]]);
                loose |= l.loose;
                at[j] = Some((&all[j].groups[k], by));
            }
            if loose || at.iter().flatten().all(|(g, _)| g.count == 1) { continue }
            let shift = [0, 1].map(|c| offset(&at.map(|a| a.map(|a| a.1[c])), now, ahead, phase, 1 << 16, scale));
            for p in &mut poses[g.first..g.first + g.count] { p.shift = shift }

            let near = now.saturating_sub(ahead)..=now + ahead;
            let looks: [_; KEEP] = std::array::from_fn(|j| at[j].filter(|_| near.contains(&j)).map(|(g, _)| (g.w, &g.pixels)));
            let Some((end, _)) = progress(&looks, now, ahead, phase, KEEP) else { continue };
            let (next, by) = at[end].unwrap();
            // Both drawings in the same frame, large enough for each
            let to = [next.at[0] - by[0], next.at[1] - by[1]];
            let corner = [g.at[0].min(to[0]), g.at[1].min(to[1])];
            let (w, h) = ((g.at[0] + g.w).max(to[0] + next.w) - corner[0], (g.at[1] + g.h()).max(to[1] + next.h()) - corner[1]);
            let paint = |g: &Group, by: [i32; 2]| -> Vec<u8> { (0..w * h).map(|p| g.pixel(corner[0] + by[0] + p % w, corner[1] + by[1] + p / w)).collect() };
            let (from, to) = (paint(g, [0; 2]), paint(next, by));
            if from == to { continue }
            // Up to `end`, only these two; what comes before or after is just different
            let steps: [_; KEEP] = std::array::from_fn(|j| looks[j].map(|l| (w, if l == looks[now].unwrap() { from.clone() } else if j == end { to.clone() } else { Vec::new() })));
            let [a0, a1, a2] = all[now].scene.sprite(g.first);
            let bank = 256 + if a0 & 0x2000 != 0 { 0 } else { (a2 as usize >> 12) * 16 };
            let colors = &all[now].scene.pals[0];
            let color = |p: u8| { let c = (bank + p as usize) * 2; u16::from_le_bytes([colors[c], colors[c + 1]]) };
            let Some(mut d) = self.between(&steps, now, ahead, phase, scale, color) else { continue };
            let x = if a1 & 511 >= 404 { (a1 & 511) - 512 } else { a1 & 511 };
            let y = if (a0 & 255) + SIZES[a0 as usize >> 14][a1 as usize >> 14].1 > 256 { (a0 & 255) - 256 } else { a0 & 255 };
            d.origin = [corner[0] - x, corner[1] - y];
            // The first sprite shows it all, and the others nothing
            for o in &mut drawings[g.first..g.first + g.count] { *o = Some(Drawing::still(Vec::new(), 1)) }
            drawings[g.first] = Some(d);
        }
    }

    fn moves(&self, now: usize, ahead: usize, phase: f32, scale: usize) -> Moves {
        let all = &self.frames;
        let current = &all[now].scene;
        // Windows set line by line, with a shape of their own, against plain rectangles. And those with a line that jumps:
        // shortcut: they stay at 60 images per second, until edges that are almost horizontal can move vertically
        let edges = |j: usize, i: usize| all[j].scene.lines.iter().map(move |r| r.io[0x20 + i]);
        let windows: [_; 4] = std::array::from_fn(|i| {
            let shaped = (now..=now + ahead).any(|j| edges(j, i).any(|e| Some(e) != edges(j, i).next()));
            let far = |(a, b): (u16, u16)| (a >> 8).abs_diff(b >> 8).max((a & 255).abs_diff(b & 255)) > 64;
            let jumps = (now..now + ahead).any(|j| edges(j, i).zip(edges(j + 1, i)).any(far));
            (shaped, jumps)
        });
        let walk = self.walk();
        let mut lines: Vec<Line> = Vec::with_capacity(H);
        for y in 0..H {
            let mut regs = current.lines[y].clone();
            let layout = |r: &Regs| r.io[0] & 0xF07;
            let known = |j: usize| all.get(j).map(|f| &f.scene.lines[y]).filter(|r| layout(r) == layout(&regs));
            let known: [Option<&Regs>; KEEP] = std::array::from_fn(known);
            let mut scroll = [[0; 2]; 4];
            for bg in (0..4).filter(|bg| regs.io[0] & 7 < 2 && regs.io[0] >> (8 + bg) & 1 != 0) {
                for k in 0..2 {
                    // 256: the size of the smallest map
                    let mut at = known.map(|r| r.map(|r| r.io[8 + bg * 2 + k] as i32 & 255));
                    // A line that scrolls on its own keeps its distance to the map
                    if let Some((_, walk)) = walk.as_ref().filter(|w| w.0 >> bg & 1 != 0) { for j in 0..KEEP { at[j] = at[j].zip(walk.get(j)).map(|(v, w)| (v + w[k]).rem_euclid(256)) } }
                    scroll[bg][k] = offset(&at, now, ahead, phase, 256, scale);
                }
            }
            let fade = known.map(|r| r.map(|r| [r.io[0x28] as i32, (r.io[0x2A] & 31).min(16) as i32, (r.io[0x29] & 31).min(16) as i32, (r.io[0x29] >> 8 & 31).min(16) as i32]));
            if let Some((end, part)) = progress(&fade, now, ahead, phase, SLOWEST) {
                let (a, b) = (fade[now].unwrap(), fade[end].unwrap());
                if a[0] == b[0] && (1..4).all(|k| a[k].abs_diff(b[k]) <= 4) {
                    let [_, y, front, back] = std::array::from_fn(|k| (a[k] + ((b[k] - a[k]) as f32 * part).round() as i32) as u16);
                    (regs.io[0x2A], regs.io[0x29]) = (y, front | back << 8);
                }
            }
            let windows = std::array::from_fn(|i| {
                let (shaped, jumps) = windows[i];
                if jumps { return [0; 2] }
                let on = |r: &&Regs| r.io[0] >> (13 + i % 2) & 1 != 0;
                let at = known.map(|r| r.filter(on).map(|r| [r.io[0x20 + i] as i32 >> 8, r.io[0x20 + i] as i32 & 255]));
                let Some((end, part)) = progress(&at, now, ahead, phase, SLOWEST) else { return [0; 2] };
                let (a, b) = (at[now].unwrap(), at[end].unwrap());
                // A rectangle that opens somewhere else, or a window that turns inside out, does not move
                let empty = |w: [i32; 2]| w[0] == w[1];
                let elsewhere = empty(a) && (b[0] > a[0] || b[1] < a[0]);
                if (a[0] > a[1]) != (b[0] > b[1]) || !shaped && elsewhere { return [0; 2] }
                [0, 1].map(|k| ((b[k] - a[k]) as f32 * part * scale as f32).round() as i32)
            });
            let mut moved = Vec::new();
            for bg in (0..2).filter(|_| regs.io[0] & 7 != 0) { // position and matrix move together
                let at = known.map(|r| r.map(|r| {
                    let m = |i: usize| r.io[0x10 + bg * 8 + i] as i16 as i32;
                    [r.affine[bg][0], r.affine[bg][1], m(0), m(1), m(2), m(3)]
                }));
                let Some((end, part)) = progress(&at, now, ahead, phase, SLOWEST) else { continue };
                let (a, b) = (at[now].unwrap(), at[end].unwrap());
                if (0..6).any(|i| a[i].abs_diff(b[i]) > if i < 2 { 64 << 8 } else { 64 }) { continue }
                moved.push((bg, std::array::from_fn::<i32, 6, _>(|i| a[i] + ((b[i] - a[i]) as f32 * part) as i32)));
            }
            for (bg, v) in moved {
                regs.affine[bg] = [v[0], v[1]];
                for i in 0..4 { regs.io[0x10 + bg * 8 + i] = v[2 + i] as u16 }
            }
            lines.push(Line { regs, scroll, step: [[0; 4]; 2], windows });
        }
        for y in 0..H {
            for bg in 0..2 {
                let at = |r: &Regs| [r.affine[bg][0], r.affine[bg][1], r.io[0x10 + bg * 8] as i16 as i32, r.io[0x12 + bg * 8] as i16 as i32];
                let a = at(&lines[y].regs);
                let Some(next) = lines.get(y + 1) else { continue };
                let b = at(&next.regs);
                let d: [i32; 4] = std::array::from_fn(|i| b[i] - a[i]);
                // More than that, another picture starts on the next line
                if d[0].abs().max(d[1].abs()) <= 16 << 8 && d[2].abs().max(d[3].abs()) <= 64 { lines[y].step[bg] = d }
            }
        }
        let people: Vec<[i32; 2]> = current.field.iter().flat_map(|f| &f.people).map(|p| {
            let known: [_; KEEP] = std::array::from_fn(|j| all.get(j)?.scene.field.as_ref()?.people.iter().find(|q| q.id == p.id));
            [offset(&known.map(|q| q.map(|q| q.x)), now, ahead, phase, 1024, scale), offset(&known.map(|q| q.map(|q| q.y)), now, ahead, phase, 1024, scale)]
        }).collect();
        let pal = self.colors(now, ahead, phase);
        let near = now.saturating_sub(ahead)..=now + ahead;
        let mut drawings = [Vec::new(), Vec::new()];
        let mut together = [false; 128]; // these are drawn below, with the rest of their character
        for g in all[now].groups.iter().filter(|g| g.count > 1) { together[g.first..g.first + g.count].fill(true) }
        drawings[1].extend(current.field.iter().flat_map(|f| &f.people).map(|p| {
            if p.shown || p.w * p.h > 32 * 32 { return None }
            let at: [_; KEEP] = std::array::from_fn(|j| {
                let q = all.get(j).filter(|_| near.contains(&j))?.scene.field.as_ref()?.people.iter().find(|q| q.id == p.id && (q.w, q.h) == (p.w, p.h))?;
                Some((q.w, q.pixels()))
            });
            self.between(&at, now, ahead, phase, scale, |i| p.color(i).unwrap_or(0))
        }));
        let mut poses = std::array::from_fn(|i| {
            let mut slot = [None; KEEP];
            slot[now] = Some(i);
            for j in now + 1..all.len() { slot[j] = slot[j - 1].and_then(|s: usize| all[j - 1].next[s]).map(|s| s as usize) }
            for j in (0..now).rev() { slot[j] = slot[j + 1].and_then(|s: usize| all[j + 1].prev[s]).map(|s| s as usize) }
            let coord = |k: usize, mask: i32| std::array::from_fn(|j| slot[j].map(|s| all[j].scene.sprite(s)[k] & mask));
            let at: [_; KEEP] = std::array::from_fn(|j| slot[j].filter(|_| near.contains(&j) && !together[i]).and_then(|s| all[j].scene.drawing(s)));
            let a = current.sprite(i);
            let bank = 256 + if a[0] & 0x2000 != 0 { 0 } else { (a[2] as usize >> 12) * 16 };
            let colors = &current.pals[0];
            drawings[0].push(self.between(&at, now, ahead, phase, scale, |p| {
                let c = (bank + p as usize) * 2;
                u16::from_le_bytes([colors[c], colors[c + 1]])
            }));
            let mut matrix = current.matrix(i);
            if current.sprite(i)[0] & 0x100 != 0 {
                let at: [_; KEEP] = std::array::from_fn(|j| slot[j].map(|s| all[j].scene.matrix(s)));
                if let Some((end, part)) = progress(&at, now, ahead, phase, SLOWEST) {
                    let b = at[end].unwrap();
                    if (0..4).all(|k| matrix[k].abs_diff(b[k]) <= 64) {
                        matrix = std::array::from_fn(|k| matrix[k] + ((b[k] - matrix[k]) as f32 * part) as i32);
                    }
                }
            }
            let mut shift = [offset(&coord(1, 511), now, ahead, phase, 512, scale), offset(&coord(0, 255), now, ahead, phase, 256, scale)];
            // A character about to leave the original screen has no sprite in the next frame, but goes on in the margin
            if let Some(field) = current.field.as_ref().filter(|_| slot[now + 1].is_none()) {
                let [y, x, _] = current.sprite(i);
                let same = |p: &Person| p.shown && (p.x ^ x) & 511 == 0 && (p.y ^ y) & 255 == 0;
                if let Some(k) = field.people.iter().position(same) { shift = people[k] }
            }
            Pose { shift, matrix }
        });
        self.whole(now, ahead, phase, scale, &mut poses, &mut drawings[0]);
        Moves { lines, poses, people, pal, drawings, tiles: self.tiles(now, ahead, phase, scale) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One 8x8 white sprite, tile 0, on a black screen, and as many scenes as positions.
    fn play(xs: &[(usize, u8)]) -> Smoother {
        let mut vram = vec![0; 0x18000];
        vram[0x10000..0x10020].fill(0x11);
        let mut pal = [0; 0x400];
        pal[0x202..0x204].copy_from_slice(&0x7FFFu16.to_le_bytes());
        let mut regs = Regs { io: [0; 0x2C], affine: [[0; 2]; 2] };
        regs.io[0] = 0x1000;
        let mut s = Smoother::default();
        for &(slot, x) in xs {
            let mut oam = [0; 0x400];
            for i in 0..128 { oam[i * 8 + 1] = 2 } // hidden
            oam[slot * 8 + 1] = 0;
            oam[slot * 8 + 2] = x;
            let mut scene = Scene::default();
            for y in 0..H { scene.capture(y, &regs, &vram, &pal, &oam, &None, &mut false) }
            let fb = scene.draw(None, 240, 1);
            s.push(&scene, &fb, 240);
        }
        s
    }
    /// Left edge in quarters of a pixel.
    fn left(s: &mut Smoother, ahead: usize, phase: f32) -> usize { s.picture(ahead, phase, 4).unwrap()[..960].iter().position(|c| *c == 0x7FFF).unwrap() }

    #[test]
    fn sprites_move_between_frames() {
        // 60 fps, less than a pixel at a time, even if the sprite changes slot
        let mut s = play(&[(0, 20), (0, 21), (5, 22)]);
        assert_eq!([0.0, 0.25, 0.5, 0.75].map(|p| left(&mut s, 1, p)), [84, 85, 86, 87]);
        // 30 fps: constant speed over both frames
        let mut s = play(&[(0, 18), (0, 20), (0, 20), (0, 22), (0, 22)]);
        assert_eq!([left(&mut s, 3, 0.0), left(&mut s, 3, 0.5), left(&mut s, 2, 0.0), left(&mut s, 2, 0.5)], [80, 82, 84, 86]);
        // Teleportation
        assert_eq!(left(&mut play(&[(0, 20), (0, 20), (0, 120)]), 1, 0.5), 80);
    }

    #[test]
    fn characters_cut_in_another_way_stay_whole() {
        // 8x16, cut in two squares, then in a single sprite 2 pixels lower: only the cutting and the place change
        let mut vram = vec![0; 0x18000];
        vram[0x10000..0x10040].fill(0x11); // tiles 0 and 1 for the squares, then for the sprite
        let (mut pal, mut regs) = ([0; 0x400], Regs { io: [0; 0x2C], affine: [[0; 2]; 2] });
        pal[0x202..0x204].copy_from_slice(&0x7FFFu16.to_le_bytes());
        regs.io[0] = 0x1040;
        let mut s = Smoother::default();
        for sprites in [&[(0u16, 40u16, 0u16), (0, 48, 1)][..], &[(0x8000, 42, 0)], &[(0x8000, 42, 0)]] {
            let mut oam = [0; 0x400];
            for i in 0..128 { oam[i * 8 + 1] = 2 }
            for (i, (shape, y, tile)) in sprites.iter().enumerate() {
                for (k, v) in [shape | y, 50, *tile].into_iter().enumerate() { oam[i * 8 + k * 2..][..2].copy_from_slice(&v.to_le_bytes()) }
            }
            let mut scene = Scene::default();
            for y in 0..H { scene.capture(y, &regs, &vram, &pal, &oam, &None, &mut false) }
            let fb = scene.draw(None, 240, 1);
            s.push(&scene, &fb, 240);
        }
        let at = |s: &mut Smoother, phase: f32| -> Vec<usize> { let p = s.picture(2, phase, 2).unwrap(); (0..H * 2).filter(|y| p[y * 480 + 104] == 0x7FFF).collect() };
        assert_eq!((at(&mut s, 0.0), at(&mut s, 0.5)), ((80..112).collect(), (82..114).collect()));
    }

    /// The next drawing of a character made of several sprites is known some frames before it comes.
    #[test]
    fn characters_never_become_a_plain_square() {
        let (mut pal, mut regs) = ([0; 0x400], Regs { io: [0; 0x2C], affine: [[0; 2]; 2] });
        for c in 1..16 { pal[0x200 + c * 2..][..2].copy_from_slice(&if c == 1 { 0x7FFFu16 } else { 0x7BDE }.to_le_bytes()) } // the others look like it
        regs.io[0] = 0x1040;
        let mut s = Smoother::default();
        for f in 0..KEEP {
            // Two full squares, one above the other; in the last frame, the lower one loses a point
            let mut vram = vec![0; 0x18000];
            vram[0x10000..0x10040].fill(0x11);
            if f == KEEP - 1 { vram[0x1003C] = 0x10 }
            let mut oam = [0; 0x400];
            for i in 0..128 { oam[i * 8 + 1] = 2 }
            for (i, y) in [40u16, 48].into_iter().enumerate() {
                for (k, v) in [y, 50, i as u16].into_iter().enumerate() { oam[i * 8 + k * 2..][..2].copy_from_slice(&v.to_le_bytes()) }
            }
            let mut scene = Scene::default();
            for y in 0..H { scene.capture(y, &regs, &vram, &pal, &oam, &None, &mut false) }
            let fb = scene.draw(None, 240, 1);
            s.push(&scene, &fb, 240);
        }
        for ahead in 1..=4 {
            let white = s.picture(ahead, 0.5, 1).unwrap().iter().filter(|c| **c == 0x7FFF).count();
            assert!(white >= 127, "{white} points left, {ahead} frames ahead");
        }
    }

    #[test]
    fn windows_move_line_by_line() {
        let mut s = play(&[(0, 20), (0, 20), (0, 20)]);
        let set = |s: &mut Smoother, i: usize, f: fn(usize) -> u16| for (y, l) in s.frames[i].scene.lines.iter_mut().enumerate() {
            (l.io[0], l.io[0x20]) = (0x3000, f(y));
        };
        let edge = |s: &Smoother, y: usize| s.moves(0, 1, 0.5, 4).lines[y].windows[0];
        set(&mut s, 0, |y| y as u16); // from 0 to y
        set(&mut s, 1, |y| y as u16 + 8);
        assert_eq!((edge(&s, 0), edge(&s, 100)), ([0, 16], [0, 16]));
        for l in &mut s.frames[0].scene.lines { l.io[0] = 0 } // a window that has just been turned on
        assert_eq!(edge(&s, 100), [0, 0]);
        for l in &mut s.frames[0].scene.lines { l.io[0] = 0x3000 }
        set(&mut s, 1, |y| if y == 50 { 240 } else { y as u16 + 8 }); // one line jumps: nothing moves
        assert_eq!(edge(&s, 100), [0, 0]);
    }

    #[test]
    fn drawings_have_steps_in_between() {
        // A square that goes 2 pixels to the right
        let square = |x0: i32| -> Vec<u8> { (0..256).map(|i| (((x0..x0 + 6).contains(&(i % 16))) && (4..10).contains(&(i / 16))) as u8).collect() };
        let (a, b) = (square(3), square(5));
        let moves = alike(&a, &b, 16, 0, |_| 0x7FFF).unwrap();
        let moves = Arc::new(moves);
        let at = |t: f32| -> Vec<u8> { let d = Drawing::new(&a, &b, 16, moves.clone(), t, 1); (0..256).map(|i| d.pixel(i % 16, i / 16, 1)).collect() };
        assert_eq!((at(0.0), at(1.0)), (a.clone(), b.clone()));
        let half = at(0.5);
        assert_eq!(half[7 * 16..8 * 16], square(4)[7 * 16..8 * 16]);
        // In the dark, colors do not tell anything
        assert_eq!(alike(&a, &b, 16, 0, |_| 0).unwrap()[7 * 16 + 8], (2, 0));
        assert!(alike(&a, &[2; 256], 16, 0, |p| if p == 2 { 0x1F } else { 0x7FFF }).is_none());
    }

    #[test]
    fn looping_tiles_move_all_the_time() {
        // A bar that swings by 2 pixels every 16 frames, in the first tile of the screen; it may stop
        let play = |frames: usize, stop: usize| {
            let mut s = Smoother::default();
            let mut pal = [0; 0x400];
            pal[2..4].copy_from_slice(&0x7FFFu16.to_le_bytes());
            let mut regs = Regs { io: [0; 0x2C], affine: [[0; 2]; 2] };
            (regs.io[0], regs.io[4]) = (0x100, 0x100); // map at 0x800
            for f in 0..frames {
                let mut vram = vec![0; 0x18000];
                vram[0x800] = 1;
                for row in vram[32..64].chunks_mut(4) { row.copy_from_slice(if f.min(stop) / 16 % 2 == 0 { &[0, 0x11, 0, 0] } else { &[0, 0, 0x11, 0] }) }
                let mut scene = Scene::default();
                for y in 0..H { scene.capture(y, &regs, &vram, &pal, &[0; 0x400], &None, &mut false) }
                let fb = scene.draw(None, 240, 1);
                s.push(&scene, &fb, 240);
            }
            s
        };
        // Frame 200 is the middle of a step from the 3rd pixel to the 5th one, or back; edges in quarters of a pixel
        let edge = |s: &mut Smoother, phase: f32| s.picture(3, phase, 4).unwrap()[16 * 960..17 * 960].iter().position(|c| *c == 0x7FFF).unwrap();
        let mut at: Vec<usize> = (194..208).map(|now| edge(&mut play(now + 4, 999), 0.0)).collect();
        assert_eq!((at[0], at[6]), (9, 12));
        at.dedup();
        assert_eq!(at, [9, 10, 11, 12, 13, 14, 15, 16]);
        // Not learned yet: as the game does
        assert_eq!(edge(&mut play(28, 999), 0.0), 16);
        // Stopped: back to what the game shows
        assert_eq!(edge(&mut play(222, 197), 0.0), 8);
        // A text that comes back at the same pace, but with something else in between, is no loop
        let mut l = Loop::default();
        for i in 0..40u8 { l.learn(vec![0], 20, &[1]); l.learn(vec![1], 30, &[0]); if i % 3 == 2 { l.learn(vec![0], 20, &[i + 2]); l.learn(vec![i + 2], 30, &[0]) } }
        assert!(l.next.is_empty());
    }

    #[test]
    fn water_slides_and_its_banks_stay() {
        // Reflections 2 or 3 pixels wide go left and down, 2 pixels at a time; a bank on the left has its own drawing
        let turn: Vec<Vec<u8>> = (0..8).map(|k| (0..24 * 24).map(|i| {
            let (x, y) = (i % 24, i / 24);
            if x < 4 { 7 + (y % 2) as u8 } else { 1 + ((x + y * 3 + 32 - k * 4) % 16 < 2 + k % 2) as u8 }
        }).collect()).collect();
        let (moves, family) = drift(&turn, 24).unwrap();
        assert_eq!((moves[0], family[1] == family[2], family[1] == family[7]), ((0, 0), true, false));
        let v = moves[12 * 24 + 12];
        assert!((v.0 as i32 + v.1 as i32 * 3 - 4) % 16 == 0 && moves.iter().enumerate().all(|(i, m)| (*m == v) == (i % 24 >= 4)));
        // A flower swings and comes back: that is no slide
        let swing: Vec<Vec<u8>> = [0, 1, 2, 1].iter().map(|k| (0..24 * 24).map(|i| (i % 24 / 4 == 2 + (i / 24 % 8 < 4) as usize * k) as u8).collect()).collect();
        assert!(drift(&swing, 24).is_none());
    }

    #[test]
    fn fades_have_steps_in_between() {
        let mut s = play(&[(0, 20), (0, 20), (0, 20)]);
        let white = |s: &mut Smoother, i: usize, c: u16| s.frames[i].scene.pals[0][0x202..0x204].copy_from_slice(&c.to_le_bytes());
        let color = |s: &Smoother| s.colors(0, 1, 0.5).map(|p| u16::from_le_bytes([p[0x202], p[0x203]]));
        for (i, c) in [(0, 31), (1, 27), (2, 23)] { white(&mut s, i, c) }
        assert_eq!(color(&s), Some(29));
        white(&mut s, 1, 5); // another color, not a fade
        assert_eq!(color(&s), Some(31));
    }

    #[test]
    fn scrolling_goes_on_when_the_map_is_drawn_again() {
        let mut at = [None; KEEP];
        for (o, v) in at.iter_mut().zip([5, 6, 7, 0, 1]) { *o = Some(v) }
        assert_eq!(offset(&at, 2, 1, 0.5, 256, 4), 2);
        assert_eq!(offset(&at, 3, 1, 0.5, 256, 4), 2);
    }
}
