//! 3D scenes, made from what any game sends to the screen: tiles, layers, sprites and priorities. Nothing here knows a game.
//! What stands up is guessed. Seen from above, `show.frag` only lights the picture of the game with it; `stage.frag` draws
//! the others.
use crate::{field::{AROUND, AROUND_AT}, ppu::{obj_pixel, H, SIZES}, smooth::{Moves, Scene}};
use std::{collections::{HashMap, HashSet}, sync::Arc, thread::JoinHandle, time::Instant};

/// Part of the world that is sent to the card, in tiles, and where the original screen is in it.
const W: i32 = 80;
const D: i32 = 48;
const LEFT: i32 = 25;
const TOP: i32 = 24;
const OPAQUE: u32 = 1 << 15;
const UNKNOWN: u32 = u32::MAX; // outside of the room
const LONGEST: usize = 16; // shadow, in pixels
const DEEP: usize = 48; // pixels of water that show what stands behind
const CUT: i32 = 40; // a longer jump of the camera is another place, in pixels

/// What the card needs, one after the other: 32 words, the terrain, and what changes with each picture.
pub(crate) struct Model { pub head: [u32; HEAD], pub terrain: Arc<Vec<u32>>, pub rest: Vec<u32> }
const HEAD: usize = 32;
impl Model {
    /// It only lights the picture of the game; the others replace it.
    pub(crate) fn lights(&self) -> bool { self.head[0] == 0 }
    pub(crate) fn len(&self) -> usize { HEAD + self.terrain.len() + self.rest.len() }
}

/// What was seen of the world so far, kept while the camera moves.
/// `walked`: drawings under the feet of the character in the middle of the screen, so of the ground.
#[derive(Default)]
pub(crate) struct Stage { cells: HashMap<(i32, i32), [u16; 4]>, at: [i32; 2], scroll: [i32; 2], map: Option<[i32; 2]>, layers: Vec<usize>, memory: Memory, maps: bool, walked: HashSet<[u16; 4]>,
    /// When the clouds left.
    since: Option<Instant>,
    last: Option<Last>, asked: Option<Input>, job: Option<JoinHandle<(Last, Memory)>>,
    /// Never show the terrain of a moment before: for tests.
    pub wait: bool }

/// What was decided, to decide the same when the camera moves: a shadow must not come and go. `flat` is for each drawing, with
/// the contrast of the palette at that time since a fade hides everything, `stands` for each place. `contrast`: of
/// the last terrain that was not a fade.
#[derive(Default)]
struct Memory { flat: HashMap<[u16; 4], (i32, bool)>, stands: HashMap<(i32, i32), ([u16; 4], bool)>, contrast: i32, open: bool, last: Option<Last> }

/// The last terrain: the first words of the model, and what follows them.
#[derive(Clone)]
struct Last { first: [i32; 2], head: [u32; HEAD], words: Arc<Vec<u32>> }

/// What a terrain is made from. Most pictures only move the camera and the sprites.
#[derive(Clone, PartialEq)]
struct Input { vram: Vec<u8>, pal: [u8; 0x400], io: [u16; 8], first: [i32; 2], layers: Vec<usize>, high: Vec<bool>, side: bool, map: bool, open: Option<bool>, cells: Vec<Option<[u16; 4]>>, walked: HashSet<[u16; 4]> }

fn luma(c: u32) -> i32 { ((c & 31) * 3 + (c >> 5 & 31) * 6 + (c >> 10 & 31)) as i32 } // 0 to 310

impl Stage {
    pub(crate) fn build(&mut self, scene: &Scene, moves: &Moves, scale: usize) -> Option<Model> {
        let io = &scene.lines.get(H / 2)?.io;
        if io[0] & 0x80 != 0 { return None }
        match io[0] & 7 { 0 => self.top(scene, moves, scale), 1 | 2 => self.track(scene, moves, scale), _ => None }
    }

    /// Color of a point of a tile of a text background, 0 if transparent.
    fn pixel(vram: &[u8], pal: &[u8; 0x400], c: usize, e: usize, x: i32, y: i32) -> u32 {
        let px = if e & 0x400 != 0 { 7 - x } else { x } as usize;
        let py = if e & 0x800 != 0 { 7 - y } else { y } as usize;
        let base = (c >> 2 & 3) * 0x4000;
        let deep = c & 0x80 != 0;
        let at = base + (e & 0x3FF) * (32 << deep as usize) + if deep { py * 8 + px } else { py * 4 + px / 2 };
        if at >= 0x10000 { return 0 }
        let p = if deep { vram[at] as usize } else { vram[at] as usize >> ((px & 1) * 4) & 15 };
        if p == 0 { return 0 }
        let i = if deep { p } else { (e >> 12) * 16 + p };
        OPAQUE | (u16::from_le_bytes([pal[i * 2], pal[i * 2 + 1]]) & 0x7FFF) as u32
    }

