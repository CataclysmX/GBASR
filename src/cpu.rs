//! ARM7TDMI semantics, shared by the generated code (constant opcodes, via `t::<OP>` / `a::<OP>`)
//! and by the fallback interpreter (`t_exec` / `a_exec`).
use crate::Gba;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum T { Shift, AddSub, Imm, Alu, Hi, LdrPc, LdStr, LdStI, LdStH, LdStSp, Adr, AddSp, PushPop, LdmStm, Bcc, Swi, B, Bl1, Bl2, Und }
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum A { Bx, B, Dp, Mul, Mull, Swp, LdStH, LdSt, Ldm, Mrs, Msr, Swi, Und }

pub const fn t_fmt(op: u32) -> T {
    match op >> 12 {
        0 | 1 => if op >> 11 & 3 == 3 { T::AddSub } else { T::Shift },
        2 | 3 => T::Imm,
        4 => if op & 0x800 != 0 { T::LdrPc } else if op & 0x400 != 0 { T::Hi } else { T::Alu },
        5 => T::LdStr,
        6 | 7 => T::LdStI,
        8 => T::LdStH,
        9 => T::LdStSp,
        10 => T::Adr,
        11 => if op & 0xF00 == 0 { T::AddSp } else if op & 0x600 == 0x400 { T::PushPop } else { T::Und },
        12 => T::LdmStm,
        13 => match op >> 8 & 15 { 15 => T::Swi, 14 => T::Und, _ => T::Bcc },
        14 => if op & 0x800 != 0 { T::Und } else { T::B },
        _ => if op & 0x800 != 0 { T::Bl2 } else { T::Bl1 },
    }
}

pub const fn a_fmt(op: u32) -> A {
    match op >> 25 & 7 {
        0 => {
            if op & 0x0FFF_FFF0 == 0x012F_FF10 { return A::Bx }
            if op & 0x90 == 0x90 {
                if op & 0x60 != 0 { return if op & 0x10_0040 == 0x40 { A::Und } else { A::LdStH } }
                if op & 0x01C0_0000 == 0 { return A::Mul }
                if op & 0x0180_0000 == 0x0080_0000 { return A::Mull }
                return if op & 0x01B0_0F00 == 0x0100_0000 { A::Swp } else { A::Und };
            }
            if op & 0x0190_0000 == 0x0100_0000 {
                return if op & 0xF0 != 0 { A::Und } else if op & 0x20_0000 != 0 { A::Msr } else { A::Mrs };
            }
            A::Dp
        }
        1 => if op & 0x0190_0000 == 0x0100_0000 {
            if op & 0x20_0000 != 0 { A::Msr } else { A::Und }
        } else { A::Dp },
        2 => A::LdSt,
        3 => if op & 0x10 != 0 { A::Und } else { A::LdSt },
        4 => A::Ldm,
        5 => A::B,
        7 => if op & 0x0100_0000 != 0 { A::Swi } else { A::Und },
        _ => A::Und,
    }
}

/// Added to the cost of a conditional branch when it is taken.
pub const TAKEN: (i32, Fetch) = (2, Fetch { seq: 1, jump: 1, data: 0 });
/// Accesses made to fetch code: sequential halfwords, jumps (a non-sequential halfword), and data
/// accesses, which break the sequence. The cost of each depends on the memory and on WAITCNT.
#[derive(Default, Clone, Copy)]
pub struct Fetch { pub seq: i32, pub jump: i32, pub data: i32 }
pub const fn t_fetch(op: u32) -> Fetch {
    let jump = (t_flow(op) && !matches!(t_fmt(op), T::Bcc)) as i32;
    let data = matches!(t_fmt(op), T::LdrPc | T::LdStr | T::LdStI | T::LdStH | T::LdStSp | T::PushPop | T::LdmStm) as i32;
    Fetch { seq: 1 + jump, jump, data }
}
pub const fn a_fetch(op: u32) -> Fetch {
    let jump = (a_flow(op) && op >> 28 == 14) as i32;
    Fetch { seq: 2 + 3 * jump, jump, data: matches!(a_fmt(op), A::LdStH | A::LdSt | A::Swp | A::Ldm) as i32 }
}

