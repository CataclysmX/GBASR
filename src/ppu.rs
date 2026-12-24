//! Scanline renderer. It works on a `View`, so that the same code draws the live screen, wider
//! screens and the pictures added between two frames.
use crate::{field::Field, flow::{luma, Drawing}, Gba};
use std::sync::Arc;

const CLEAR: u16 = 0x8000;
pub const H: usize = 160;
/// Widest supported screen, 32:9.
pub const MAX_W: usize = 568;

#[derive(Clone, Copy)]
struct Obj { color: u16, prio: u8, semi: bool, window: bool }

/// Display registers (0x00-0x57) and internal affine reference points during one line.
#[derive(Clone, PartialEq)]
pub(crate) struct Regs { pub io: [u16; 0x2C], pub affine: [[i32; 2]; 2] }

pub(crate) struct View<'a> {
    pub regs: &'a Regs,
    pub vram: &'a [u8],
    pub pal: &'a [u8; 0x400],
    pub oam: &'a [u8; 0x400],
    pub width: usize,
    pub field: Option<&'a Field>,
    /// Output pixels per GBA pixel, in both directions.
    pub scale: usize,
    /// Extra scrolling of each background (x, y), in output pixels.
    pub scroll: [[i32; 2]; 4],
    /// Change of the affine registers until the next line: reference point, then PA and PC.
    pub step: [[i32; 4]; 2],
    pub poses: Option<&'a [Pose; 128]>,
    /// Offset in output pixels of each character in the margins.
    pub people: &'a [[i32; 2]],
    /// Offset in output pixels of both edges of WIN0H, WIN1H, WIN0V and WIN1V.
    pub windows: [[i32; 2]; 4],
    /// Drawings between two steps of an animation, in output pixels: sprites, then characters in the margins.
    pub drawings: [&'a [Option<Drawing>]; 2],
    pub tiles: Option<&'a Tiles>,
}

/// Drawings of the backgrounds between two steps of an animation. `at`: for each 32 bytes of memory, position in `list`.
pub(crate) struct Tiles { pub at: Vec<Option<u16>>, pub list: Vec<Moving> }
/// `shifts`: offset in output pixels of the movements -4 to 4, in the current drawing and in the next one.
/// `part`: what is done of the change, in 1/256. `moves`: movement of each pixel of the tile. `mates`: for each color, those
/// that may come in its place, one bit each: water does not take the colors of its bank. All of them if it does not matter.
pub(crate) struct Moving { pub shifts: [[i32; 9]; 2], pub part: i32, pub moves: Arc<(Vec<(i8, i8)>, [u16; 16])>, pub next: Arc<[u8]> }

pub(crate) const ALL: u16 = 0xFFFF; // any color is a mate

/// Width and height of a sprite, from its shape and size.
pub(crate) const SIZES: [[(i32, i32); 4]; 3] = [[(8, 8), (16, 16), (32, 32), (64, 64)], [(16, 8), (32, 8), (32, 16), (64, 32)],
    [(8, 16), (8, 32), (16, 32), (32, 64)]];

/// Index in its palette of a pixel of a sprite, 0 if transparent. `w`: width of the sprite.
pub(crate) fn obj_pixel(vram: &[u8], cnt: u16, a0: usize, a2: usize, w: usize, tx: usize, ty: usize) -> usize {
    let deep = a0 & 0x2000 != 0;
    let stride = if cnt & 0x40 != 0 { (w / 8) << deep as usize } else { 32 };
    let base = 0x10000 + (((a2 & 0x3FF) + (ty >> 3) * stride + ((tx >> 3) << deep as usize)) & 0x3FF) * 32;
    if deep { vram[0x10000 + (base + (ty & 7) * 8 + (tx & 7) & 0x7FFF)] as usize }
    else { vram[base + (ty & 7) * 4 + (tx & 7) / 2] as usize >> ((tx & 1) * 4) & 15 }
}

/// Where a sprite is really drawn: offset in output pixels, and matrix.
#[derive(Clone, Copy, Default)]
pub(crate) struct Pose { pub shift: [i32; 2], pub matrix: [i32; 4] }

