//! High-level replacement for the BIOS: interrupts entry/exit and software interrupts.
use crate::Gba;

const IRQ_RETURN: u32 = 0x138;

impl Gba {
    pub(crate) fn enter_irq(&mut self) {
        let (cpsr, ret) = (self.cpsr(), self.next.wrapping_add(4));
        self.set_mode(0x92);
        self.spsr = cpsr;
        self.thumb = false;
        let sp = self.r[13].wrapping_sub(24);
        for (i, v) in [self.r[0], self.r[1], self.r[2], self.r[3], self.r[12], ret].into_iter().enumerate() {
            self.wr32(sp + 4 * i as u32, v);
        }
        self.r[13] = sp;
        self.r[0] = 0x0400_0000;
        self.r[14] = IRQ_RETURN;
        self.bios_latch = 0xE25E_F004;
        self.next = self.rd32(0x0300_7FFC) & !3;
    }
    /// The game jumped into the BIOS area.
    pub(crate) fn bios_return(&mut self, pc: u32) {
        assert!(pc == IRQ_RETURN, "jump to {pc:08x}, mode {:x}, registers {:08x?}", self.mode, self.r);
        let sp = self.r[13];
        for (i, r) in [0, 1, 2, 3, 12, 14].into_iter().enumerate() { self.r[r] = self.rd32(sp + 4 * i as u32) }
        self.bios_latch = 0xE55E_C002;
        self.r[13] = sp + 24;
        self.next = self.r[14].wrapping_sub(4);
        self.set_cpsr(self.spsr);
    }

    pub(crate) fn swi(&mut self, n: u32) {
        let [r0, r1, r2, r3] = [self.r[0], self.r[1], self.r[2], self.r[3]];
        self.cyc -= 40;
        self.bios_latch = 0xE3A0_2004;
        let before = self.cyc;
        match n {
            0 => {
                let flag = self.rd8(0x0300_7FFA);
                self.iwram[0x7E00..].fill(0);
                self.reset_stacks();
                self.next = if flag == 0 { 0x0800_0000 } else { 0x0200_0000 };
            }
            1 => self.ram_reset(r0),
            2 | 3 => { self.halted = true; self.kick() }
            4 => self.intr_wait(r0 != 0, r1),
            5 => self.intr_wait(true, 1),
            6 => self.div(r0, r1),
            7 => self.div(r1, r0),
            8 => self.r[0] = r0.isqrt(),
            9 => self.r[0] = arctan(r0 as i16 as i32) as u32,
            10 => self.r[0] = arctan2(r0 as i16 as i32, r1 as i16 as i32) as u32 & 0xFFFF,
            11 | 12 => {
                let word = n == 12 || r2 & 1 << 26 != 0;
                let count = r2 & 0x1F_FFFF;
                let count = if n == 12 { (count + 7) & !7 } else { count };
                let size = if word { 4 } else { 2 };
                let (mut s, mut d) = (r0 & !(size - 1), r1 & !(size - 1));
                for _ in 0..count {
                    if word { let v = self.rd32(s); self.wr32(d, v) } else { let v = self.rd16(s); self.wr16(d, v) }
                    if r2 & 1 << 24 == 0 { s += size }
                    d += size;
                }
                self.cyc -= (count * if word { 3 } else { 4 }) as i32;
            }
            13 => self.r[0] = 0xBAAE_187F,
            14 => for i in 0..r2 {
                let (s, d) = (r0 + i * 20, r1 + i * 16);
                let (cx, cy) = (self.rd32(s), self.rd32(s + 4));
                let v: [i32; 4] = std::array::from_fn(|k| self.rd16(s + 8 + 2 * k as u32) as i16 as i32);
                let ang = self.rd16(s + 16);
                let m = matrix(v[2], v[3], ang);
                for (k, x) in m.iter().enumerate() { self.wr16(d + 2 * k as u32, *x as u32) }
                self.wr32(d + 8, cx.wrapping_sub((m[0] * v[0] + m[1] * v[1]) as u32));
                self.wr32(d + 12, cy.wrapping_sub((m[2] * v[0] + m[3] * v[1]) as u32));
            },
            15 => for i in 0..r2 {
                let s = r0 + i * 8;
                let (sx, sy, ang) = (self.rd16(s) as i16 as i32, self.rd16(s + 2) as i16 as i32, self.rd16(s + 4));
                for (k, x) in matrix(sx, sy, ang).iter().enumerate() {
                    self.wr16(r1 + (i * 4 + k as u32) * r3, *x as u32);
                }
            },
            16 => {
                let (len, sw, dw, base) = (self.rd16(r2), self.rd8(r2 + 2), self.rd8(r2 + 3), self.rd32(r2 + 4));
                let (mut d, mut acc, mut bits) = (r1, 0, 0);
                for i in 0..len {
                    let b = self.rd8(r0 + i);
                    for k in 0..8 / sw {
                        let mut v = b >> (k * sw) & ((1 << sw) - 1);
                        if v != 0 || base >> 31 != 0 { v = v.wrapping_add(base & 0x7FFF_FFFF) }
                        acc |= v << bits;
                        bits += dw;
                        if bits >= 32 { self.wr32(d, acc); d += 4; acc = 0; bits = 0 }
                    }
                }
            }
            17 | 18 => { let v = self.lz77(r0); self.emit(r1, &v, n == 18) }
            19 => { let v = self.huffman(r0); self.emit(r1, &v, true) }
            20 | 21 => { let v = self.rle(r0); self.emit(r1, &v, n == 21) }
            22..=24 => {
                let len = self.rd32(r0) >> 8;
                let step = if n == 24 { 2 } else { 1 };
                let (mut v, mut sum) = (Vec::new(), 0u32);
                for i in (0..len).step_by(step) {
                    if n == 24 {
                        sum = sum.wrapping_add(self.rd16(r0 + 4 + i));
                        v.extend((sum as u16).to_le_bytes());
                    } else { sum = sum.wrapping_add(self.rd8(r0 + 4 + i)); v.push(sum as u8) }
                }
                self.emit(r1, &v, n != 22);
            }
            25 => self.io[0x44] = if r0 != 0 { 0x200 } else { 0 },
            // Sends a program to the console at the other end of the cable, which has already answered
            37 if self.wire.is_some() => {
                self.multiboot = Some([self.rd32(r0 + 0x20), self.rd32(r0 + 0x24)]);
                self.r[0] = 0;
                self.stop_at = 0;
                self.kick();
            }
            31 => {
                let f = self.rd32(r0 + 4) as f64;
                self.r[0] = (f / 2f64.powf((180.0 - r1 as f64 - r2 as f64 / 256.0) / 12.0)) as u32;
            }
            _ => eprintln!("warning: BIOS call {n:#x} ignored (from {:08x})", self.next),
        }
        // Copies and decompressions can last most of a frame: Pokémon loses the link if its timer waits for the end
        if matches!(n, 11 | 12 | 17..=24) && self.busy.0 == 0 {
            self.busy = ((before - self.cyc) as u64, self.next);
            self.cyc = before;
            self.kick();
        }
    }