    /// Seen from above: the ground lies flat, trees, houses and characters stand on it.
    fn top(&mut self, scene: &Scene, moves: &Moves, scale: usize) -> Option<Model> {
        let line = &moves.lines[H / 2];
        let io = &scene.lines[H / 2].io;
        // The world is on the layers that scroll together; those in front of everything are information
        let on: Vec<usize> = (0..4).filter(|b| io[0] >> (8 + b) & 1 != 0 && io[4 + b] & 3 != 0).collect();
        let scroll = |b: usize| [io[8 + b * 2] as i32 & 511, io[9 + b * 2] as i32 & 511];
        let lead = *on.iter().max_by_key(|b| on.iter().filter(|o| scroll(**o) == scroll(**b)).count())?;
        let mut layers: Vec<usize> = on.iter().copied().filter(|b| scroll(*b) == scroll(lead)).collect();
        layers.sort_by_key(|b| (io[4 + b] & 3, *b));
        // Something far away that scrolls at its own pace: the game is seen from the side
        let behind: u8 = on.iter().filter(|b| !layers.contains(b) && io[4 + **b] & 3 > io[4 + layers[0]] & 3).map(|b| 1 << b).sum();
        // A game whose maps are known only shows menus and fights without them
        self.maps |= scene.field.is_some();
        if self.maps && scene.field.is_none() { return None }
        let side = behind != 0 && scene.field.is_none();
        if !side && (layers.len() < 2 || scene.field.is_none() && scroll(lead) == [0; 2]) { return None }

        let now = scroll(lead);
        let map = scene.field.as_ref().map(|f| f.at);
        let by = moved(self.scroll, now, self.map, map);
        self.map = map;
        if by.iter().any(|d| d.abs() > CUT) || layers != self.layers { (self.at, self.layers) = (now, layers.clone()); self.forget() }
        else { self.at = [self.at[0] + by[0], self.at[1] + by[1]] }
        self.scroll = now;
        let origin = self.at.map(|v| v.div_euclid(8));

        // The layers just seen, and what the game has around them
        let mut seen: Vec<((i32, i32), [u16; 4])> = Vec::new();
        match scene.field.as_ref().filter(|f| !f.around.is_empty()) {
            Some(f) => {
                let left = [f.scroll.0 - now[0], f.scroll.1 - now[1]].map(|v| (v + 256).rem_euclid(512) - 256);
                let first = [(self.at[0] + left[0]).div_euclid(8) + AROUND_AT.0, (self.at[1] + left[1]).div_euclid(8) + AROUND_AT.1];
                for (i, t) in f.around.iter().enumerate() {
                    // Nothing on every layer is outside of the room
                    if t.0 == [0; 3] { continue }
                    // A map has no background 0: its place tells where one cannot walk
                    let e = std::array::from_fn(|b| if b == 0 { t.1 as u16 } else if layers.contains(&b) && f.covers(b) { t.0[b - 1] } else { 0 });
                    seen.push(((first[0] + i as i32 % AROUND.0, first[1] + i as i32 / AROUND.0), e));
                }
            }
            None => for y in 0..21 { for x in 0..31 {
                let e = std::array::from_fn(|b| if layers.contains(&b) { scene.cell(b, now[0].div_euclid(8) + x, now[1].div_euclid(8) + y) as u16 } else { 0 });
                seen.push(((origin[0] + x, origin[1] + y), e));
            } },
        }
        if seen.iter().filter(|(p, e)| self.cells.get(p).is_some_and(|o| o != e)).count() * 3 > seen.len() { self.forget() }
        if self.cells.len() > 200_000 { self.cells.clear() }
        self.cells.extend(seen);

        // Sprites are between two layers: the first ones hide them, so they are high
        let mut prios = [0; 4];
        for i in 0..128 { let [a0, _, a2] = scene.sprite(i); if a0 & 0x300 != 0x200 && (a0 & 255) < 160 { prios[a2 as usize >> 10 & 3] += 1 } }
        let depth = (1..4).max_by_key(|p| prios[*p]).filter(|p| prios[*p] > 0).unwrap_or(2) as u16;
        let high: Vec<bool> = layers.iter().map(|b| io[4 + b] & 3 < depth).collect();

        let pal = moves.pal.as_ref().unwrap_or(&scene.pals[scene.pal_of[H / 2]]);
        let first = [origin[0] - LEFT, origin[1] - TOP];
        let s = scale as f32;
        if !side { self.walk(scene) }
        let input = Input { vram: scene.vram[..0x10000].to_vec(), pal: *pal, io: std::array::from_fn(|k| io[k]), first, high, side, map: scene.field.is_some(), open: scene.field.as_ref().and_then(|f| f.open), walked: self.walked.clone(),
            cells: (0..W * D).map(|i| self.cells.get(&(first[0] + i % W, first[1] + i / W)).copied()).collect(), layers };
        // The terrain is made aside: until it is ready, the last one serves, unless this is another place
        if self.job.as_ref().is_some_and(|j| self.wait || self.last.is_none() || j.is_finished()) { self.finish() }
        if self.job.is_none() && self.asked.as_ref() != Some(&input) {
            self.asked = Some(input.clone());
            let mut memory = std::mem::take(&mut self.memory);
            self.job = Some(std::thread::spawn(move || { let words = terrain(&input, &mut memory); (words, memory) }));
            if self.wait || self.last.is_none() { self.finish() }
        }
        let last = self.last.as_ref()?;
        let (mut head, terrain, mut rest) = (last.head, last.words.clone(), Vec::new());
        let eye = [0, 1].map(|k| (self.at[k] - last.first[k] * 8) as f32 + line.scroll[lead][k] as f32 / s);
        let base = (HEAD + terrain.len()) as u32;
        let far = if side { base + put(&mut rest, &picture(scene, behind, 0)) } else { 0 };
        let (sprites, count) = self.sprites(scene, moves, s, eye, &mut rest, false, base);
        let ui = if side { base + put(&mut rest, &picture(scene, info_layers(io), 1)) } else { 0 };
        for (k, v) in [(4, base + sprites), (5, count), (6, ui), (7, eye[0].to_bits()), (8, eye[1].to_bits()), (9, fade(scene).to_bits())] { head[k] = v }
        if side { head[1] = far }
        // Clouds are fixed to the world, and the wind takes them away
        let wind = if self.wait { 0.0 } else { self.since.get_or_insert_with(Instant::now).elapsed().as_secs_f32() };
        for (k, v) in [(12, last.first[0] as f32 * 8.0), (13, last.first[1] as f32 * 8.0), (14, wind)] { head[k] = v.to_bits() }
        Some(Model { head, terrain, rest })
    }