/// Layers of one output row. A background is kept as long as the same line of it is drawn.
pub(crate) struct Layers { bgs: [Vec<u16>; 4], drawn: [Option<(usize, usize)>; 4], moving: [Vec<(usize, u16)>; 4], text: Vec<u16>, objs: Vec<Obj> }
impl Layers {
    pub(crate) fn new(width: usize, scale: usize) -> Layers {
        Layers {
            bgs: std::array::from_fn(|_| vec![CLEAR; width * scale]), drawn: [None; 4], moving: Default::default(), text: vec![CLEAR; width + 1],
            objs: vec![Obj { color: CLEAR, prio: 4, semi: false, window: false }; width * scale],
        }
    }
}

impl Gba {
    pub(crate) fn affine_ref(&self, bg: usize, xy: usize) -> i32 {
        let i = 0x14 + bg * 8 + xy * 2;
        ((self.io[i] as u32 | (self.io[i + 1] as u32) << 16) << 4) as i32 >> 4
    }
    pub(crate) fn reload_affine(&mut self) {
        for bg in 0..2 { for xy in 0..2 { self.affine[bg][xy] = self.affine_ref(bg, xy) } }
    }

    /// Screen width in pixels, 240 to 568. Beyond 240, the picture is extended on both sides.
    pub fn set_width(&mut self, width: usize) {
        let width = (width & !1).clamp(240, MAX_W);
        if width != self.width { self.width = width; self.fb = vec![0; width * H] }
    }

    pub(crate) fn render_line(&mut self, y: usize) {
        let mut regs = Regs { io: [0; 0x2C], affine: self.affine };
        regs.io.copy_from_slice(&self.io[..0x2C]);
        if y == 0 { self.field = if self.width > 240 || self.deep { self.field(&regs) } else { None } }
        if self.width > 240 {
            for bg in 0..[4, 2, 0].get(regs.io[0] as usize & 7).copied().unwrap_or(0) {
                if y == 0 { self.halves.look(bg, regs.io[4 + bg], regs.io[8 + bg * 2], &self.cut, &self.vram) }
                regs.io[4 + bg] = { let mut x = regs.io[8 + bg * 2]; let c = self.halves.control(bg, regs.io[4 + bg], &mut x); regs.io[8 + bg * 2] = x; c };
            }
            if y == 0 { self.halves.next(&self.cut) }
        }
        let view = View { regs: &regs, vram: &self.vram, pal: &self.pal, oam: &self.oam, width: self.width, field: self.field.as_ref(),
            scale: 1, scroll: [[0; 2]; 4], step: [[0; 4]; 2], poses: None, people: &[],
            windows: [[0; 2]; 4], drawings: [&[]; 2], tiles: None };
        let w = self.width;
        let blocked = view.line(y, &mut Layers::new(w, 1), &mut self.fb[y * w..][..w]);
        for bg in 0..4 { self.edges[bg] += (blocked >> bg & 1) as u32 }
        if y == H - 1 {
            self.cut = self.edges;
            self.scene.glow = self.edges.iter().any(|n| *n >= CUT_LINES);
            if w > 240 && self.edges.iter().any(|n| *n >= CUT_LINES) { fill_margins(&mut self.fb, w, 1) }
            self.edges = [0; 4];
        }
        if self.smooth { self.scene.capture(y, &regs, &self.vram, &self.pal, &self.oam, &self.field, &mut self.video_dirty) }
        for bg in 0..2 {
            for xy in 0..2 {
                let d = self.io[0x11 + bg * 8 + xy * 2] as i16 as i32;
                self.affine[bg][xy] = self.affine[bg][xy].wrapping_add(d);
            }
        }
    }
}

impl Gba {
    /// Whether a click there may be for a menu: on a map that we know, only texts are. None: next to a text.
    pub(crate) fn menu_at(&mut self, x: i32, y: i32) -> Option<bool> {
        let mut regs = Regs { io: [0; 0x2C], affine: self.affine };
        regs.io.copy_from_slice(&self.io[..0x2C]);
        let Some(field) = self.field(&regs) else { return Some(true) };
        if regs.io[0] & 0x100 == 0 { return Some(false) }
        let e = (self.width - 240) / 2;
        let view = View { regs: &regs, vram: &self.vram, pal: &self.pal, oam: &self.oam, width: self.width, field: Some(&field),
            scale: 1, scroll: [[0; 2]; 4], step: [[0; 4]; 2], poses: None, people: &[], windows: [[0; 2]; 4], drawings: [&[]; 2], tiles: None };
        let text = |x: usize, y: usize| view.text_pixel(0, x, y, regs.io[8] as usize & 511, regs.io[9] as usize & 511, false).0 != CLEAR;
        if (e as i32..e as i32 + 240).contains(&x) && (0..H as i32).contains(&y) && text(x as usize, y as usize) { return Some(true) }
        if (0..H).step_by(4).any(|y| (e..e + 240).step_by(4).any(|x| text(x, y))) { None } else { Some(false) }
    }
}