/// Extra cycles per cartridge access, from WAITCNT.
// shortcut: wait state 0 stands for all three mirrors, and prefetch is an average; upgrade for cycle-exact games
#[derive(Clone, Copy)]
pub struct Waits { pub seq: i32, pub jump: i32, pub data: i32, pub rom16: i32, pub rom32: i32, pub sram: i32 }
impl Waits {
    pub fn new(cnt: u16) -> Waits {
        let first = |v: u16| [4, 3, 2, 8][(v & 3) as usize];
        let (n, s) = (first(cnt >> 2), if cnt & 0x10 != 0 { 1 } else { 2 });
        let prefetch = cnt & 0x4000 != 0;
        Waits {
            seq: if prefetch { 1 } else { s }, jump: n, data: if prefetch { 0 } else { n - s },
            rom16: n, rom32: n + s + 1, sram: first(cnt),
        }
    }
}

/// Cycles of one instruction, fetch from fast memory included.
pub const fn t_cost(op: u32) -> i32 {
    match t_fmt(op) {
        T::LdrPc | T::LdStr | T::LdStI | T::LdStH | T::LdStSp | T::Hi | T::B | T::Bl2 => 3,
        T::PushPop | T::LdmStm => 2 + 2 * (op & 0xFF).count_ones() as i32,
        _ => 1,
    }
}
pub const fn a_cost(op: u32) -> i32 {
    match a_fmt(op) {
        A::B | A::Bx if op >> 28 != 14 => 1, // see TAKEN
        A::LdStH | A::LdSt | A::Swp | A::Mull | A::B | A::Bx | A::Mul => 3,
        A::Ldm => 2 + (op & 0xFFFF).count_ones() as i32,
        _ => 1,
    }
}

/// Can this instruction write `g.next`?
pub const fn t_flow(op: u32) -> bool {
    match t_fmt(op) {
        T::Hi => op >> 8 & 3 == 3 || (op & 0x87 == 0x87 && op >> 8 & 3 != 1),
        T::PushPop => op & 0x900 == 0x900,
        T::LdmStm => op & 0x8FF == 0x800,
        T::Bcc | T::Swi | T::B | T::Bl2 | T::Und => true,
        _ => false,
    }
}
pub const fn a_flow(op: u32) -> bool {
    let d15 = op >> 12 & 15 == 15;
    match a_fmt(op) {
        A::Bx | A::B | A::Swi | A::Und => true,
        A::Dp => d15 && op >> 23 & 3 != 2,
        A::LdStH | A::LdSt => d15 && op & 0x10_0000 != 0,
        A::Ldm => op & 0x10_0000 != 0 && (op & 0x8000 != 0 || op & 0xFFFF == 0),
        _ => false,
    }
}

/// Barrel shifter; only `c` is updated. `by_reg`: the amount comes from a register (0 = no shift).
#[inline(always)]
fn shift(kind: u32, v: u32, mut n: u32, by_reg: bool, c: &mut bool) -> u32 {
    if by_reg { n &= 255; if n == 0 { return v } }
    match kind & 3 {
        0 => {
            if n == 0 { return v }
            if n > 32 { *c = false; return 0 }
            *c = v >> (32 - n) & 1 != 0;
            if n == 32 { 0 } else { v << n }
        }
        1 => {
            if n == 0 { n = 32 }
            if n > 32 { *c = false; return 0 }
            *c = v >> (n - 1) & 1 != 0;
            if n == 32 { 0 } else { v >> n }
        }
        2 => {
            if n == 0 || n > 31 { *c = v >> 31 != 0; return ((v as i32) >> 31) as u32 }
            *c = v >> (n - 1) & 1 != 0;
            ((v as i32) >> n) as u32
        }
        _ => {
            if n == 0 { let r = (*c as u32) << 31 | v >> 1; *c = v & 1 != 0; return r } // RRX
            let r = v.rotate_right(n & 31);
            *c = r >> 31 != 0;
            r
        }
    }
}

const fn sext(v: u32, bits: u32) -> u32 { (((v << (32 - bits)) as i32) >> (32 - bits)) as u32 }

