//! Sound: two PCM FIFOs and the four Game Boy channels, mixed at 32768 Hz.
use std::collections::VecDeque;

pub const RATE: i32 = 32768;
const STEP: u32 = 512; // CPU cycles per output sample

#[derive(Default)]
struct Channel { on: bool, phase: u32, len: u32, vol: u32, env: u32 }

#[derive(Default)]
pub struct Apu {
    ch: [Channel; 4],
    clock: u32,
    ticks: u32,
    sweep_timer: u32,
    lfsr: u32,
    wave: [[u8; 16]; 2],
    fifo: [VecDeque<i8>; 2],
    pcm: [i32; 2],
    pub out: Vec<i16>,
}

impl Apu {
    pub fn active(&self) -> u32 { (0..4).map(|i| (self.ch[i].on as u32) << i).sum() }

    /// Next PCM sample; true when the FIFO wants more data.
    pub fn fifo_tick(&mut self, f: usize) -> bool {
        if let Some(s) = self.fifo[f].pop_front() { self.pcm[f] = s as i32 }
        self.fifo[f].len() <= 16
    }
    pub fn fifo_push(&mut self, f: usize, v: u8) { if self.fifo[f].len() < 32 { self.fifo[f].push_back(v as i8) } }

    // The CPU sees the wave bank that is not being played.
    fn cpu_bank(io: &[u16; 0x200]) -> usize { (!io[0x38] >> 6 & 1) as usize }
    pub fn wave_read(&self, io: &[u16; 0x200], i: usize) -> u32 {
        let w = &self.wave[Self::cpu_bank(io)];
        w[i * 2] as u32 | (w[i * 2 + 1] as u32) << 8
    }
    pub fn wave_write(&mut self, io: &[u16; 0x200], i: usize, v: u16, mask: u16) {
        let w = &mut self.wave[Self::cpu_bank(io)];
        if mask & 0xFF != 0 { w[i * 2] = v as u8 }
        if mask >> 8 != 0 { w[i * 2 + 1] = (v >> 8) as u8 }
    }

    /// Registers 0x60-0x8F, already stored in `io`.
    pub fn write(&mut self, io: &mut [u16; 0x200], i: usize, mask: u16) {
        // (length/envelope register, frequency/trigger register)
        const REGS: [(usize, usize); 4] = [(0x31, 0x32), (0x34, 0x36), (0x39, 0x3A), (0x3C, 0x3E)];
        for (k, &(env, trig)) in REGS.iter().enumerate() {
            let full = if k == 2 { 256 } else { 64 };
            if i == env && mask & 0xFF != 0 { self.ch[k].len = full - (io[i] as u32 & (full - 1)) }
            if i == env && k != 2 && io[i] >> 11 == 0 { self.ch[k].on = false }
            if i == trig && mask >> 8 != 0 && io[i] & 0x8000 != 0 {
                io[i] &= 0x7FFF;
                let c = &mut self.ch[k];
                c.on = if k == 2 { io[0x38] & 0x80 != 0 } else { io[env] >> 11 != 0 };
                if c.len == 0 { c.len = full }
                c.vol = io[env] as u32 >> 12;
                c.env = io[env] as u32 >> 8 & 7;
                if k == 0 { self.sweep_timer = io[0x30] as u32 >> 4 & 7 }
                if k >= 2 { c.phase = 0 }
                if k == 3 { self.lfsr = 0x7FFF }
            }
        }
        if i == 0x38 && io[i] & 0x80 == 0 { self.ch[2].on = false }
        if i == 0x41 {
            for f in 0..2 { if io[i] >> (11 + 4 * f) & 1 != 0 { self.fifo[f].clear(); self.pcm[f] = 0 } }
            io[i] &= !0x8800;
        }
        if i == 0x42 && io[i] & 0x80 == 0 { for c in &mut self.ch { c.on = false } }
    }