/// A background cut at the edge of the original screen on that many lines means that the game has nothing to
/// show in the margins: they get a glow instead. Less than that is a text box or a score.
pub(crate) const CUT_LINES: u32 = 64;

/// Fills both margins with a dimmed glow of the colors next to them. `w`: width in GBA pixels.
pub(crate) fn fill_margins(fb: &mut [u16], w: usize, scale: usize) {
    let e = (w - 240) / 2;
    let row = w * scale;
    let rows = fb.len() / row / scale;
    let mut glow = vec![[[0u32; 3]; 2]; rows];
    for (y, g) in glow.iter_mut().enumerate() {
        for (side, x0) in [e, e + 224].into_iter().enumerate() {
            for x in x0..x0 + 16 {
                let c = fb[y * scale * row + x * scale];
                for k in 0..3 { g[side][k] += (c >> (5 * k) & 31) as u32 }
            }
        }
    }
    for y in 0..rows {
        let near = &glow[y.saturating_sub(12)..(y + 13).min(rows)];
        for side in 0..2 {
            let sum: [u32; 3] = std::array::from_fn(|k| near.iter().map(|g| g[side][k]).sum());
            for d in 0..e {
                // Half as bright at the picture, black far from it
                let light = (MAX_W / 2 - d) as u32;
                let c = (0..3).fold(0, |c, k| c | ((sum[k] * light / (near.len() * 16 * MAX_W) as u32) as u16) << (5 * k));
                let x = if side == 0 { e - 1 - d } else { e + 240 + d };
                for sub in 0..scale { fb[(y * scale + sub) * row + x * scale..][..scale].fill(c) }
            }
        }
    }
}