impl Gba {
    #[inline(always)]
    fn nz(&mut self, v: u32) { self.n = v; self.z = v }
    #[inline(always)]
    fn adc(&mut self, a: u32, b: u32, c: bool, s: bool) -> u32 {
        let w = a as u64 + b as u64 + c as u64;
        let r = w as u32;
        if s { self.nz(r); self.c = w >> 32 != 0; self.v = (!(a ^ b) & (a ^ r)) >> 31 != 0 }
        r
    }
    #[inline(always)]
    fn sub(&mut self, a: u32, b: u32, s: bool) -> u32 { self.adc(a, !b, true, s) }
    #[inline(always)]
    pub fn cond(&self, c: u32) -> bool {
        let (n, z) = (self.n >> 31 != 0, self.z == 0);
        let r = match c >> 1 {
            0 => z,
            1 => self.c,
            2 => n,
            3 => self.v,
            4 => self.c && !z,
            5 => n == self.v,
            6 => !z && n == self.v,
            _ => return true,
        };
        r ^ (c & 1 != 0)
    }
    fn ldr(&mut self, a: u32) -> u32 { self.rd32(a).rotate_right((a & 3) * 8) }
    fn ldrh(&mut self, a: u32) -> u32 { self.rd16(a).rotate_right((a & 1) * 8) }
    fn ldrsh(&mut self, a: u32) -> u32 { if a & 1 != 0 { sext(self.rd8(a), 8) } else { sext(self.rd16(a), 16) } }
    #[inline(always)]
    fn bx(&mut self, a: u32) { self.thumb = a & 1 != 0; self.jump(a) }
    #[inline(always)]
    fn jump(&mut self, a: u32) { self.next = a & if self.thumb { !1 } else { !3 } }
}

/// Thumb instruction with a compile-time opcode.
#[inline]
pub fn t<const OP: u32>(g: &mut Gba, pc: u32) { t_op(g, const { t_fmt(OP) }, OP, pc) }
/// ARM instruction with a compile-time opcode; the caller checks the condition.
#[inline]
pub fn a<const OP: u32>(g: &mut Gba, pc: u32) { a_op(g, const { a_fmt(OP) }, OP, pc) }
pub(crate) fn t_exec(g: &mut Gba, op: u32, pc: u32) { t_op(g, t_fmt(op), op, pc) }
pub(crate) fn a_exec(g: &mut Gba, op: u32, pc: u32) { a_op(g, a_fmt(op), op, pc) }