    /// Another place: nothing of the last one can serve.
    fn forget(&mut self) {
        if let Some(j) = self.job.take() { j.join().expect("terrain"); }
        self.cells.clear(); self.memory = Memory::default(); self.walked.clear();
        (self.last, self.asked) = (None, None);
    }
    fn finish(&mut self) {
        if let Some(j) = self.job.take() { let (last, memory) = j.join().expect("terrain"); (self.last, self.memory) = (Some(last), memory) }
    }

    /// Looks where the character stands.
    fn walk(&mut self, scene: &Scene) {
        let feet = (0..128).filter_map(|i| {
            let [a0, a1, a2] = scene.sprite(i);
            let (w, h) = box_of(a0, a1);
            if a0 & 0x300 == 0x200 || a0 >> 14 == 3 || a2 >> 10 & 3 == 0 || w < 16 || h < 16 || w > 32 { return None }
            let (x, y) = ((a1 & 511) + w / 2, (a0 & 255) + h);
            let far = (x - 120).abs() + (y - 88).abs();
            (far < 24).then_some((far, x, y))
        }).min();
        let Some((_, x, y)) = feet else { return };
        for (dx, dy) in [(-4, -3), (4, -3), (-4, -11), (4, -11)] {
            let at = ((self.at[0] + x + dx).div_euclid(8), (self.at[1] + y + dy).div_euclid(8));
            if let Some(e) = self.cells.get(&at) { self.walked.insert(*e); }
        }
    }

    /// Characters: groups of sprites that stand where their feet are. Each has 8 words, then their points.
    fn sprites(&self, scene: &Scene, moves: &Moves, s: f32, eye: [f32; 2], words: &mut Vec<u32>, nearest: bool, base: u32) -> (u32, u32) {
        let pal = moves.pal.as_ref().unwrap_or(&scene.pals[scene.pal_of[H / 2]]);
        let cnt = scene.lines[H / 2].io[0];
        // One picture for each group: sprites one after the other in the list, with the same priority, that are parts of one
        // drawing. Two characters side by side are not, or their shadows would jump when they meet
        struct Group { l: f32, t: f32, r: f32, b: f32, last: usize, prio: i32, slot: i32, all: Vec<usize> }
        let mut groups: Vec<Group> = Vec::new();
        for i in 0..128 {
            let [a0, a1, a2] = scene.sprite(i);
            if cnt & 0x1000 == 0 || a0 & 0x300 == 0x200 || a0 >> 14 == 3 || a0 >> 10 & 3 == 2 || a2 >> 10 & 3 == 0 && !nearest { continue }
            // Upside down, it is a reflection that the game draws itself
            if if a0 & 0x100 != 0 { moves.poses[i].matrix[3] < 0 } else { a1 & 0x2000 != 0 } { continue }
            let (w, h) = box_of(a0, a1);
            let y = if (a0 & 255) + h > 256 { (a0 & 255) - 256 } else { a0 & 255 };
            let x = if a1 & 511 >= 404 { (a1 & 511) - 512 } else { a1 & 511 };
            if y >= H as i32 { continue }
            let (x, y) = (x as f32 + moves.poses[i].shift[0] as f32 / s, y as f32 + moves.poses[i].shift[1] as f32 / s);
            let (r, b, prio) = (x + w as f32, y + h as f32, a2 >> 10 & 3);
            let one = |g: &Group| {
                let (across, down) = (r.min(g.r) - x.max(g.l), b.min(g.b) - y.max(g.t));
                let least = ((r - x) * (b - y)).min((g.r - g.l) * (g.b - g.t));
                across >= 0.0 && down >= 0.0 && (across * down > least * 0.75 || g.slot == a2 >> 12 && across >= 4.0 && down < 4.0)
            };
            if let Some(g) = groups.last_mut().filter(|g| g.last + 1 == i && g.prio == prio && one(g) && r.max(g.r) - x.min(g.l) <= 64.0) {
                (g.l, g.t, g.r, g.b, g.last) = (g.l.min(x), g.t.min(y), g.r.max(r), g.b.max(b), i);
                g.all.push(i);
            } else { groups.push(Group { l: x, t: y, r, b, last: i, prio, slot: a2 >> 12, all: vec![i] }) }
        }
        let list = words.len();
        words.resize(list + groups.len() * 8, 0);
        let mut n = 0;
        for g in &groups {
            let (w, h) = ((g.r - g.l).ceil() as i32, (g.b - g.t).ceil() as i32);
            let mut px = vec![0u32; (w * h) as usize];
            for &i in g.all.iter().rev() {
                let [a0, a1, a2] = scene.sprite(i);
                let (sw, sh) = SIZES[a0 as usize >> 14][a1 as usize >> 14];
                let (bw, bh) = box_of(a0, a1);
                let y = if (a0 & 255) + bh > 256 { (a0 & 255) - 256 } else { a0 & 255 };
                let x = if a1 & 511 >= 404 { (a1 & 511) - 512 } else { a1 & 511 };
                let (ox, oy) = ((x as f32 + moves.poses[i].shift[0] as f32 / s - g.l).round() as i32, (y as f32 + moves.poses[i].shift[1] as f32 / s - g.t).round() as i32);
                for v in 0..bh { for u in 0..bw {
                    let (tx, ty) = if a0 & 0x100 != 0 {
                        let m = moves.poses[i].matrix;
                        let (dx, dy) = (u - bw / 2, v - bh / 2);
                        ((m[0] * dx + m[1] * dy >> 8) + sw / 2, (m[2] * dx + m[3] * dy >> 8) + sh / 2)
                    } else { (if a1 & 0x1000 != 0 { sw - 1 - u } else { u }, if a1 & 0x2000 != 0 { sh - 1 - v } else { v }) };
                    if tx < 0 || ty < 0 || tx >= sw || ty >= sh { continue }
                    let p = obj_pixel(&scene.vram, cnt, a0 as usize, a2 as usize, sw as usize, tx as usize, ty as usize);
                    let (x, y) = (ox + u, oy + v);
                    if p == 0 || x < 0 || y < 0 || x >= w || y >= h { continue }
                    let k = 512 + (if a0 & 0x2000 != 0 { p } else { (a2 as usize >> 12) * 16 + p }) * 2;
                    px[(y * w + x) as usize] = OPAQUE | (u16::from_le_bytes([pal[k], pal[k + 1]]) & 0x7FFF) as u32;
                } }
            }
            let Some(foot) = (0..h).rev().find(|y| (0..w).any(|x| px[(y * w + x) as usize] != 0)) else { continue };
            let head = [(g.l + eye[0]).to_bits(), (g.t + foot as f32 + 1.0 + eye[1]).to_bits(), w as u32, foot as u32 + 1, base + words.len() as u32, 0, 0, 0];
            words[list + n * 8..][..8].copy_from_slice(&head);
            words.extend_from_slice(&px[..((foot + 1) * w) as usize]);
            n += 1;
        }
        (list as u32, n as u32)
    }

