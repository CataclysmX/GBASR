//! Wide screens show more of a background than the game thinks. When it puts a new picture on one half of a map and leaves the
//! other as it was (the attacks of Pokémon), the margins would show that old half with the new drawings: the new half is
//! repeated instead.
use std::hash::{DefaultHasher, Hasher};

const HALF: usize = 0x800;
/// Changes that far apart belong together, in pictures.
const TOGETHER: u32 = 16;
/// Part of the 1024 places that must change to be another picture; an animation or a map that scrolls changes fewer.
const MANY: usize = 256;

#[derive(Default)]
pub(crate) struct Halves { maps: [Half; 4], slides: [Slide; 4], now: u32 }

/// A map of 256 pixels: once the game has moved it by 16 without touching it, it has shown itself that both sides join.
#[derive(Default)]
struct Slide { control: u16, map: Vec<u8>, x: u16, moved: i32, streams: bool, goes_on: bool }

impl Slide {
    /// `cut`: the picture stops at the edge of the original screen, and going on would be better.
    fn look(&mut self, control: u16, x: u16, map: &[u8], cut: bool) {
        let changed = self.map.chunks_exact(2).zip(map.chunks_exact(2)).filter(|(a, b)| a != b).count();
        if self.control != control || self.map.is_empty() || changed >= MANY {
            *self = Slide { control, map: map.to_vec(), x, ..Slide::default() };
            return;
        }
        // Columns written while it moves: a level larger than its map
        if changed >= 8 && self.moved != 0 { (self.streams, self.goes_on) = (true, false) }
        self.moved += ((x.wrapping_sub(self.x) & 255) as i32 + 128) % 256 - 128;
        if self.moved.abs() >= 16 && cut && !self.streams { self.goes_on = true }
        self.x = x;
        self.map.copy_from_slice(map);
    }
}

#[derive(Default)]
struct Half {
    control: u16,
    map: Vec<u8>,
    tiles: Vec<u64>,
    /// When the first half, and the drawings that the second one uses, last changed.
    first: u32,
    drawings: u32,
    second: u32,
    /// Both as they were before.
    calm: (u64, u64),
    old: bool,
    /// The new picture stops at the edge of the screen, 16 pixels before the end of its half.
    short: bool,
    /// It is a pattern of 32 pixels: repeated every 224, it goes on without a break.
    pattern: bool,
}

fn hash(d: &[u8]) -> u64 { let mut h = DefaultHasher::new(); h.write(d); h.finish() }