#[inline(always)]
fn t_op(g: &mut Gba, fmt: T, op: u32, pc: u32) {
    let (d, s, imm8) = ((op & 7) as usize, (op >> 3 & 7) as usize, op & 255);
    let d8 = (op >> 8 & 7) as usize;
    let imm5 = op >> 6 & 31;
    if matches!(fmt, T::LdStr | T::LdStI | T::LdStH) { g.r[15] = pc.wrapping_add(4) } // see `open_bus`
    match fmt {
        T::Shift => {
            let mut c = g.c;
            let r = shift(op >> 11, g.r[s], imm5, false, &mut c);
            g.c = c; g.r[d] = r; g.nz(r);
        }
        T::AddSub => {
            let (x, y) = (g.r[s], if op & 0x400 != 0 { op >> 6 & 7 } else { g.r[(op >> 6 & 7) as usize] });
            g.r[d] = if op & 0x200 != 0 { g.sub(x, y, true) } else { g.adc(x, y, false, true) };
        }
        T::Imm => match op >> 11 & 3 {
            0 => { g.r[d8] = imm8; g.nz(imm8) }
            1 => { g.sub(g.r[d8], imm8, true); }
            2 => g.r[d8] = g.adc(g.r[d8], imm8, false, true),
            _ => g.r[d8] = g.sub(g.r[d8], imm8, true),
        },
        T::Alu => {
            let (x, y) = (g.r[d], g.r[s]);
            let mut c = g.c;
            let r = match op >> 6 & 15 {
                0 => x & y,
                1 => x ^ y,
                2 => shift(0, x, y, true, &mut c),
                3 => shift(1, x, y, true, &mut c),
                4 => shift(2, x, y, true, &mut c),
                5 => { g.r[d] = g.adc(x, y, c, true); return }
                6 => { g.r[d] = g.adc(x, !y, c, true); return }
                7 => shift(3, x, y, true, &mut c),
                8 => { g.nz(x & y); return }
                9 => { g.r[d] = g.sub(0, y, true); return }
                10 => { g.sub(x, y, true); return }
                11 => { g.adc(x, y, false, true); return }
                12 => x | y,
                13 => x.wrapping_mul(y),
                14 => x & !y,
                _ => !y,
            };
            g.c = c; g.r[d] = r; g.nz(r);
        }
        T::Hi => {
            g.r[15] = pc.wrapping_add(4);
            let d = d | (op >> 4 & 8) as usize;
            let y = g.r[(op >> 3 & 15) as usize];
            let r = match op >> 8 & 3 {
                0 => g.r[d].wrapping_add(y),
                1 => { g.sub(g.r[d], y, true); return }
                2 => y,
                _ => { g.bx(y); return }
            };
            if d == 15 { g.jump(r) } else { g.r[d] = r }
        }
        T::LdrPc => g.r[d8] = g.rd32((pc.wrapping_add(4) & !3).wrapping_add(imm8 * 4)),
        T::LdStr => {
            let a = g.r[s].wrapping_add(g.r[(op >> 6 & 7) as usize]);
            match op >> 9 & 7 {
                0 => g.wr32(a, g.r[d]),
                1 => g.wr16(a, g.r[d]),
                2 => g.wr8(a, g.r[d]),
                3 => g.r[d] = sext(g.rd8(a), 8),
                4 => g.r[d] = g.ldr(a),
                5 => g.r[d] = g.ldrh(a),
                6 => g.r[d] = g.rd8(a),
                _ => g.r[d] = g.ldrsh(a),
            }
        }
        T::LdStI => match op >> 11 & 3 {
            0 => g.wr32(g.r[s].wrapping_add(imm5 * 4), g.r[d]),
            1 => g.r[d] = g.ldr(g.r[s].wrapping_add(imm5 * 4)),
            2 => g.wr8(g.r[s].wrapping_add(imm5), g.r[d]),
            _ => g.r[d] = g.rd8(g.r[s].wrapping_add(imm5)),
        },
        T::LdStH => {
            let a = g.r[s].wrapping_add(imm5 * 2);
            if op & 0x800 != 0 { g.r[d] = g.ldrh(a) } else { g.wr16(a, g.r[d]) }
        }
        T::LdStSp => {
            let a = g.r[13].wrapping_add(imm8 * 4);
            if op & 0x800 != 0 { g.r[d8] = g.ldr(a) } else { g.wr32(a, g.r[d8]) }
        }
        T::Adr => {
            let b = if op & 0x800 != 0 { g.r[13] } else { pc.wrapping_add(4) & !3 };
            g.r[d8] = b.wrapping_add(imm8 * 4);
        }
        T::AddSp => {
            let i = (op & 127) * 4;
            g.r[13] = if op & 0x80 != 0 { g.r[13].wrapping_sub(i) } else { g.r[13].wrapping_add(i) };
        }
        T::PushPop => {
            if op & 0x800 != 0 {
                let mut a = g.r[13];
                for i in 0..8 { if op >> i & 1 != 0 { g.r[i] = g.rd32(a); a = a.wrapping_add(4) } }
                if op & 0x100 != 0 { let t = g.rd32(a); g.jump(t); a = a.wrapping_add(4) }
                g.r[13] = a;
            } else {
                let mut a = g.r[13].wrapping_sub(4 * (op & 0x1FF).count_ones());
                g.r[13] = a;
                for i in 0..8 { if op >> i & 1 != 0 { g.wr32(a, g.r[i]); a = a.wrapping_add(4) } }
                if op & 0x100 != 0 { g.wr32(a, g.r[14]) }
            }
        }
        T::LdmStm => {
            let mut a = g.r[d8];
            let end = a.wrapping_add(4 * imm8.count_ones());
            if imm8 == 0 { // hardware quirk: transfers r15, base += 0x40
                if op & 0x800 != 0 { let t = g.rd32(a); g.jump(t) } else { g.wr32(a, pc.wrapping_add(6)) }
                g.r[d8] = a.wrapping_add(0x40);
            } else if op & 0x800 != 0 {
                g.r[d8] = end;
                for i in 0..8 { if op >> i & 1 != 0 { g.r[i] = g.rd32(a); a = a.wrapping_add(4) } }
            } else {
                for i in 0..8 { if op >> i & 1 != 0 { g.wr32(a, g.r[i]); a = a.wrapping_add(4); g.r[d8] = end } }
            }
        }
        T::Bcc => if g.cond(op >> 8 & 15) { g.next = t_target(op, pc) },
        T::Swi => g.swi(imm8),
        T::B => g.next = t_target(op, pc),
        T::Bl1 => g.r[14] = pc.wrapping_add(4).wrapping_add(sext(op & 0x7FF, 11) << 12),
        T::Bl2 => {
            let t = g.r[14].wrapping_add((op & 0x7FF) * 2);
            g.r[14] = pc.wrapping_add(2) | 1;
            g.next = t & !1;
        }
        T::Und => g.undefined(op, pc),
    }
}