    /// A floor turned by the card of the console, line by line: where its camera was is found again.
    fn track(&mut self, scene: &Scene, moves: &Moves, scale: usize) -> Option<Model> {
        let io = &scene.lines[H / 2].io;
        if io[0] & 0x400 == 0 { return None }
        // For each line: what a pixel is worth on the map, and the point in the middle
        let lines: Vec<(f64, f64, [f64; 2], [f64; 2])> = (0..H).filter(|y| scene.lines[*y].io[0] & 0x407 == io[0] & 0x407).filter_map(|y| {
            let r = &moves.lines[y].regs;
            let step = [0x10, 0x12].map(|k| r.io[k] as i16 as f64 / 256.0);
            let size = step[0].hypot(step[1]);
            (size > 1e-3).then(|| (y as f64, size, [0, 1].map(|k| r.affine[0][k] as f64 / 256.0 + step[k] * 120.0), step.map(|v| v / size)))
        }).collect();
        // The lines of the floor: further and further from the bottom
        let mut floor: Vec<_> = Vec::new();
        for l in lines.iter().rev() {
            if floor.last().is_some_and(|p: &&(f64, f64, [f64; 2], [f64; 2])| l.1 < p.1 * 0.999 || p.0 - l.0 > 2.0 || l.3[0] * p.3[0] + l.3[1] * p.3[1] < 0.99) { break }
            floor.push(l);
        }
        if floor.len() < 24 || floor.last()?.1 < floor[0].1 * 1.5 { return None }
        let fit = |v: &[(f64, f64)]| {
            let n = v.len() as f64;
            let (mx, my) = (v.iter().map(|p| p.0).sum::<f64>() / n, v.iter().map(|p| p.1).sum::<f64>() / n);
            let a = v.iter().map(|p| (p.0 - mx) * (p.1 - my)).sum::<f64>() / v.iter().map(|p| (p.0 - mx).powi(2)).sum::<f64>();
            (a, my - a * mx)
        };
        let (a, b) = fit(&floor.iter().map(|l| (l.0, 1.0 / l.1)).collect::<Vec<_>>());
        let (height, horizon) = (1.0 / a, -b / a);
        let across = floor[0].3;
        let ahead = [across[1], -across[0]];
        let along = |l: &(f64, f64, [f64; 2], [f64; 2])| l.2[0] * ahead[0] + l.2[1] * ahead[1];
        let (focal, back) = fit(&floor.iter().map(|l| (l.1, along(l))).collect::<Vec<_>>());
        let beside = floor.iter().map(|l| l.2[0] * across[0] + l.2[1] * across[1]).sum::<f64>() / floor.len() as f64;
        // shortcut: only cameras that look straight ahead, until a game turns its floor otherwise
        if !(height > 0.0 && focal > 20.0 && focal < 2000.0 && horizon > -200.0 && horizon < 150.0) { return None }
        let eye = [0, 1].map(|k| back * ahead[k] + beside * across[k]);

        let mut words = Vec::new();
        let above = &scene.lines[(floor.last().unwrap().0 as usize).saturating_sub(8)].io;
        let ui = info_layers(above) & !4;
        let sky = put(&mut words, &picture(scene, !ui & 15, 0));
        let ui = put(&mut words, &picture(scene, ui, 0));
        let video: Vec<u32> = scene.vram[..0x10000].chunks_exact(4).map(|c| u32::from_le_bytes(c.try_into().unwrap())).collect();
        let map = put(&mut words, &video);
        let pal = moves.pal.as_ref().unwrap_or(&scene.pals[scene.pal_of[H - 8]]);
        let colors: Vec<u32> = (0..256).map(|i| u16::from_le_bytes([pal[i * 2], pal[i * 2 + 1]]) as u32 & 0x7FFF).collect();
        let colors = put(&mut words, &colors);
        let (sprites, count) = self.sprites(scene, moves, scale as f32, [0.0; 2], &mut words, true, HEAD as u32);
        let f = |v: f64| (v as f32).to_bits();
        let base = HEAD as u32;
        let first = [2, base + sky, base + map, base + colors, base + sprites, count, base + ui, f(eye[0]), f(eye[1]), fade(scene).to_bits(), f(height), f(horizon), f(focal), f(ahead[0]), f(ahead[1]), scene.lines[H - 8].io[6] as u32];
        let mut head = [0; HEAD];
        head[..first.len()].copy_from_slice(&first);
        Some(Model { head, terrain: Arc::default(), rest: words })
    }
}