    /// 512 Hz frame sequencer.
    fn sequence(&mut self, io: &mut [u16; 0x200]) {
        self.ticks = self.ticks.wrapping_add(1);
        if self.ticks % 2 == 0 {
            for (k, r) in [0x32, 0x36, 0x3A, 0x3E].into_iter().enumerate() {
                let c = &mut self.ch[k];
                if io[r] & 0x4000 != 0 && c.len > 0 { c.len -= 1; if c.len == 0 { c.on = false } }
            }
        }
        let s = io[0x30] as u32;
        if self.ticks % 4 == 0 && self.ch[0].on && s >> 4 & 7 != 0 {
            self.sweep_timer = self.sweep_timer.saturating_sub(1);
            if self.sweep_timer == 0 {
                self.sweep_timer = s >> 4 & 7;
                let f = io[0x32] as u32 & 2047;
                let d = f >> (s & 7);
                let f = if s & 8 != 0 { f - d } else { f + d };
                if f > 2047 { self.ch[0].on = false } else if s & 7 != 0 { io[0x32] = io[0x32] & !2047 | f as u16 }
            }
        }
        if self.ticks % 8 == 0 {
            for (k, r) in [(0, 0x31), (1, 0x34), (3, 0x3C)] {
                let (c, e) = (&mut self.ch[k], io[r] as u32);
                if e >> 8 & 7 == 0 { continue }
                c.env = c.env.saturating_sub(1);
                if c.env == 0 {
                    c.env = e >> 8 & 7;
                    if e & 0x800 != 0 { c.vol = (c.vol + 1).min(15) } else { c.vol = c.vol.saturating_sub(1) }
                }
            }
        }
    }

    pub fn sample(&mut self, io: &mut [u16; 0x200]) {
        if io[0x42] & 0x80 == 0 { self.out.extend([0, 0]); return }
        self.clock = self.clock.wrapping_add(1);
        if self.clock % 64 == 0 { self.sequence(io) }
        let mut level = [0i32; 4];
        for (k, env, trig) in [(0, 0x31, 0x32), (1, 0x34, 0x36)] {
            let c = &mut self.ch[k];
            let period = (2048 - (io[trig] as u32 & 2047)) * 16;
            c.phase = (c.phase + STEP) % (period * 8);
            let high = c.phase / period < [1, 2, 4, 6][(io[env] >> 6 & 3) as usize];
            if c.on { level[k] = if high { c.vol as i32 } else { -(c.vol as i32) } }
        }
        let c = &mut self.ch[2];
        let period = (2048 - (io[0x3A] as u32 & 2047)) * 8;
        c.phase = (c.phase + STEP) % (period * 64);
        if c.on {
            let digit = (c.phase / period) as usize;
            let bank = (io[0x38] >> 6 & 1) as usize ^ if io[0x38] & 0x20 != 0 { digit >> 5 } else { 0 };
            let b = self.wave[bank][(digit & 31) / 2];
            let v = (if digit & 1 == 0 { b >> 4 } else { b & 15 }) as i32 * 2 - 15;
            level[2] = if io[0x39] & 0x8000 != 0 { v * 3 / 4 } else { [0, v, v / 2, v / 4][(io[0x39] >> 13 & 3) as usize] };
        }
        let c = &mut self.ch[3];
        let n = io[0x3E] as u32;
        let period = (if n & 7 == 0 { 32 } else { 64 * (n & 7) }) << (n >> 4 & 15);
        c.phase += STEP;
        while c.phase >= period {
            c.phase -= period;
            let bit = (self.lfsr ^ self.lfsr >> 1) & 1;
            self.lfsr = self.lfsr >> 1 | bit << 14;
            if n & 8 != 0 { self.lfsr = self.lfsr & !0x40 | bit << 6 }
        }
        if c.on { level[3] = if self.lfsr & 1 == 0 { c.vol as i32 } else { -(c.vol as i32) } }

        let (l, h) = (io[0x40] as i32, io[0x41] as i32);
        // Bits 8-11 / 12-15 of SOUNDCNT_L enable each channel on the right / left
        for side in [1, 0] {
            let psg: i32 = (0..4).filter(|k| l >> (8 + 4 * side + k) & 1 != 0).map(|k| level[k as usize]).sum();
            let mut v = psg * ((l >> (4 * side) & 7) + 1) >> (2 - (h & 3).min(2));
            for f in 0..2 {
                if h >> (8 + side + 4 * f) & 1 != 0 { v += self.pcm[f as usize] * if h >> (2 + f) & 1 != 0 { 4 } else { 2 } }
            }
            self.out.push((v.clamp(-512, 511) * 48) as i16);
        }
    }
}