/// Target of a Thumb B / Bcc, or of an ARM B / BL.
pub const fn t_target(op: u32, pc: u32) -> u32 {
    let off = if op >> 12 == 13 { sext(op & 255, 8) } else { sext(op & 0x7FF, 11) };
    pc.wrapping_add(4).wrapping_add(off << 1)
}
pub const fn a_target(op: u32, pc: u32) -> u32 { pc.wrapping_add(8).wrapping_add(sext(op & 0xFF_FFFF, 24) << 2) }

#[inline(always)]
fn a_op(g: &mut Gba, fmt: A, op: u32, pc: u32) {
    g.r[15] = pc.wrapping_add(8);
    let (n, d, m, s) = ((op >> 16 & 15) as usize, (op >> 12 & 15) as usize, (op & 15) as usize, (op >> 8 & 15) as usize);
    let bit = |b: u32| op >> b & 1 != 0;
    match fmt {
        A::Bx => g.bx(g.r[m]),
        A::B => {
            if bit(24) { g.r[14] = pc.wrapping_add(4) }
            g.next = a_target(op, pc);
        }
        A::Dp => {
            let mut c = g.c;
            let mut x = g.r[n];
            let y = if bit(25) {
                let rot = op >> 7 & 30;
                let y = (op & 255).rotate_right(rot);
                if rot != 0 { c = y >> 31 != 0 }
                y
            } else {
                let by_reg = bit(4);
                let mut y = g.r[m];
                if by_reg { if m == 15 { y = y.wrapping_add(4) } if n == 15 { x = x.wrapping_add(4) } }
                shift(op >> 5, y, if by_reg { g.r[s] } else { op >> 7 & 31 }, by_reg, &mut c)
            };
            let f = bit(20) && d != 15;
            let k = op >> 21 & 15;
            let test = k >> 2 == 2;
            let old_c = g.c;
            let (r, logic) = match k {
                0 | 8 => (x & y, true),
                1 | 9 => (x ^ y, true),
                2 => (g.sub(x, y, f), false),
                3 => (g.sub(y, x, f), false),
                4 => (g.adc(x, y, false, f), false),
                5 => (g.adc(x, y, old_c, f), false),
                6 => (g.adc(x, !y, old_c, f), false),
                7 => (g.adc(y, !x, old_c, f), false),
                10 => (g.sub(x, y, true), false),
                11 => (g.adc(x, y, false, true), false),
                12 => (x | y, true),
                13 => (y, true),
                14 => (x & !y, true),
                _ => (!y, true),
            };
            if logic && (f || test) { g.nz(r); g.c = c }
            // ARMv4: CMP & co. with Rd = r15 also restore the CPSR
            if test { if d == 15 { g.set_cpsr(g.spsr) } return }
            if d == 15 { if bit(20) { g.set_cpsr(g.spsr) } g.jump(r) } else { g.r[d] = r }
        }
        A::Mul => {
            let mut r = g.r[m].wrapping_mul(g.r[s]);
            if bit(21) { r = r.wrapping_add(g.r[d]) }
            g.r[n] = r;
            if bit(20) { g.nz(r) }
        }
        A::Mull => {
            let (x, y) = (g.r[m], g.r[s]);
            let mut r = if bit(22) { (x as i32 as i64 * y as i32 as i64) as u64 } else { x as u64 * y as u64 };
            if bit(21) { r = r.wrapping_add((g.r[n] as u64) << 32 | g.r[d] as u64) }
            g.r[d] = r as u32;
            g.r[n] = (r >> 32) as u32;
            if bit(20) { g.n = (r >> 32) as u32; g.z = (r != 0) as u32 }
        }
        A::Swp => {
            let (a, v) = (g.r[n], g.r[m]);
            g.r[d] = if bit(22) { let t = g.rd8(a); g.wr8(a, v); t } else { let t = g.ldr(a); g.wr32(a, v); t };
        }
        A::LdStH | A::LdSt => {
            let half = fmt == A::LdStH;
            let off = if half {
                if bit(22) { op >> 4 & 0xF0 | op & 15 } else { g.r[m] }
            } else if bit(25) {
                shift(op >> 5, g.r[m], op >> 7 & 31, false, &mut { g.c })
            } else { op & 0xFFF };
            let b = g.r[n];
            let w = if bit(23) { b.wrapping_add(off) } else { b.wrapping_sub(off) };
            let a = if bit(24) { w } else { b };
            let wb = !bit(24) || bit(21);
            if bit(20) {
                let v = if half {
                    match op >> 5 & 3 { 1 => g.ldrh(a), 2 => sext(g.rd8(a), 8), _ => g.ldrsh(a) }
                } else if bit(22) { g.rd8(a) } else { g.ldr(a) };
                if wb { g.r[n] = w }
                if d == 15 { g.jump(v) } else { g.r[d] = v }
            } else {
                let v = if d == 15 { pc.wrapping_add(12) } else { g.r[d] };
                if half { g.wr16(a, v) } else if bit(22) { g.wr8(a, v) } else { g.wr32(a, v) }
                if wb { g.r[n] = w }
            }
        }
        A::Ldm => {
            let mut list = op & 0xFFFF;
            let (up, load, wb) = (bit(23), bit(20), bit(21));
            let user = bit(22) && !(load && list & 0x8000 != 0);
            let size = if list != 0 { 4 * list.count_ones() } else { 0x40 };
            if list == 0 { list = 0x8000 }
            let b = g.r[n];
            let end = if up { b.wrapping_add(size) } else { b.wrapping_sub(size) };
            let mut a = if up { b } else { end };
            if bit(24) == up { a = a.wrapping_add(4) }
            let old = g.mode;
            if user { g.set_mode(0x1F) }
            if load {
                if wb && list >> n & 1 == 0 { g.r[n] = end }
                for i in 0..15 { if list >> i & 1 != 0 { g.r[i] = g.rd32(a); a = a.wrapping_add(4) } }
                if list & 0x8000 != 0 {
                    let t = g.rd32(a);
                    if bit(22) { g.set_cpsr(g.spsr) }
                    g.jump(t);
                }
            } else {
                for i in 0..16 { if list >> i & 1 != 0 {
                    g.wr32(a, if i == 15 { pc.wrapping_add(12) } else { g.r[i] });
                    a = a.wrapping_add(4);
                    if wb { g.r[n] = end }
                } }
            }
            if user { g.set_mode(old) }
        }
        A::Mrs => g.r[d] = if bit(22) { g.spsr } else { g.cpsr() },
        A::Msr => {
            let v = if bit(25) { (op & 255).rotate_right(op >> 7 & 30) } else { g.r[m] };
            let mut mask = if bit(16) { 0xFF } else { 0 } | if bit(19) { 0xFF00_0000 } else { 0 };
            if bit(22) { g.spsr = g.spsr & !mask | v & mask; return }
            if g.mode & 31 == 16 { mask &= 0xFF00_0000 }
            mask &= !0x20;
            g.set_cpsr(g.cpsr() & !mask | v & mask);
        }
        A::Swi => g.swi(op >> 16 & 255),
        A::Und => g.undefined(op, pc),
    }
}