/// Groups of tiles that touch each other, without those of `no`.
fn areas(no: &[bool]) -> Vec<Vec<usize>> {
    let (mut met, mut out) = (no.to_vec(), Vec::new());
    for i in 0..no.len() {
        if met[i] { continue }
        let (mut all, mut k) = (vec![i], 0);
        met[i] = true;
        while k < all.len() {
            let (x, y) = (all[k] as i32 % W, all[k] as i32 / W);
            for (u, v) in [(x - 1, y), (x + 1, y), (x, y - 1), (x, y + 1)] {
                let j = (v * W + u) as usize;
                if u >= 0 && v >= 0 && u < W && v < D && !met[j] { met[j] = true; all.push(j) }
            }
            k += 1;
        }
        out.push(all);
    }
    out
}

/// How far the camera went. Games start their scroll again from 0 while walking, every 256 pixels (Pokémon) or 16 (Minish Cap): the
/// place on the map tells more, but it changes at once between two maps that touch.
pub(crate) fn moved(scroll: [i32; 2], now: [i32; 2], from: Option<[i32; 2]>, to: Option<[i32; 2]>) -> [i32; 2] {
    if let (Some(a), Some(b)) = (from, to) { let by = [b[0] - a[0], b[1] - a[1]]; if by.iter().all(|d| d.abs() <= CUT) { return by } }
    std::array::from_fn(|k| (now[k] - scroll[k] + 128).rem_euclid(256) - 128)
}