impl Halves {
    /// Once for each picture. `bg` is a text background with the register `control`.
    pub(crate) fn look(&mut self, bg: usize, control: u16, x: u16, lines: &[u32; 4], vram: &[u8]) {
        let (m, now) = (&mut self.maps[bg], self.now);
        let c = control as usize;
        let at = (c >> 8 & 31) * HALF;
        // A few lines are a text box or a score, unless what is behind goes on
        let others = (0..4).any(|b| b != bg && self.slides[b].goes_on);
        let cut = lines[bg] >= if others { 8 } else { crate::ppu::CUT_LINES };
        if c & 0x4000 == 0 { self.slides[bg].look(control, x, &vram[at..at + HALF], cut) } else { self.slides[bg] = Slide::default() }
        if c & 0x4000 == 0 || at + 2 * HALF > 0x10000 { *m = Half::default(); return }
        let map = &vram[at..at + 2 * HALF];
        let size = if c & 0x80 != 0 { 64 } else { 32 };
        let tiles: Vec<u64> = map[HALF..].chunks_exact(2).map(|e| {
            let t = (c >> 2 & 3) * 0x4000 + (u16::from_le_bytes([e[0], e[1]]) as usize & 0x3FF) * size;
            // shortcut: a sum of the words, enough to see that a drawing is another one
            vram.get(t..t + size).filter(|_| t + size <= 0x10000).map_or(0, |d| d.chunks_exact(8).fold(0, |h: u64, w| h.rotate_left(9).wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ u64::from_le_bytes(w.try_into().unwrap())))
        }).collect();
        if m.control != control || m.map.is_empty() { *m = Half { control, map: map.to_vec(), tiles, first: now, drawings: now, second: now, ..Half::default() }; return }
        let changed = |half: usize| map[half * HALF..][..HALF].chunks_exact(2).zip(m.map[half * HALF..][..HALF].chunks_exact(2)).filter(|(a, b)| a != b).count();
        let (first, second) = (changed(0) >= MANY, changed(1) >= MANY / 4);
        let drawings = !second && tiles.iter().zip(&m.tiles).filter(|(a, b)| a != b).count() >= MANY;
        if first {
            m.first = now;
            let side = |d: &[u8]| -> Vec<u8> { d[..HALF].chunks_exact(64).flat_map(|r| r[60..].to_vec()).collect() };
            let (new, old) = (side(map), side(&m.map));
            // As it was, or empty: the same entry on the lines of the screen
            m.short = new.iter().zip(&old).filter(|(a, b)| a != b).count() < 16 || new[..20 * 4].chunks_exact(2).filter(|e| **e == new[..2]).count() >= 36;
            m.pattern = map[..20 * 64].chunks_exact(64).all(|r| r[..52] == r[8..60]);
        }
        if second { m.second = now }
        if drawings { m.drawings = now }
        let sign = || (hash(&map[..HALF]), tiles.iter().fold(0, |h: u64, t| h.rotate_left(5) ^ t));
        if m.old {
            // The picture from before is back, both halves go together again
            if second || sign() == m.calm { (m.old, m.second) = (false, now) }
        } else if m.first.max(m.drawings) == now && m.first.abs_diff(m.drawings) <= TOGETHER && now - m.second > TOGETHER { m.old = true }
        else if now - m.first.max(m.drawings).max(m.second) == TOGETHER + 1 { m.calm = sign() }
        m.map.copy_from_slice(map);
        m.tiles = tiles;
    }
    pub(crate) fn next(&mut self, lines: &[u32; 4]) {
        self.now += 1;
        // The ground of a level stops there, taller than the 48 lines of a text box: a sky that goes on alone is worse than nothing
        let ground = |b: usize| { let s = &self.slides[b]; s.streams && lines[b] >= 16 || s.moved == 0 && lines[b] > 48 };
        if (0..4).any(ground) {
            for s in self.slides.iter_mut().filter(|s| s.goes_on) { (s.streams, s.goes_on) = (true, false) }
        }
    }
    /// The register to draw a line that starts at `x` in the map. Bit 13 means nothing for a text background: here, that the
    /// margins repeat the first half; with bit 14, only the 240 pixels of the screen, or 224 with bit 15 of `x`.
    pub(crate) fn control(&self, bg: usize, control: u16, x: &mut u16) -> u16 {
        let m = &self.maps[bg];
        *x &= 511;
        if control & 0x4000 == 0 { return control & !0x2000 | if self.slides[bg].goes_on { 0x2000 } else { 0 } }
        if m.old && m.short && m.pattern && *x == 0 { *x = 0x8000; return control | 0x2000 }
        let x = *x;
        if !m.old || x > 16 { control & !0x2000 }
        else if m.short || control & 0x8000 != 0 { if x == 0 { control | 0x2000 } else { control & !0x2000 } }
        else { control & !0x4000 | 0x2000 }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_map_that_slides_goes_on_unless_the_game_writes_columns() {
        let mut vram = vec![0u8; 0x18000];
        let control = 8 << 8;
        let mut h = Halves::default();
        let mut x = 0;
        let mut slide = |v: &Vec<u8>, n: u32, by: u16, lines: u32| {
            let lines = [0, 0, 0, lines];
            for _ in 0..n { x = (x + by) & 511; h.look(3, control, x, &lines, v); h.next(&lines) }
            h.control(3, control, &mut 0)
        };
        assert_eq!(slide(&vram, 40, 0, 160), control);
        assert_eq!(slide(&vram, 10, 2, 48), control); // a text box
        assert_eq!(slide(&vram, 10, 2, 160), control | 0x2000);
        assert_eq!(slide(&vram, 10, 0, 0), control | 0x2000);
        for r in 0..32 { vram[0x4000 + r * 64] = 1 }
        assert_eq!(slide(&vram, 40, 2, 160), control);
    }
    #[test]
    fn a_sky_does_not_go_on_beside_a_ground_that_stops() {
        let vram = vec![0u8; 0x18000];
        let (sky, ground) = (8 << 8, 9 << 8);
        for (tall, control) in [(48, sky | 0x2000), (54, sky)] {
            let mut h = Halves::default();
            for x in 0..40 {
                let lines = [0, 0, tall, 160];
                h.look(2, ground, 0, &lines, &vram);
                h.look(3, sky, x, &lines, &vram);
                h.next(&lines);
            }
            assert_eq!(h.control(3, sky, &mut 0), control);
        }
    }
    #[test]
    fn a_half_left_behind_is_seen_until_the_picture_comes_back() {
        let mut vram = vec![0u8; 0x18000];
        let control = 0x4000 | 8 << 8; // map at 0x4000, drawings at 0
        let fill = |v: &mut Vec<u8>, half: usize, tile: u8| for e in v[0x4000 + half * HALF..][..HALF].chunks_exact_mut(2) { e[0] = tile };
        let draw = |v: &mut Vec<u8>, tile: usize, color: u8| v[tile * 32..][..32].fill(color);
        let mut h = Halves::default();
        let mut wait = |v: &Vec<u8>, n: u32| { for _ in 0..n { h.look(3, control, 0, &[0; 4], v); h.next(&[0; 4]) } h.control(3, control, &mut 0) };
        (fill(&mut vram, 0, 1), fill(&mut vram, 1, 2));
        (draw(&mut vram, 1, 0x11), draw(&mut vram, 2, 0x22));
        assert_eq!(wait(&vram, 40), control);
        // An animated drawing, or a new half with its own drawings, is not that
        draw(&mut vram, 2, 0x23);
        assert_eq!(wait(&vram, 40), control);
        // The attack: another first half, and drawings over the ones of the second
        draw(&mut vram, 2, 0x55);
        wait(&vram, 3);
        fill(&mut vram, 0, 3);
        for (i, e) in vram[0x4000..][..HALF].chunks_exact_mut(64).enumerate() { e[60] = i as u8 } // up to the end of the half
        assert_eq!(wait(&vram, 40), 0x2000 | 8 << 8);
        // The first picture again
        (fill(&mut vram, 0, 1), draw(&mut vram, 2, 0x23));
        assert_eq!(wait(&vram, 40), control);
        // The same attack, only as wide as the screen
        draw(&mut vram, 2, 0x55);
        fill(&mut vram, 0, 3);
        for r in vram[0x4000..][..HALF].chunks_exact_mut(64) { r[60] = 1; r[62] = 1 }
        assert_eq!(wait(&vram, 40), control | 0x2000);
        (fill(&mut vram, 0, 1), draw(&mut vram, 2, 0x23));
        assert_eq!(wait(&vram, 40), control);
        // Two halves changed together
        (fill(&mut vram, 0, 5), fill(&mut vram, 1, 6));
        assert_eq!(wait(&vram, 40), control);
    }
}