    /// Re-executes the SWI after each interrupt until the game's handler reports a wanted one.
    fn intr_wait(&mut self, discard: bool, wanted: u32) {
        let flags = self.rd16(0x0300_7FF8);
        self.io[0x104] = 1;
        let first = self.intr_wait.is_none();
        if flags & wanted != 0 && !(first && discard) {
            self.wr16(0x0300_7FF8, flags & !wanted);
            if let Some(r12) = self.intr_wait.take() { self.r[12] = r12 }
            return;
        }
        if first { self.wr16(0x0300_7FF8, flags & !wanted) }
        // Some interrupt handlers rely on the value the BIOS keeps in r12 here (Bubble Bobble)
        let r12 = std::mem::replace(&mut self.r[12], 0x0400_0000);
        self.intr_wait.get_or_insert(r12);
        self.halted = true;
        self.next = self.next.wrapping_sub(if self.thumb { 2 } else { 4 });
        self.kick();
    }

    fn div(&mut self, a: u32, b: u32) {
        let (a, b) = (a as i32, b as i32);
        // The real BIOS hangs or returns +-1 on a zero divisor
        let (q, r) = if b == 0 { (if a < 0 { -1 } else { 1 }, a) } else { (a.wrapping_div(b), a.wrapping_rem(b)) };
        (self.r[0], self.r[1], self.r[3]) = (q as u32, r as u32, q.unsigned_abs());
    }

    fn ram_reset(&mut self, f: u32) {
        self.io[0] = 0x80;
        if f & 1 != 0 { self.ewram.fill(0) }
        if f & 2 != 0 { self.iwram[..0x7E00].fill(0) }
        if f & 4 != 0 { self.pal.fill(0) }
        if f & 8 != 0 { self.vram.fill(0) }
        if f & 16 != 0 { self.oam.fill(0) }
        let mut clear = |r: std::ops::Range<u32>| for a in r.step_by(2) { self.wr16(0x0400_0000 + a, 0) };
        if f & 0x20 != 0 { clear(0x120..0x12C); clear(0x134..0x15A) }
        if f & 0x40 != 0 { clear(0x60..0x88); clear(0x90..0xA8) }
        if f & 0x80 != 0 { clear(4..0x60); clear(0xB0..0x110); clear(0x200..0x202); clear(0x204..0x20A) }
        if f & 0x20 != 0 { self.io[0x134 / 2] = 0x8000 }
        if f & 0x40 != 0 { self.io[0x44] = 0x200 }
        if f & 0x80 != 0 { for a in [0x20, 0x26, 0x30, 0x36] { self.io[a / 2] = 0x100 } }
    }