/// The part of the world around the screen, for the card.
fn terrain(input: &Input, memory: &mut Memory) -> Last {
    let Input { vram, pal, io, first, layers, high, side, map, open, cells, walked } = input;
    let done = |mut head: [u32; HEAD], words: Vec<u32>| { head[0] = *side as u32; Last { first: *first, head, words: Arc::new(words) } };
    let (w, d) = ((W * 8) as usize, (D * 8) as usize);
    let n = (W * D) as usize;
    let (mut color, mut from) = (vec![0u32; w * d], vec![255u8; w * d]);
    let (mut sig, mut solid, mut above, mut known) = (vec![[0u16; 4]; n], vec![false; n], vec![false; n], vec![false; n]);
    // Colors, on several processors: it is most of the work
    let rows = D as usize / 8;
    std::thread::scope(|t| for (part, (color, from)) in color.chunks_mut(rows * 8 * w).zip(from.chunks_mut(rows * 8 * w)).enumerate() { t.spawn(move || {
        for i in 0..color.len() / 64 {
            let (cx, cy) = (i as i32 % W, i as i32 / W);
            let Some(e) = &cells[i + part * rows * W as usize] else { continue };
            for p in 0..64 {
                let at = ((cy * 8 + p / 8) * W * 8 + cx * 8 + p % 8) as usize;
                for (k, &b) in layers.iter().enumerate().filter(|(_, b)| **b > 0 || !*map) {
                    let c = Stage::pixel(vram, pal, io[4 + b] as usize, e[b] as usize, p % 8, p / 8);
                    if c != 0 { (color[at], from[at]) = (c, k as u8); break }
                }
            }
        }
    }); });
    let lumas: Vec<i32> = pal[..512].chunks_exact(2).map(|c| luma(u16::from_le_bytes([c[0], c[1]]) as u32)).collect();
    let contrast = lumas.iter().map(|v| (v - lumas.iter().sum::<i32>() / 256).abs()).sum::<i32>();
    // A fade: what stands is the same as before
    if let Some(last) = memory.last.as_ref().filter(|l| !*side && l.first == *first && contrast * 10 < memory.contrast * 9) { return last.clone() }
    memory.contrast = contrast;
    let mut void = vec![false; n]; // black all around a room
    for i in 0..n {
        let (cx, cy) = (i as i32 % W, i as i32 / W);
        let Some(e) = &cells[i] else { continue };
        (sig[i], known[i]) = (*e, true);
        let at = |p: i32| ((cy * 8 + p / 8) * W * 8 + cx * 8 + p % 8) as usize;
        let l: [i32; 64] = std::array::from_fn(|p| luma(color[at(p as i32)]));
        above[i] = (0..64).filter(|p| from[at(*p)] != 255 && high[from[at(*p)] as usize]).count() > 6;
        void[i] = l.iter().all(|v| *v < 12);
        // Grass, paths, floors and water have soft drawings; what stands up has an outline
        let flat = memory.flat.entry(*e).or_insert((-1, true));
        if contrast > flat.0 {
            let mean = l.iter().sum::<i32>() / 64;
            let spread = l.iter().map(|v| (v - mean).abs()).sum::<i32>() / 64;
            let dark = l.iter().filter(|v| **v < mean - 60).count();
            *flat = (contrast, spread < 22 && dark < 6);
        }
        let flat = flat.1 || walked.contains(e);
        solid[i] = above[i] || if *map { e[0] != 0 } else { !flat };
    }

    let row = W as usize;
    let outlined = solid.clone();
    // Floors and carpets repeat every block, both ways
    if !*side && !*map {
        let same = |i: usize, by: usize| i >= by && sig[i - by] == sig[i] || i + by < n && sig[i + by] == sig[i];
        for i in 0..n { if solid[i] && !above[i] && (same(i, 1) || same(i, 2)) && (same(i, row) || same(i, 2 * row)) { solid[i] = false } }
    }
    // The ground is what is flat over a large area; a roof is not
    let (mut wide, mut trod) = (vec![false; n], vec![false; n]);
    let no: Vec<bool> = (0..n).map(|i| !known[i] || solid[i]).collect();
    for area in areas(&no) {
        let feet = area.iter().any(|j| walked.contains(&sig[*j]));
        if area.len() > 60 || feet || *map { for j in area { (wide[j], trod[j]) = (true, feet) } }
    }
    let mut counts = vec![0u32; 0x10000];
    for i in (0..n).filter(|i| wide[*i]) { for p in 0..64 { counts[color[(i / W as usize * 8 + p / 8) * w + i % W as usize * 8 + p % 8] as usize] += 1 } }
    let all: u32 = counts.iter().sum();
    // Outside, when the game does not tell it: a large place with grass. It stays so until another place
    let green = (0..0x8000).filter(|c| c >> 5 & 31 > c & 31 && c >> 5 & 31 > c >> 10).map(|c| counts[c | OPAQUE as usize]).sum::<u32>();
    memory.open |= (!*map || known.iter().filter(|k| **k).count() * 4 > n) && green * 8 > all;
    let outside = open.unwrap_or(memory.open);
    let point = |i: usize, p: usize| color[(i / row * 8 + p / 8) * w + i % row * 8 + p % 8];
    // What stands is cut out around the colors of the ground next to it: not those of the whole place, that change with the camera
    let mut bare: Vec<u64> = (0..n).map(|i| {
        if !known[i] || wide[i] { return 0 }
        let (x, y) = (i as i32 % W, i as i32 / W);
        let (mut near, mut all): (HashMap<u32, i32>, i32) = (HashMap::new(), 0);
        for v in (y - 2).max(0)..=(y + 2).min(D - 1) { for u in (x - 2).max(0)..=(x + 2).min(W - 1) {
            let j = (v * W + u) as usize;
            if wide[j] { all += 64; for p in 0..64 { *near.entry(point(j, p)).or_default() += 1 } }
        } }
        (0..64).filter(|p| near.get(&point(i, *p)).is_some_and(|k| *k * 12 > all)).map(|p| 1 << p).sum()
    }).collect();
    // Only from the ground inwards: the same color in the middle of a tree is part of it
    let mut met: Vec<bool> = (0..w * d).map(|at| wide[at / w / 8 * row + at % w / 8]).collect();
    let mut todo: Vec<usize> = (0..w * d).filter(|at| met[*at]).collect();
    while let Some(at) = todo.pop() {
        for (to, ok) in [(at.wrapping_sub(1), at % w > 0), (at + 1, at % w + 1 < w), (at.wrapping_sub(w), at >= w), (at + w, at + w < w * d)] {
            if ok && !met[to] && bare[to / w / 8 * row + to % w / 8] >> (to / w % 8 * 8 + to % 8) & 1 != 0 { met[to] = true; todo.push(to) }
        }
    }
    for i in 0..n { for p in 0..64 { if !met[(i / row * 8 + p / 8) * w + i % row * 8 + p % 8] { bare[i] &= !(1 << p) } } }
    // Water is flat and blue, and its banks are flat too
    let water: Vec<bool> = (0..n).map(|i| known[i] && !solid[i] && {
        let sum = (0..64).fold([0u32; 3], |s, p| std::array::from_fn(|k| s[k] + (point(i, p) >> (k * 5) & 31)));
        sum[2] * 4 > sum[0] * 7 && sum[2] * 10 > sum[1] * 11
    }).collect();
    let near = |i: usize, far: i32, of: &[bool]| (-far..=far).any(|v| (-far..=far).any(|u| {
        let (x, y) = (i as i32 % W + u, i as i32 / W + v);
        x >= 0 && y >= 0 && x < W && y < D && of[(y * W + x) as usize]
    }));
    for i in 0..n { if solid[i] && !above[i] && near(i, 1, &water) { solid[i] = false } }
    // A house has a front, at least two tiles high, that holds up everything until the ground behind it, even if it
    // is smooth. Its top hides who walks behind; nothing hides who walks on a carpet.
    let banks: Vec<bool> = (0..n).map(|i| !above[i] && near(i, 1, &water)).collect();
    let mut ground: Vec<bool> = (0..n).map(|i| wide[i] || banks[i] || !known[i] || void[i]).collect();
    let mut hides = vec![false; n];
    for area in areas(&ground) { if area.iter().filter(|i| above[**i]).count() * 8 >= area.len() { for i in area { hides[i] = true } } }
    let mut held = vec![false; n];
    for x in 0..row {
        let (mut run, mut up) = (0, false);
        for i in (0..D as usize).rev().map(|y| y * row + x) {
            if ground[i] { (run, up) = (0, false); continue }
            run = if outlined[i] && run >= 0 { run + 1 } else { -1 }; // -1: the first part is over
            if run == 2 { (up, held[i + row]) = (true, hides[i]) }
            held[i] = up && hides[i];
        }
    }
    for y in 0..D as usize {
        for x in 1..row { let i = y * row + x; held[i] |= !ground[i] && held[i - 1] }
        for x in (0..row - 1).rev() { let i = y * row + x; held[i] |= !ground[i] && held[i + 1] }
    }
    // A door is not ground, even if someone walked through it: the house goes on above it and at both sides
    for i in row..n {
        let x = i % row;
        if ground[i] && known[i] && !banks[i] && held[i - row] && (1..=3).any(|k| x >= k && held[i - k]) && (1..=3).any(|k| x + k < row && held[i + k]) { (ground[i], held[i]) = (false, true) }
    }
    for i in 0..n {
        let (up, down) = (i >= row && outlined[i - row], i + row < n && outlined[i + row]);
        let (left, right) = (i > 0 && outlined[i - 1], i + 1 < n && outlined[i + 1]);
        // So thin, it is the edge of something flat
        let thin = !above[i] && (!up && !down || !left && !right && up && down);
        let plain = !above[i] && bare[i].count_ones() > 54;
        solid[i] = if *map { solid[i] && !banks[i] && !water[i] && !plain } else { !ground[i] && (held[i] || solid[i] && !thin && !plain) };
    }
    // A door is where one can walk, in a house that goes on above it and at both sides
    if *map {
        for i in row..n {
            let x = i % row;
            // Its colors are not those of the ground in front of it
            // Its colors are not those of the ground in front of it
            let drawn = || i + 2 * row < n && (0..64).filter(|p| (0..64).all(|q| point(i + 2 * row, q) != point(i, *p))).count() > 24;
            if !solid[i] && known[i] && !banks[i] && solid[i - row] && (1..=3).any(|k| x >= k && solid[i - k]) && (1..=3).any(|k| x + k < row && solid[i + k]) && drawn() { solid[i] = true }
        }
    }
    // Walls along the sides of a room are seen from above, and the one at the bottom would hide it
    if known.iter().any(|k| !k) && *map && !outside {
        for i in 0..n {
            let (x, y) = (i as i32 % W, i as i32 / W);
            let out = |u: i32, v: i32| u >= 0 && v >= 0 && u < W && v < D && !known[(v * W + u) as usize];
            if solid[i] && (1..=4).any(|k| out(x - k, y) || out(x + k, y) || out(x, y + k)) { solid[i] = false }
        }
    }
    for i in 0..n { if void[i] && !*side { (known[i], solid[i]) = (false, false) } }
    // The same without knowing the room: much longer than wide
    let up: Vec<usize> = { let mut up = vec![0; n]; for i in 0..n { if solid[i] { up[i] = 1 + if i >= row { up[i - row] } else { 0 } } } up };
    for i in 0..n {
        if *map || up[i] < 9 || i + row < n && solid[i + row] { continue }
        let long = |j: usize| up[j] * 3 > up[i] * 2;
        let across = 1 + (1..=i % row).take_while(|k| long(i - k)).count() + (1..row - i % row).take_while(|k| long(i + k)).count();
        if across * 2 < up[i] { for k in 0..up[i] { solid[i - k * row] = false } }
    }

    if *side {
        // The ground goes on beyond what was seen: from the bottom up to its surface
        let full = |i: usize| (0..64).filter(|p| color[(i / W as usize * 8 + p / 8) * w + i % W as usize * 8 + p % 8] != 0).count();
        let mut copy = Vec::new();
        for to in 0..n as i32 {
            let (x, y) = (to % W, to / W);
            if known[to as usize] { continue }
            let Some(from) = (1..W).find_map(|k| [x - k, x + k].into_iter().find(|u| (0..W).contains(u) && known[(y * W + u) as usize])) else { continue };
            let at = (y * W + from) as usize;
            let mut under = at + W as usize;
            while under < n && known[under] && full(under) == 64 { under += W as usize }
            if (under >= n || !known[under]) && full(at) >= 16 { copy.push((at, to as usize)) }
        }
        for (at, to) in copy { for p in 0..64 {
            let of = |i: usize| (i / W as usize * 8 + p / 8) * w + i % W as usize * 8 + p % 8;
            color[of(to)] = color[of(at)];
        } }
        let mut head = [0; HEAD];
        head[2] = HEAD as u32;
        return done(head, color);
    }

    for i in (0..n).filter(|i| known[*i] && !*map) {
        let (x, y) = (i as i32 % W, i as i32 / W);
        let shown = (LEFT - 9..LEFT + 39).contains(&x) && (TOP - 2..TOP + 22).contains(&y);
        match memory.stands.get(&(first[0] + x, first[1] + y)) {
            // Someone walked there since then
            Some((e, true)) if *e == sig[i] && trod[i] => {}
            Some((e, stands)) if *e == sig[i] => { solid[i] = *stands; continue }
            _ if !shown => continue,
            _ => {}
        }
        memory.stands.insert((first[0] + x, first[1] + y), (sig[i], solid[i]));
    }

    // For each point of what stands: how far it is from the bottom of its column, then how long its shadow is. Both stop
    // soon, so that nothing depends on what is far from here
    let run = |i: usize, step: i32| (1..=LONGEST as i32 / 8 + 1).take_while(|k| usize::try_from(i as i32 + k * step * W).is_ok_and(|j| j < n && solid[j])).count() * 8;
    let mut stand = vec![0u32; w * d];
    for i in 0..n {
        let (cx, cy) = (i % row, i / row);
        let (over, under) = if solid[i] { (run(i, -1), run(i, 1)) } else { (0, 0) };
        for p in 0..64 {
            let at = (cy * 8 + p / 8) * w + cx * 8 + p % 8;
            let c = color[at];
            // The ground shows around what stands
            let bare = bare[i] >> p & 1 != 0 && from[at] != 255 && !high[from[at] as usize];
            if !known[i] { stand[at] = UNKNOWN }
            else if solid[i] && !bare && c != 0 { stand[at] = 1 + (under + 7 - p / 8).min(LONGEST) as u32 | (LONGEST.min(over + under + 8) as u32) << 8 }
        }
    }
    // Water shows what stands behind it, upside down: how strong, then the color. The game draws the characters itself
    for x in 0..w {
        let (mut top, mut foot) = (0, None);
        for y in 0..d {
            let at = y * w + x;
            if stand[at] == UNKNOWN { foot = None }
            else if stand[at] != 0 { if foot != Some(y.wrapping_sub(1)) { top = y } foot = Some(y) }
            else if let (true, Some(f)) = (water[y / 8 * row + x / 8], foot) {
                if y - f <= DEEP && 2 * f + 1 >= y + top { stand[at] = ((DEEP + 1 - (y - f)) * 110 / DEEP) as u32 + 1 << 8 | (color[(2 * f + 1 - y) * w + x] & 0x7FFF) << 16 }
            }
        }
    }
    let up = |at: usize| stand[at] & 255 != 0 && stand[at] != UNKNOWN;

    // Distance to the edge of each object, or to its outlines: what stands there bulges
    let mut far = vec![0u32; w * d];
    for at in w + 1..w * d - w - 1 {
        if !up(at) || luma(color[at]) < 70 { continue }
        far[at] = 15.min(far[at - w].min(far[at - 1]) + 1);
    }
    for at in (w + 1..w * d - w - 1).rev() { far[at] = far[at].min(far[at + w].min(far[at + 1]) + 1) }
    // Round, then smooth: large objects would have a ridge in the middle
    let mut round: Vec<f32> = far.iter().map(|v| (*v as f32).sqrt()).collect();
    for step in [1, w, 1, w] {
        let old = round.clone();
        for at in 2 * w..w * d - 2 * w { round[at] = (old[at - 2 * step] + old[at - step] + old[at] + old[at + step] + old[at + 2 * step]) / 5.0 }
    }
    let round: Vec<u32> = round.iter().map(|v| v.to_bits()).collect();

    let (mut words, mut head) = (Vec::with_capacity(2 * w * d), [0; HEAD]);
    head[15] = outside as u32;
    for (k, v) in [(2, &stand), (11, &round)] { head[k] = HEAD as u32 + put(&mut words, v) }
    let last = done(head, words);
    memory.last = Some(last.clone());
    last
}