impl View<'_> {
    fn vram16(&self, a: usize) -> usize { self.vram[a] as usize | (self.vram[a + 1] as usize) << 8 }
    fn color(&self, i: usize) -> u16 { u16::from_le_bytes([self.pal[i * 2], self.pal[i * 2 + 1]]) & 0x7FFF }
    fn oam16(&self, a: usize) -> u16 { u16::from_le_bytes([self.oam[a], self.oam[a + 1]]) }
    /// Width of each margin: pixel `x` of the picture is pixel `x - margin` of the original screen.
    fn margin(&self) -> usize { (self.width - 240) / 2 }

    /// Draws output row `row`. Returns the backgrounds that stop at the edge of the original screen, one bit each.
    pub(crate) fn line(&self, row: usize, layers: &mut Layers, line: &mut [u16]) -> u8 {
        let cnt = self.regs.io[0];
        let mode = cnt & 7;
        line.fill(0x7FFF);
        if cnt & 0x80 != 0 { return 0 }
        let (y, s) = (row / self.scale, self.scale);
        let mut blocked = 0;
        let e = self.margin();
        for i in 0..4 {
            if cnt >> (8 + i) & 1 == 0 { continue }
            let buf = &mut layers.bgs[i];
            let extends = match (mode, i) {
                (0, _) | (1, 0 | 1) => {
                    let at = |k: usize, sub: usize| {
                        let v = (self.regs.io[8 + i * 2 + k] as i32 & 511) * s as i32 + self.scroll[i][k] + sub as i32;
                        (v.div_euclid(s as i32).rem_euclid(512) as usize, v.rem_euclid(s as i32) as usize)
                    };
                    let ((hofs, part), (vofs, down)) = (at(0, 0), at(1, row % s));
                    let (from, to) = self.text_span(i);
                    if layers.drawn[i] != Some((y, vofs)) {
                        layers.drawn[i] = Some((y, vofs));
                        layers.text.fill(CLEAR);
                        self.text_line(i, y, hofs, vofs, &mut layers.text, &mut layers.moving[i]);
                        buf.fill(CLEAR);
                        for (x, o) in buf[from * s..to * s].iter_mut().enumerate() { *o = layers.text[from + (x + part) / s] }
                    }
                    for &(x, e) in &layers.moving[i] {
                        for sub in 0..s {
                            let Some(at) = (x * s + sub).checked_sub(part).filter(|at| (from * s..to * s).contains(at)) else { continue };
                            buf[at] = self.moved(i, [x, y], [sub, down], [hofs, vofs], e as usize);
                        }
                    }
                    self.regs.io[4 + i] & 0x6000 != 0 || self.field.is_some() // on a map, background 0 only holds text boxes
                }
                (1, 2) | (2, 2 | 3) => { layers.drawn[i] = None; buf.fill(CLEAR); self.affine_line(i, row, buf) }
                (3..=5, 2) => { layers.drawn[i] = None; buf.fill(CLEAR); self.bitmap_line(mode, row, buf) }
                _ => { layers.drawn[i] = None; buf.fill(CLEAR); true }
            };
            if !extends && (buf[e * s] != CLEAR || buf[(e + 240) * s - 1] != CLEAR) { blocked |= 1 << i }
        }
        self.obj_line(row, &mut layers.objs);
        self.people_line(row, &mut layers.objs);
        // Cut where no one sees it, outside of a window: nothing to hide
        let mask = self.window_mask(row);
        blocked &= [e * s, (e + 240) * s - 1].iter().fold(0, |m, &x| m | mask(x, layers.objs[x].window) as u8);
        self.compose(row, &layers.bgs, &layers.objs, line);
        blocked
    }

    /// Columns that a text background covers. A 256-pixel map only repeats itself beyond the screen.
    fn text_span(&self, bg: usize) -> (usize, usize) {
        let e = self.margin();
        if self.regs.io[4 + bg] & 0x6000 != 0 || self.field.is_some() && bg > 0 { (0, self.width) } else { (e, e + 240) }
    }
    /// Draws in GBA pixels, with one more on the right. `moving`: those of the animated tiles, and their entry in the map.
    fn text_line(&self, bg: usize, y: usize, hofs: usize, vofs: usize, out: &mut [u16], moving: &mut Vec<(usize, u16)>) {
        moving.clear();
        let c = self.regs.io[4 + bg];
        let (from, to) = self.text_span(bg);
        let tiles = self.tiles.filter(|_| c & 0x80 == 0 && self.mosaic(c & 0x40 != 0, 0) == (1, 1));
        for (x, o) in out.iter_mut().enumerate().take(to + 1).skip(from) {
            let (color, e) = self.text_pixel(bg, x, y, hofs, vofs, false);
            *o = color;
            if tiles.is_some_and(|t| t.at.get((c as usize >> 2 & 3) * 512 + (e & 0x3FF)).is_some_and(|t| t.is_some())) { moving.push((x, e as u16)) }
        }
    }
    /// Color of a pixel of the picture on a text background, and its entry in the map plus its color in the tile (bits 16 to 19). `next`: with the next drawing of the animated tiles.
    fn text_pixel(&self, bg: usize, x: usize, y: usize, hofs: usize, vofs: usize, next: bool) -> (u16, usize) {
        let c = self.regs.io[4 + bg] as usize;
        let (mw, mh) = self.mosaic(c & 0x40 != 0, 0);
        let (wide, tall) = (c >> 14 & 1, c >> 15 & 1);
        let ty = y - y % mh + vofs;
        let e = self.margin();
        // The game only prepared what its own scrolling shows: between two frames, the edge already needs the map
        let ahead = (hofs as i32 - self.regs.io[8 + bg * 2] as i32 + 256).rem_euclid(512) - 256;
        let sx = x as i32 - e as i32;
        // Position on the original screen, modulo the largest map, or what `Halves::control` repeats
        let x = if c & 0x6000 == 0x6000 { let p = if self.regs.io[8 + bg * 2] & 0x8000 != 0 { 224 } else { 240 }; (x + p - e) % p } else { (x + 512 * 2 - e) % 512 };
        let tx = x - x % mw + hofs;
        let screen = (tx >> 8 & wide) + ((ty >> 8 & tall) << wide);
        let map = (c >> 8 & 31) * 0x800 + screen * 0x800 + ((ty >> 3 & 31) * 32 + (tx >> 3 & 31)) * 2;
        let e = match self.field.filter(|f| f.covers(bg)) {
            Some(f) if !(0..240).contains(&(sx + ahead)) => f.entry(bg, sx, (y - y % mh) as i32, hofs as i32, vofs as i32).unwrap_or(0),
            _ => self.vram16(map & 0xFFFF),
        };
        let px = if e & 0x400 != 0 { 7 - (tx & 7) } else { tx & 7 };
        let py = if e & 0x800 != 0 { 7 - (ty & 7) } else { ty & 7 };
        let base = (c >> 2 & 3) * 0x4000;
        let p = if c & 0x80 != 0 {
            let a = base + (e & 0x3FF) * 64 + py * 8 + px;
            if a < 0x10000 { self.vram[a] as usize } else { 0 }
        } else {
            let a = base + (e & 0x3FF) * 32 + py * 4 + px / 2;
            let moving = self.tiles.filter(|_| next && a < 0x10000).and_then(|t| Some(&t.list[t.at[a / 32]? as usize]));
            let two = moving.map_or_else(|| if a < 0x10000 { self.vram[a] } else { 0 }, |m| m.next[a % 32]);
            let p = two as usize >> ((px & 1) * 4) & 15;
            if p != 0 { (e >> 12) * 16 + p } else { 0 }
        };
        (if p != 0 { self.color(p) } else { CLEAR }, e | (p & 15) << 16)
    }
    /// Color of an output pixel in an animated tile: `at` in GBA pixels, plus `sub`. `e`: entry of the tile in the map.
    fn moved(&self, bg: usize, at: [usize; 2], sub: [usize; 2], ofs: [usize; 2], e: usize) -> u16 {
        let tiles = self.tiles.unwrap();
        let Moving { shifts, part, moves, .. } = &tiles.list[tiles.at[(self.regs.io[4 + bg] as usize >> 2 & 3) * 512 + (e & 0x3FF)].unwrap() as usize];
        let turned = [e & 0x400 != 0, e & 0x800 != 0];
        let [px, py]: [usize; 2] = std::array::from_fn(|k| { let p = at[k] + 1024 - if k == 0 { self.margin() } else { 0 } + ofs[k] & 7; if turned[k] { 7 - p } else { p } });
        let v = moves.0[py * 8 + px];
        let v = [v.0, v.1];
        let [(p, ep), (q, eq)] = [0, 1].map(|n| {
            let [x, y]: [usize; 2] = std::array::from_fn(|k| {
                let d = shifts[n][(4 + if turned[k] { -v[k] } else { v[k] }) as usize];
                ((at[k] * self.scale + sub[k]) as i32 + d).div_euclid(self.scale as i32).clamp(0, [self.width, H - 1][k] as i32) as usize
            });
            self.text_pixel(bg, x, y, ofs[0], ofs[1], n == 1)
        });
        let (own, here) = self.text_pixel(bg, at[0], at[1], ofs[0], ofs[1], false);
        let mates = moves.1[here >> 16];
        if mates != ALL && v != [0; 2] {
            let good = |e: usize| e >> 12 & 15 == here >> 12 & 15 && mates >> (e >> 16) & 1 != 0;
            match (good(ep), good(eq)) { (true, true) => {} (true, _) => return p, (_, true) => return q, _ => return own }
        }
        // Neighboring colors (water) melt into each other; the others stay sharp
        if p == q { p } else if p == CLEAR || q == CLEAR || luma(p).abs_diff(luma(q)) > 24 { if *part < 128 { p } else { q } } else {
            (0..3).fold(0, |c, k| c | (((p >> (5 * k) & 31) as i32 * (256 - part) + (q >> (5 * k) & 31) as i32 * part + 128) >> 8 << (5 * k)) as u16)
        }
    }

    /// Texture coordinates of output pixel `x` (0 = left of the original screen) on an affine background.
    fn affine_at(&self, bg: usize, x: i32, row: usize) -> (i32, i32) {
        let k = bg - 2;
        let s = self.scale as i32;
        let (mw, mh) = self.mosaic(self.regs.io[4 + bg] & 0x40 != 0, 0);
        let (x, back) = (x - x.rem_euclid(snap(mw, s)), (row / self.scale % mh) as i32);
        let sub = if mh > 1 { 0 } else { row as i32 % s };
        let p = |i: usize| self.regs.io[0x10 + k * 8 + i] as i16 as i32;
        let at = |i: usize| {
            let slope = p(i * 2) * s + self.step[k][2 + i] * sub;
            (self.regs.affine[k][i] - back * p(i * 2 + 1) + self.step[k][i] * sub / s + (x as i64 * slope as i64).div_euclid((s * s) as i64) as i32) >> 8
        };
        (at(0), at(1))
    }
    /// The affine and bitmap renderers return whether the layer goes on in the margins.
    fn affine_line(&self, bg: usize, row: usize, out: &mut [u16]) -> bool {
        let c = self.regs.io[4 + bg] as usize;
        let size = 128i32 << (c >> 14);
        let mut covers = true;
        for (x, o) in out.iter_mut().enumerate() {
            let (mut tx, mut ty) = self.affine_at(bg, x as i32 - (self.margin() * self.scale) as i32, row);
            if c & 0x2000 != 0 { tx &= size - 1; ty &= size - 1 }
            if tx < 0 || ty < 0 || tx >= size || ty >= size { covers = false; continue }
            let (tx, ty) = (tx as usize, ty as usize);
            let map = (c >> 8 & 31) * 0x800 + (ty >> 3) * (size as usize >> 3) + (tx >> 3);
            let tile = self.vram[map & 0xFFFF] as usize;
            let p = self.vram[((c >> 2 & 3) * 0x4000 + tile * 64 + (ty & 7) * 8 + (tx & 7)) & 0xFFFF] as usize;
            if p != 0 { *o = self.color(p) }
        }
        covers
    }
    fn bitmap_line(&self, mode: u16, row: usize, out: &mut [u16]) -> bool {
        let page = if mode != 3 && self.regs.io[0] & 0x10 != 0 { 0xA000 } else { 0 };
        let (w, h) = if mode == 5 { (160, 128) } else { (240, 160) };
        for (x, o) in out.iter_mut().enumerate() {
            let (tx, ty) = self.affine_at(2, x as i32 - (self.margin() * self.scale) as i32, row);
            if tx < 0 || ty < 0 || tx >= w || ty >= h { continue }
            let i = (ty * w + tx) as usize;
            if mode == 4 {
                let p = self.vram[page + i] as usize;
                if p != 0 { *o = self.color(p) }
            } else { *o = self.vram16(page + i * 2) as u16 & 0x7FFF }
        }
        false
    }

    fn obj_line(&self, line: usize, out: &mut [Obj]) {
        out.fill(Obj { color: CLEAR, prio: 4, semi: false, window: false });
        let s = self.scale as i32;
        let cnt = self.regs.io[0];
        if cnt & 0x1000 == 0 { return }
        for i in 0..128 {
            let [a0, a1, a2] = [0, 2, 4].map(|k| self.oam16(i * 8 + k) as usize);
            let affine = a0 & 0x100 != 0;
            let gfx = a0 >> 10 & 3;
            if (!affine && a0 & 0x200 != 0) || a0 >> 14 == 3 || gfx == 3 { continue }
            let (w, h) = SIZES[a0 >> 14][a1 >> 14];
            let tall = if a0 & 0x300 == 0x300 { h * 2 } else { h };
            let drawing = self.drawings[0].get(i).and_then(|d| d.as_ref());
            // A drawing may stand for several sprites
            let (origin, w, h) = drawing.map_or(([0; 2], w, h), |d| (d.origin, d.w, d.height()));
            let (bw, bh) = if affine && a0 & 0x200 != 0 { (w * 2, h * 2) } else { (w, h) };
            let mut top = (a0 & 255) as i32;
            if top + tall > 256 { top -= 256 }
            let mut left = (a1 & 511) as i32;
            let e = self.margin() as i32;
            if left >= 240 + e { left -= 512 }
            let shift = self.poses.map_or([0; 2], |p| p[i].shift);
            // From here on, everything is in output pixels
            let (left, top) = ((left + origin[0]) * s + shift[0], (top + origin[1]) * s + shift[1]);
            let mut row = line as i32 - top;
            if row < 0 || row >= bh * s { continue }
            let (mw, mh) = self.mosaic(a0 & 0x1000 != 0, 8);
            row = (row - line as i32 % snap(mh, s)).max(0);
            let m: [i32; 4] = if let (true, Some(p)) = (affine, self.poses) { p[i].matrix } else if affine {
                std::array::from_fn(|k| self.oam16((a1 >> 9 & 31) * 32 + k * 8 + 6) as i16 as i32)
            } else { [256, 0, 0, 256] };
            let deep = a0 & 0x2000 != 0;
            let (tile, prio) = (a2 & 0x3FF, (a2 >> 10 & 3) as u8);
            if cnt & 7 > 2 && tile < 512 { continue }
            for sx in left.max(-e * s)..(left + bw * s).min((240 + e) * s) {
                let col = (sx - sx.rem_euclid(snap(mw, s)) - left).max(0);
                let (mut tx, mut ty) = if affine {
                    let (dx, dy) = (col - bw / 2 * s, row - bh / 2 * s);
                    (((m[0] * dx + m[1] * dy).div_euclid(s) >> 8) + w / 2, ((m[2] * dx + m[3] * dy).div_euclid(s) >> 8) + h / 2)
                } else { (col / s, row / s) };
                if tx < 0 || ty < 0 || tx >= w || ty >= h { continue }
                if !affine {
                    if a1 & 0x1000 != 0 { tx = w - 1 - tx }
                    if a1 & 0x2000 != 0 { ty = h - 1 - ty }
                }
                let (tx, ty) = (tx as usize, ty as usize);
                let p = match drawing {
                    Some(d) => d.pixel(col, row, s) as usize,
                    None => obj_pixel(self.vram, cnt, a0, a2, w as usize, tx, ty),
                };
                if p == 0 { continue }
                let o = &mut out[(sx + e * s) as usize];
                if gfx == 2 { o.window = true; continue }
                if prio < o.prio {
                    let c = self.color(256 + if deep { p } else { (a2 >> 12) * 16 + p });
                    (o.color, o.prio, o.semi) = (c, prio, gfx == 1);
                }
            }
        }
    }

    /// Characters that the game hides outside of the original screen, behind its own sprites.
    fn people_line(&self, line: usize, out: &mut [Obj]) {
        let Some(field) = self.field.filter(|_| self.regs.io[0] & 0x1000 != 0) else { return };
        let (s, e) = (self.scale as i32, self.margin() as i32);
        for (i, p) in field.people.iter().enumerate().filter(|(_, p)| !p.shown) {
            let shift = self.people.get(i).copied().unwrap_or_default();
            let drawing = self.drawings[1].get(i).and_then(|d| d.as_ref());
            let (left, row) = (p.x * s + shift[0], line as i32 - p.y * s - shift[1]);
            if row < 0 || row >= p.h * s { continue }
            for x in left.max(-e * s)..(left + p.w * s).min((240 + e) * s) {
                let o = &mut out[(x + e * s) as usize];
                if o.prio <= 2 { continue }
                let index = match drawing { Some(d) => d.pixel(x - left, row, s), None => p.index((x - left) / s, row / s) };
                if let Some(c) = p.color(index) { (o.color, o.prio, o.semi) = (c, 2, false) }
            }
        }
    }

    fn mosaic(&self, on: bool, shift: u32) -> (usize, usize) {
        let m = self.regs.io[0x26] as usize >> shift;
        if on { ((m & 15) + 1, (m >> 4 & 15) + 1) } else { (1, 1) }
    }
    /// Layers shown at a pixel of the picture; `object`: a sprite of the window kind is there.
    fn window_mask(&self, row: usize) -> impl Fn(usize, bool) -> u16 + '_ {
        let cnt = self.regs.io[0];
        let s = self.scale as i32;
        let [win0, win1, tall0, tall1]: [_; 4] = std::array::from_fn(|i| {
            let (r, d) = (self.regs.io[0x20 + i] as i32, self.windows[i]);
            let (a, b) = ((r >> 8) * s + d[0], (r & 255) * s + d[1]);
            move |p: i32| if a <= b { a <= p && p < b } else { p >= a || p < b }
        });
        let win_y = [cnt >> 13 & 1 != 0 && tall0(row as i32), cnt >> 14 & 1 != 0 && tall1(row as i32)];
        // Windows that reach the edge of the original screen go on in the margins
        let e = self.margin() as i32 * s;
        move |x, object| {
            let sx = (x as i32 - e).clamp(0, 240 * s - 1);
            if cnt >> 13 == 0 { 0x3F }
                else if win_y[0] && win0(sx) { self.regs.io[0x24] }
                else if win_y[1] && win1(sx) { self.regs.io[0x24] >> 8 }
                else if cnt & 0x8000 != 0 && object { self.regs.io[0x25] >> 8 }
                else { self.regs.io[0x25] }
        }
    }

    fn compose(&self, row: usize, bgs: &[Vec<u16>; 4], objs: &[Obj], out: &mut [u16]) {
        let cnt = self.regs.io[0];
        let windows = self.window_mask(row);
        let bld = self.regs.io[0x28];
        let (eva, evb) = ((self.regs.io[0x29] & 31).min(16) as u32, (self.regs.io[0x29] >> 8 & 31).min(16) as u32);
        let evy = (self.regs.io[0x2A] & 31).min(16) as u32;
        // Layers sorted front to back; a sprite goes before the backgrounds of the same priority
        let mut order: Vec<usize> = (0..4).filter(|i| cnt >> (8 + i) & 1 != 0).collect();
        order.sort_by_key(|&i| self.regs.io[4 + i] & 3);
        let backdrop = self.color(0);
        for x in 0..self.width * self.scale {
            let o = objs[x];
            let mask = windows(x, o.window);
            // (color, layer): layer 4 = sprite, 5 = backdrop
            let mut top = [(backdrop, 5); 2];
            let mut n = 0;
            let mut obj = o.color != CLEAR && mask & 0x10 != 0;
            for &i in &order {
                if n == 2 { break }
                if obj && o.prio as u16 <= self.regs.io[4 + i] & 3 { top[n] = (o.color, 4); n += 1; obj = false }
                if n < 2 && mask >> i & 1 != 0 && bgs[i][x] != CLEAR { top[n] = (bgs[i][x], i); n += 1 }
            }
            if obj && n < 2 { top[n] = (o.color, 4) }
            let [(c, l), (c2, l2)] = top;
            let second = bld >> (8 + l2) & 1 != 0 && !(l == 5);
            let first = bld >> l & 1 != 0 && mask & 0x20 != 0;
            let each = |f: &dyn Fn(u32, u32) -> u32| (0..3).fold(0, |r, k| {
                r | (f(c as u32 >> (k * 5) & 31, c2 as u32 >> (k * 5) & 31).min(31) as u16) << (k * 5)
            });
            out[x] = if l == 4 && o.semi && second || first && bld >> 6 & 3 == 1 && second {
                each(&|a, b| (a * eva + b * evb) >> 4)
            } else if first && bld >> 6 & 3 == 2 { each(&|a, _| a + ((31 - a) * evy >> 4)) }
            else if first && bld >> 6 & 3 == 3 { each(&|a, _| a - (a * evy >> 4)) }
            else { c };
        }
    }
}

/// Size of a mosaic block in output pixels; without mosaic, every output pixel counts.
fn snap(mosaic: usize, scale: i32) -> i32 { if mosaic > 1 { mosaic as i32 * scale } else { 1 } }

/// What turns the colors `plain` into the colors `now`: a fade to any color, or a loss of contrast.
pub(crate) fn color_blend(plain: &[u16], now: &[u16]) -> impl Fn(u16) -> u16 {
    let part = |c: u16, k: usize| (c >> (5 * k) & 31) as f32;
    let fit: [(f32, f32, f32); 3] = std::array::from_fn(|k| {
        let mean = |l: &[u16]| l.iter().map(|c| part(*c, k)).sum::<f32>() / l.len() as f32;
        let (a, b) = (mean(plain), mean(now));
        let spread = |l: &[u16], m: f32| l.iter().map(|c| (part(*c, k) - m).abs()).sum::<f32>();
        (a, b, spread(now, b) / spread(plain, a).max(1.0))
    });
    move |c| (0..3).fold(0, |r, k| r | ((fit[k].1 + (part(c, k) - fit[k].0) * fit[k].2).round().clamp(0.0, 31.0) as u16) << (5 * k))
}