    fn emit(&mut self, d: u32, v: &[u8], half: bool) {
        self.cyc -= 8 * v.len() as i32;
        if half {
            for (i, c) in v.chunks(2).enumerate() {
                self.wr16(d + 2 * i as u32, c[0] as u32 | (*c.get(1).unwrap_or(&0) as u32) << 8);
            }
        } else {
            for (i, b) in v.iter().enumerate() { self.wr8(d + i as u32, *b as u32) }
        }
    }
    fn lz77(&mut self, mut s: u32) -> Vec<u8> {
        let len = (self.rd32(s) >> 8) as usize;
        s += 4;
        let mut v: Vec<u8> = Vec::with_capacity(len);
        while v.len() < len {
            let flags = self.rd8(s);
            s += 1;
            for b in (0..8).rev() {
                if v.len() >= len { break }
                if flags >> b & 1 == 0 { v.push(self.rd8(s) as u8); s += 1; continue }
                let (hi, lo) = (self.rd8(s), self.rd8(s + 1));
                s += 2;
                let back = ((hi & 15) << 8 | lo) as usize + 1;
                for _ in 0..(hi >> 4) + 3 {
                    if v.len() < len { v.push(if back <= v.len() { v[v.len() - back] } else { 0 }) }
                }
            }
        }
        v
    }
    fn rle(&mut self, mut s: u32) -> Vec<u8> {
        let len = (self.rd32(s) >> 8) as usize;
        s += 4;
        let mut v = Vec::with_capacity(len);
        while v.len() < len {
            let f = self.rd8(s);
            s += 1;
            if f & 0x80 != 0 {
                let b = self.rd8(s) as u8;
                s += 1;
                v.resize(v.len() + (f & 127) as usize + 3, b);
            } else {
                for _ in 0..=f { v.push(self.rd8(s) as u8); s += 1 }
            }
        }
        v.truncate(len);
        v
    }
    fn huffman(&mut self, s: u32) -> Vec<u8> {
        let head = self.rd32(s);
        let (bits, len) = (head & 15, (head >> 8) as usize);
        let root = s + 5;
        let mut data = s + 4 + (self.rd8(s + 4) + 1) * 2;
        let (mut v, mut acc, mut n, mut node) = (Vec::with_capacity(len + 4), 0u32, 0, root);
        while v.len() < len {
            let w = self.rd32(data);
            data += 4;
            for b in (0..32).rev() {
                let desc = self.rd8(node);
                let dir = w >> b & 1;
                let child = (node & !1) + (desc & 63) * 2 + 2 + dir;
                if desc & (0x80 >> dir) == 0 { node = child; continue }
                acc |= self.rd8(child) << n;
                n += bits;
                node = root;
                if n == 32 { v.extend(acc.to_le_bytes()); acc = 0; n = 0; if v.len() >= len { break } }
            }
        }
        v.truncate(len);
        v
    }
}

/// PA, PB, PC, PD for a scale and an angle (only the upper 8 bits count, as in the BIOS).
fn matrix(sx: i32, sy: i32, ang: u32) -> [i32; 4] {
    let (sin, cos) = ((ang >> 8 & 255) as f64 * std::f64::consts::PI / 128.0).sin_cos();
    let (sin, cos) = ((sin * 16384.0) as i32, (cos * 16384.0) as i32);
    [cos * sx >> 14, -(sin * sx >> 14), sin * sy >> 14, cos * sy >> 14]
}
fn arctan(t: i32) -> i32 {
    let a = -(t.wrapping_mul(t) >> 14);
    let b = [0x390, 0x91C, 0xFB6, 0x16AA, 0x2081, 0x3651, 0xA2F9].iter().fold(0xA9, |b, k| (b * a >> 14) + k);
    t.wrapping_mul(b) >> 16
}
fn arctan2(x: i32, y: i32) -> i32 {
    if y == 0 { return if x < 0 { 0x8000 } else { 0 } }
    if x == 0 { return if y < 0 { 0xC000 } else { 0x4000 } }
    if x.abs() >= y.abs() {
        arctan((y << 14) / x) + if x < 0 { 0x8000 } else if y < 0 { 0x10000 } else { 0 }
    } else {
        (if y < 0 { 0xC000 } else { 0x4000 }) - arctan((x << 14) / y)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn angles() {
        assert_eq!(arctan2(1, 0), 0);
        for (x, y, want) in [(100, 100, 0x2000), (-100, 100, 0x6000), (-100, -100, 0xA000), (100, -100, 0xE000), (0, 5, 0x4000)] {
            assert!((arctan2(x, y) - want).abs() <= 2, "{x},{y}: {:x}", arctan2(x, y));
        }
        assert_eq!(matrix(0x100, 0x100, 0x4000), [0, -0x100, 0x100, 0]);
    }
}