fn put(words: &mut Vec<u32>, v: &[u32]) -> u32 { let at = words.len() as u32; words.extend_from_slice(v); at }

/// Size of the square where a sprite is drawn.
fn box_of(a0: i32, a1: i32) -> (i32, i32) {
    let (w, h) = SIZES[a0 as usize >> 14][a1 as usize >> 14];
    if a0 & 0x300 == 0x300 { (w * 2, h * 2) } else { (w, h) }
}

/// Texts and scores: what is in front of everything.
fn info_layers(io: &[u16]) -> u8 { (0..4).filter(|b| io[4 + b] & 3 == 0).map(|b| 1 << b).sum() }

/// Some layers alone: 240 x 160 colors.
fn picture(scene: &Scene, bgs: u8, prios: u8) -> Vec<u32> {
    const NONE: u16 = 0x7C1F;
    scene.only(NONE, bgs, prios).iter().map(|c| if *c == NONE { 0 } else { OPAQUE | *c as u32 }).collect()
}

/// What is left of the light during a fade to black, 1 most of the time; 1 to 2 towards white.
fn fade(scene: &Scene) -> f32 {
    let io = &scene.lines[H / 2].io;
    let by = (io[0x2A] & 31).min(16) as f32 / 16.0;
    match io[0x28] >> 6 & 3 { 2 if io[0x28] & 0x3F != 0 => 1.0 + by, 3 if io[0x28] & 0x3F != 0 => 1.0 - by, _ => 1.0 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_camera_goes_on_when_the_scroll_starts_again() {
        assert_eq!(moved([255, 40], [0, 40], None, None), [1, 0]);
        assert_eq!(moved([255, 40], [0, 40], Some([500, 8]), Some([501, 8])), [1, 0]);
        assert_eq!(moved([0, 15], [0, 0], Some([0, 95]), Some([0, 96])), [0, 1]); // Minish Cap
        assert_eq!(moved([0, 255], [0, 1], Some([0, 0]), Some([0, 640])), [0, 2]); // the next map
    }

    #[test]
    fn areas_stop_at_walls_and_at_the_sides_of_the_world() {
        // Everything is a wall, but the last tile of a row, the first of the next one, and two tiles that touch
        let mut no = vec![true; (W * D) as usize];
        for i in [W - 1, W, 3 * W + 5, 4 * W + 5] { no[i as usize] = false }
        assert_eq!(areas(&no), [vec![W as usize - 1], vec![W as usize], vec![3 * W as usize + 5, 4 * W as usize + 5]]);
    }
}
