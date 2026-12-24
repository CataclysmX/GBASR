//! Machine state, memory map, I/O, DMA, timers, interrupts, save memory and the dispatcher.
use crate::{apu::Apu, cart::{Clock, Eeprom, Rtc}, cpu::{self, Waits}, field::{Field, World}, gift::Wire, group::Group, link::Link, smooth::Scene, Entry};
use std::collections::BTreeSet;

const VBLANK: u16 = 1;
const HBLANK: u16 = 2;
const VCOUNT: u16 = 4;
const SERIAL: u16 = 1 << 7;
const KEYPAD: u16 = 1 << 12;

#[derive(Default, Clone, Copy)]
struct Timer { reload: u16, ctrl: u16, count: u32, start: u64 }
impl Timer {
    fn shift(&self) -> u32 { [0, 6, 8, 10][(self.ctrl & 3) as usize] }
    fn free_running(&self, i: usize) -> bool { self.ctrl & 0x80 != 0 && (i == 0 || self.ctrl & 4 == 0) }
    fn overflow_at(&self) -> u64 { self.start + ((0x10000 - self.count as u64) << self.shift()) }
}

#[derive(Default, Clone, Copy)]
struct Dma { src: u32, dst: u32 }

#[derive(PartialEq, Clone, Copy)]
enum SaveKind { None, Sram, Flash64, Flash128, Eeprom }

pub struct Gba {
    pub r: [u32; 16], // r[15] is only an operand, see `next`
    pub(crate) n: u32, // N = bit 31 of n, Z = (z == 0)
    pub(crate) z: u32,
    pub(crate) c: bool,
    pub(crate) v: bool,
    /// Address of the next instruction to run.
    pub next: u32,
    pub(crate) thumb: bool,
    pub(crate) mode: u32, // CPSR bits 0-7 without T
    pub(crate) spsr: u32,
    banks: [[u32; 3]; 6], // r13, r14, spsr
    fiq: [u32; 5],        // the r8-r12 set that is not active
    /// Cycles left before the next hardware event.
    pub cyc: i32,
    target: u64,
    waits: Waits,
    /// Cycles left of a long BIOS call, and where it returns: interrupts can come in the middle of it.
    pub(crate) busy: (u64, u32),
    irq_at: u64, // when the CPU notices the last interrupt request
    pub(crate) halted: bool,
    pub(crate) intr_wait: Option<u32>, // r12 to restore after IntrWait
    pub(crate) bios_latch: u32, // what reads of the protected BIOS return

    pub(crate) rom: &'static [u8],
    pub(crate) index: Vec<u32>, // ROM halfword -> 1 + position in `entries`
    pub(crate) entries: Vec<Entry>,
    pub(crate) misses: BTreeSet<u32>,
    /// Patches to write before each frame.
    pub(crate) codes: Vec<(u32, u16)>,
    pub(crate) hacks: Option<Box<crate::pokemon::Hacks>>,
    jumped: bool,
    pipe: [u32; 2], // interpreter prefetch, valid for address `pipe_at`
    pipe_at: u32,

    pub(crate) ewram: Vec<u8>,
    pub(crate) iwram: Vec<u8>,
    pub(crate) vram: Vec<u8>,
    pub(crate) pal: [u8; 0x400],
    pub(crate) oam: [u8; 0x400],
    pub(crate) io: [u16; 0x200],
    pub(crate) affine: [[i32; 2]; 2], // internal BG2/BG3 reference points
    /// BGR555 picture, `width` x 160.
    pub fb: Vec<u16>,
    pub(crate) width: usize,
    pub(crate) halves: crate::halves::Halves,
    pub(crate) cut: [u32; 4], // the same on the picture before
    pub(crate) edges: [u32; 4], // lines where each background stops at the edge of the original screen
    pub(crate) smooth: bool,    // record what is needed to add frames
    pub(crate) scene: Scene,
    pub(crate) video_dirty: bool,
    /// The 3D view is on: the map is read further away.
    pub(crate) deep: bool,
    pub(crate) world: World,
    pub(crate) field: Option<Field>,
    video_at: u64,
    in_hblank: bool,
    pub(crate) frame_done: bool,
    pub(crate) apu: Apu,
    audio_at: u64,
    timers: [Timer; 4],
    dma: [Dma; 4],
    pub link: Option<Link>,
    pub(crate) wire: Option<Wire>,
    /// The consoles of the other players.
    pub group: Option<Box<Group>>,
    /// Nobody looks at this console: it draws nothing.
    pub(crate) blind: bool,
    pub(crate) multiboot: Option<[u32; 2]>,
    pub(crate) stop_at: u64,

    save_kind: SaveKind,
    pub save: Vec<u8>,
    pub(crate) save_dirty: bool,
    flash_state: u8, // 0-2: unlock sequence; 3: byte program; 4: bank select
    flash_id: bool,
    flash_erase: bool,
    flash_bank: usize,
    pub(crate) eeprom: Eeprom,
    eeprom_ready: u64, // when the chip will have finished its last write
    pub(crate) rtc: Option<Rtc>,
    pub(crate) clock: Clock,
}

fn get<const N: usize>(m: &[u8], a: usize) -> u32 {
    let mut b = [0; 4];
    b[..N].copy_from_slice(&m[a..a + N]);
    u32::from_le_bytes(b)
}

impl Gba {
    pub fn new(rom: &'static [u8], tables: &[&[Entry]]) -> Gba {
        let has = |s: &[u8]| rom.windows(s.len()).step_by(4).any(|w| w == s);
        let save_kind = if has(b"FLASH1M_V") { SaveKind::Flash128 }
            else if has(b"FLASH_V") || has(b"FLASH512_V") { SaveKind::Flash64 }
            else if has(b"SRAM_V") || has(b"SRAM_F_V") { SaveKind::Sram }
            else if has(b"EEPROM_V") { SaveKind::Eeprom }
            else { SaveKind::None };
        let size = match save_kind { SaveKind::None => 0, SaveKind::Sram => 0x8000, SaveKind::Flash64 => 0x10000, SaveKind::Flash128 => 0x20000, SaveKind::Eeprom => 0x2000 };
        let entries: Vec<Entry> = tables.iter().flat_map(|t| t.iter().copied()).collect();
        let mut index = vec![0u32; rom.len() / 2 + 1];
        for (i, e) in entries.iter().enumerate() { index[(e.0 as usize & 0x1FF_FFFF) >> 1] = i as u32 + 1 }
        let mut g = Gba {
            r: [0; 16], n: 0, z: 1, c: false, v: false, next: 0x0800_0000, thumb: false, mode: 0x1F, spsr: 0,
            banks: [[0; 3]; 6], fiq: [0; 5], cyc: 0, target: 0, waits: Waits::new(0), busy: (0, 0), irq_at: 0, halted: false, intr_wait: None, bios_latch: 0xE129_F000,
            rom, index, entries, misses: BTreeSet::new(), codes: Vec::new(), hacks: None, jumped: true, pipe: [0; 2], pipe_at: 0,
            ewram: vec![0; 0x40000], iwram: vec![0; 0x8000], vram: vec![0; 0x18000], pal: [0; 0x400], oam: [0; 0x400],
            io: [0; 0x200], affine: [[0; 2]; 2], fb: vec![0; 240 * 160], width: 240, halves: Default::default(), cut: [0; 4], edges: [0; 4], smooth: false, deep: false, scene: Scene::default(), video_dirty: true, world: World::default(), field: None, video_at: 1006, in_hblank: false,
            frame_done: false, apu: Apu::default(), audio_at: 512, timers: Default::default(), dma: Default::default(), link: None, wire: None, group: None, blind: false, multiboot: None, stop_at: u64::MAX,
            save_kind, save: vec![0xFF; size], save_dirty: false,
            flash_state: 0, flash_id: false, flash_erase: false, flash_bank: 0,
            eeprom: Eeprom::default(), eeprom_ready: 0, rtc: has(b"SIIRTC_V").then(Rtc::default), clock: Clock::default(),
        };
        g.reset_stacks();
        g.io[0x88 / 2] = 0x200;
        g.io[3] = 0x7E; // the BIOS hands over in the middle of a frame
        g.io[0x130 / 2] = 0x3FF;
        g.io[0x134 / 2] = 0x8000; // Sonic Advance skips its first screens without it
        for i in [0x20, 0x26, 0x30, 0x36] { g.io[i / 2] = 0x100 }
        g
    }

    /// CPU state the BIOS leaves behind before jumping to the game.
    pub(crate) fn reset_stacks(&mut self) {
        self.set_mode(0x1F);
        self.r = [0; 16];
        self.banks = [[0; 3]; 6];
        self.r[13] = 0x0300_7F00;
        self.banks[bank(0x12)][0] = 0x0300_7FA0;
        self.banks[bank(0x13)][0] = 0x0300_7FE0;
        self.thumb = false;
    }

    // ---- CPU state ----
    pub(crate) fn cpsr(&self) -> u32 {
        (self.n >> 31) << 31 | ((self.z == 0) as u32) << 30 | (self.c as u32) << 29 | (self.v as u32) << 28
            | (self.thumb as u32) << 5 | self.mode
    }
    pub(crate) fn set_cpsr(&mut self, v: u32) {
        self.set_mode(v & 0xDF);
        self.n = v;
        self.z = !v >> 30 & 1;
        self.c = v >> 29 & 1 != 0;
        self.v = v >> 28 & 1 != 0;
        self.thumb = v & 0x20 != 0;
        self.kick();
    }
    pub(crate) fn set_mode(&mut self, mode: u32) {
        let (o, n) = (bank(self.mode), bank(mode));
        if o != n {
            self.banks[o] = [self.r[13], self.r[14], self.spsr];
            [self.r[13], self.r[14], self.spsr] = self.banks[n];
            if o == 1 || n == 1 { self.r[8..13].swap_with_slice(&mut self.fiq) }
        }
        self.mode = mode;
    }
    pub(crate) fn undefined(&mut self, op: u32, pc: u32) {
        panic!("undefined instruction {op:08x} at {pc:08x} (thumb={}, lr={:08x})", self.thumb, self.r[14]);
    }

    // ---- Scheduler ----
    /// Cycles of a block of cartridge code.
    #[inline(always)]
    pub fn charge(&mut self, cost: i32, seq: i32, jump: i32, data: i32, literals: i32) {
        let w = &self.waits;
        self.cyc -= cost + seq * w.seq + jump * w.jump + data * w.data + literals * w.rom32;
    }
    pub(crate) fn now(&self) -> u64 { self.target.wrapping_sub(self.cyc as i64 as u64) }
    /// Screen, sound and timers wait that many cycles, which the program has for itself; negative: less than before.
    pub(crate) fn hold(&mut self, cycles: i32) {
        let d = cycles as i64;
        for t in [&mut self.target, &mut self.video_at, &mut self.audio_at, &mut self.irq_at, &mut self.eeprom_ready] { *t = t.wrapping_add_signed(d) }
        for t in &mut self.timers { t.start = t.start.wrapping_add_signed(d) }
        self.cyc += cycles;
    }
    /// Make the running code return to the dispatcher so that events and IRQs get re-evaluated.
    pub(crate) fn kick(&mut self) {
        if self.cyc > 0 { self.target -= self.cyc as u64; self.cyc = 0 }
    }
    fn events(&mut self) {
        loop {
            let now = self.now();
            if now >= self.stop_at { self.kick(); return }
            let (mut at, mut which) = (self.video_at, 4);
            if self.audio_at < at { at = self.audio_at; which = 5 }
            if let Some(l) = self.link.as_ref().filter(|l| l.at < at) { at = l.at; which = 6 }
            if let Some(w) = self.wire.as_ref().filter(|w| w.at < at) { at = w.at; which = 7 }
            for (i, t) in self.timers.iter().enumerate() {
                if t.free_running(i) && t.overflow_at() < at { at = t.overflow_at(); which = i }
            }
            if at <= now {
                match which {
                    4 => self.video_event(),
                    5 => { self.audio_at += 512; self.apu.sample(&mut self.io) }
                    6 => self.link_event(),
                    7 => {
                        let w = self.wire.as_mut().unwrap();
                        w.at = u64::MAX;
                        let words = w.words;
                        self.link_end(words);
                    }
                    i => { self.timers[i].start = at; self.timer_overflow(i) }
                }
                if self.frame_done { return }
                continue;
            }
            at = at.min(self.stop_at);
            let mut pending = self.io[0x100] & self.io[0x101] & 0x3FFF != 0;
            if pending && now < self.irq_at { pending = false; at = at.min(self.irq_at) }
            if self.halted && !pending { self.target = at; self.cyc = 0; continue }
            self.halted = false;
            let enter = pending && self.io[0x104] & 1 != 0 && self.mode & 0x80 == 0;
            if !enter && self.busy.0 > 0 && self.next == self.busy.1 {
                let step = self.busy.0.min(at - now);
                self.busy.0 -= step;
                self.target = now + step;
                self.cyc = 0;
                continue;
            }
            self.target = at;
            self.cyc = (at - now) as i32;
            if enter { self.enter_irq() }
            return;
        }
    }
    pub(crate) fn irq(&mut self, mask: u16) {
        // The CPU reacts a few cycles later: loops polling VCOUNT see line 160 before the VBlank handler runs.
        // Counted from the first request, or a fast timer would postpone it forever.
        if self.io[0x100] & self.io[0x101] == 0 { self.irq_at = self.now() + 7 }
        self.io[0x101] |= mask;
        self.kick();
    }

    fn video_event(&mut self) {
        let line = self.io[3];
        let stat = self.io[2];
        if !self.in_hblank {
            self.in_hblank = true;
            self.video_at += 226;
            self.io[2] |= 2;
            if line < 160 { if !self.blind { self.render_line(line as usize) } self.dma_trigger(2) }
            if stat & 0x10 != 0 { self.irq(HBLANK) }
            return;
        }
        self.in_hblank = false;
        self.video_at += 1006;
        let line = (line + 1) % 228;
        self.io[3] = line;
        let hit = line == stat >> 8;
        self.io[2] = stat & !7 | (160..227).contains(&line) as u16 | (hit as u16) << 2;
        if hit && stat & 0x20 != 0 { self.irq(VCOUNT) }
        if line == 160 {
            self.reload_affine();
            if self.width > 240 { self.sample_people() }
            self.dma_trigger(1);
            if stat & 8 != 0 { self.irq(VBLANK) }
            self.frame_done = true;
        }
    }

    // ---- Timers ----
    fn timer_value(&self, i: usize) -> u32 {
        let t = &self.timers[i];
        // An event can be due but not yet processed: wrap like the hardware would.
        if !t.free_running(i) { return t.count }
        let v = t.count as u64 + (self.now().saturating_sub(t.start) >> t.shift());
        if v < 0x10000 { v as u32 } else { (t.reload as u64 + (v - 0x10000) % (0x10000 - t.reload as u64)) as u32 }
    }
    fn timer_overflow(&mut self, i: usize) {
        self.timers[i].count = self.timers[i].reload as u32;
        if self.timers[i].ctrl & 0x40 != 0 { self.irq(8 << i) }
        if i < 2 {
            for f in 0..2 {
                if (self.io[0x41] >> (10 + 4 * f) & 1) as usize == i && self.apu.fifo_tick(f) { self.fifo_dma(f) }
            }
        }
        if i < 3 && self.timers[i + 1].ctrl & 0x84 == 0x84 {
            self.timers[i + 1].count += 1;
            if self.timers[i + 1].count > 0xFFFF { self.timer_overflow(i + 1) }
        }
    }

    // ---- Link port ----
    fn link_event(&mut self) {
        let Some(l) = &mut self.link else { return };
        // The game has not read the last transfer yet (it does without interrupts while it loads a place): one lost, and it
        // would mix up the words of all the packets that follow
        if self.io[0x101] & SERIAL != 0 { l.wait(); return }
        if let Some(words) = l.transfer(self.io[0x95]) { self.link_end(words) }
    }
    fn link_end(&mut self, words: [u16; 4]) {
        self.io[0x90..0x94].copy_from_slice(&words);
        self.io[0x94] &= !0x80;
        if self.io[0x94] & 0x4000 != 0 { self.irq(SERIAL) }
    }
    /// Plugs or unplugs the cable; the port of the game may already be open.
    pub fn plug(&mut self, link: Option<Link>) {
        if let Some(mut g) = self.group.take() {
            self.wire = None;
            self.io[0x94] &= !0x80; // the transfer that was going on will not end
            self.clock.fixed = None;
            if let Some((index, entries)) = g.compiled.take() { (self.index, self.entries) = (index, entries) }
        }
        self.link = link;
        self.link_set();
    }
    pub(crate) fn take_code(&mut self) -> (Vec<u32>, Vec<Entry>) { (std::mem::take(&mut self.index), std::mem::take(&mut self.entries)) }
    /// Playing with others right now: going faster would lose them.
    pub(crate) fn linked(&self) -> bool { self.group.is_some() || self.link.as_ref().is_some_and(|l| l.in_use()) }
    /// The port is in the mode for several consoles.
    pub(crate) fn multi(&self) -> bool { self.io[0x94] & 0x3000 == 0x2000 && self.io[0x9A] & 0x8000 == 0 }
    /// After any write to the registers of the port.
    fn link_set(&mut self) {
        let now = self.now();
        let multi = self.multi();
        if let Some(w) = self.wire.as_mut().filter(|w| multi && w.id == 0 && w.at == u64::MAX && w.started.is_none()) {
            if self.io[0x94] & 0x80 != 0 { w.started = Some((self.io[0x95], now + 36 * [1748, 437, 291, 146][self.io[0x94] as usize & 3])) }
            self.kick();
        }
        // Between two links, the games only turn off the interrupt of the port
        let word = (self.io[0x94] & 0x7000 == 0x6000 && self.io[0x9A] & 0x8000 == 0).then_some(self.io[0x95]);
        let Some(l) = &mut self.link else { return };
        l.set(word, now);
        if word.is_some() && self.io[0x94] & 0x80 != 0 { if l.at == u64::MAX { l.begin(now) } }
        self.kick();
    }

    // ---- DMA ----
    fn dma_trigger(&mut self, timing: u16) {
        for i in 0..4 { if self.io[0x5D + i * 6] & 0xB000 == 0x8000 | timing << 12 { self.dma_run(i) } }
    }
    fn fifo_dma(&mut self, f: usize) {
        for i in 1..3 {
            if self.io[0x5D + i * 6] & 0xB000 == 0xB000 && self.dma[i].dst & !3 == 0x0400_00A0 + 4 * f as u32 { self.dma_run(i) }
        }
    }
    fn dma_run(&mut self, i: usize) {
        let reg = 0x58 + i * 6;
        let ctrl = self.io[reg + 5];
        let fifo = ctrl & 0x3000 == 0x3000 && (i == 1 || i == 2);
        let mask = if i == 3 { 0xFFFF } else { 0x3FFF };
        let mut count = self.io[reg + 4] as u32 & mask;
        if count == 0 { count = mask + 1 }
        if fifo { count = 4 }
        let word = fifo || ctrl & 0x400 != 0;
        let size: u32 = if word { 4 } else { 2 };
        let step = |m: u16| match m & 3 { 1 => size.wrapping_neg(), 2 => 0, _ => size };
        let (ds, ss) = (if fifo { 0 } else { step(ctrl >> 5) }, step(ctrl >> 7));
        let Dma { mut src, mut dst } = self.dma[i];
        if self.is_eeprom(dst) && self.eeprom.address_bits(count) == Some(6) { self.save.truncate(0x200) }
        for _ in 0..count {
            if word { let v = self.rd32(src); self.wr32(dst, v) } else { let v = self.rd16(src); self.wr16(dst, v) }
            src = src.wrapping_add(ss);
            dst = dst.wrapping_add(ds);
        }
        self.cyc -= 2 * count as i32;
        // The reads were charged as random accesses, but only the first one is
        if (8..14).contains(&(src >> 24)) { self.cyc += (count as i32 - 1) * (self.waits.rom16 - self.waits.seq) }
        if ctrl >> 5 & 3 == 3 && !fifo { dst = self.dma_addr(reg + 2) }
        self.dma[i] = Dma { src, dst };
        if ctrl & 0x200 == 0 || ctrl & 0x3000 == 0 { self.io[reg + 5] &= !0x8000 }
        if ctrl & 0x4000 != 0 { self.irq(0x100 << i) }
    }
    fn dma_addr(&self, reg: usize) -> u32 { (self.io[reg] as u32 | (self.io[reg + 1] as u32) << 16) & 0x0FFF_FFFF }

    // ---- I/O registers ----
    fn io_read(&self, a: u32) -> u32 {
        let i = (a as usize & 0xFF_FFFF) >> 1;
        if i >= 0x200 { return 0 }
        match i {
            0x80 | 0x82 | 0x84 | 0x86 => self.timer_value((i - 0x80) / 2),
            0x42 => self.io[i] as u32 & 0x80 | self.apu.active(),
            0x48..=0x4F => self.apu.wave_read(&self.io, i - 0x48),
            0x94 if self.wire.is_some() && self.multi() => {
                let w = self.wire.as_ref().unwrap();
                (self.io[i] & !0x7C | w.id << 4 | w.id << 2 | (w.ready as u16) << 3) as u32
            }
            0x94 if self.link.is_some() && self.io[i] & 0x3000 == 0x2000 => (self.io[i] & !0x7C | self.link.as_ref().unwrap().status()) as u32,
            _ => self.io[i] as u32,
        }
    }
    fn io_write(&mut self, a: u32, v: u32, mask: u16) {
        let i = (a as usize & 0xFF_FFFF) >> 1;
        if i >= 0x200 { return }
        let v = v as u16 & mask;
        let old = self.io[i];
        let new = old & !mask | v;
        match i {
            0x02 => self.io[i] = new & 0xFF38 | old & 7,
            0x03 | 0x98 => {}
            0x14..=0x17 | 0x1C..=0x1F => {
                self.io[i] = new;
                let bg = (i - 0x14) / 8;
                let xy = (i & 3) / 2;
                self.affine[bg][xy] = self.affine_ref(bg, xy);
            }
            0x30..=0x47 => { self.io[i] = new; self.apu.write(&mut self.io, i, mask) }
            0x48..=0x4F => self.apu.wave_write(&self.io, i - 0x48, v, mask),
            0x50..=0x53 => {
                if mask & 0xFF != 0 { self.apu.fifo_push((i - 0x50) / 2, v as u8) }
                if mask >> 8 != 0 { self.apu.fifo_push((i - 0x50) / 2, (v >> 8) as u8) }
            }
            0x5D | 0x63 | 0x69 | 0x6F => {
                self.io[i] = new;
                if new & 0x8000 != 0 && old & 0x8000 == 0 {
                    self.dma[(i - 0x5D) / 6] = Dma { src: self.dma_addr(i - 5), dst: self.dma_addr(i - 3) };
                    if new & 0x3000 == 0 { self.dma_run((i - 0x5D) / 6) }
                }
            }
            0x80 | 0x82 | 0x84 | 0x86 => {
                let t = &mut self.timers[(i - 0x80) / 2];
                t.reload = t.reload & !mask | v;
            }
            0x81 | 0x83 | 0x85 | 0x87 => {
                let n = (i - 0x80) / 2;
                let count = self.timer_value(n);
                let now = self.now();
                let t = &mut self.timers[n];
                t.count = if new & 0x80 != 0 && t.ctrl & 0x80 == 0 { t.reload as u32 } else { count };
                t.start = now;
                t.ctrl = new;
                self.io[i] = new;
                self.kick();
            }
            // Nothing is plugged into the link port: a transfer we clock ourselves ends at once, reading ones
            0x94 if new & 0x2081 == 0x81 && self.io[0x9A] & 0x8000 == 0 => {
                self.io[i] = new & !0x80;
                (self.io[0x90], self.io[0x91]) = (0xFFFF, 0xFFFF);
                if new & 0x4000 != 0 { self.irq(SERIAL) }
            }
            0x94 | 0x95 | 0x9A if self.link.is_some() || self.wire.is_some() => { self.io[i] = new; self.link_set() }
            0x100 | 0x104 => { self.io[i] = new; self.kick() }
            0x101 => self.io[i] &= !v,
            0x102 => { self.io[i] = new; self.waits = Waits::new(new) }
            0x180 => { self.io[i] = new; if mask >> 8 != 0 { self.halted = true; self.kick() } }
            _ => self.io[i] = new,
        }
    }
    pub fn set_keys(&mut self, pressed: u16) {
        if let Some(g) = &mut self.group { g.mine = pressed; return }
        self.io[0x98] = !pressed & 0x3FF;
        let c = self.io[0x99];
        let k = c & 0x3FF;
        if c & 0x4000 != 0 && if c & 0x8000 != 0 { pressed & k == k } else { pressed & k != 0 } { self.irq(KEYPAD) }
    }

    // ---- Memory map ----
    pub fn rd8(&mut self, a: u32) -> u32 {
        match a >> 24 {
            4 => self.io_read(a) >> ((a & 1) * 8) & 255,
            14 | 15 => self.save_read(a) as u32,
            _ => self.read::<1>(a),
        }
    }
    pub fn rd16(&mut self, a: u32) -> u32 {
        match a >> 24 {
            4 => self.io_read(a),
            14 | 15 => self.save_read(a) as u32 * 0x101,
            13 if self.is_eeprom(a) => if self.now() < self.eeprom_ready { 0 } else { self.eeprom.read() },
            8 if self.rtc.is_some() && (0x0800_00C4..0x0800_00CA).contains(&a) => {
                let off = a & 14;
                self.rtc.as_ref().and_then(|r| r.read(off)).unwrap_or_else(|| self.read::<2>(a & !1))
            }
            _ => self.read::<2>(a & !1),
        }
    }
    pub fn rd32(&mut self, a: u32) -> u32 {
        match a >> 24 {
            4 => self.io_read(a & !3) | self.io_read(a & !3 | 2) << 16,
            14 | 15 => self.save_read(a) as u32 * 0x0101_0101,
            _ => self.read::<4>(a & !3),
        }
    }
    #[inline(always)]
    fn read<const N: usize>(&mut self, a: u32) -> u32 {
        self.wait::<N>(a);
        let i = a as usize;
        match a >> 24 {
            2 => get::<N>(&self.ewram, i & 0x3FFFF),
            3 => get::<N>(&self.iwram, i & 0x7FFF),
            5 => get::<N>(&self.pal, i & 0x3FF),
            6 => get::<N>(&self.vram, vram_addr(i)),
            7 => get::<N>(&self.oam, i & 0x3FF),
            8..=13 => {
                let i = i & 0x1FF_FFFF;
                if i + N <= self.rom.len() { get::<N>(self.rom, i) } else {
                    let w = (i as u32 & !3) >> 1; // address lines leak on the empty cartridge bus
                    let w = w & 0xFFFF | (w + 1) << 16;
                    let v = w >> ((i & 3) * 8);
                    if N == 4 { v } else { v & ((1 << (8 * N)) - 1) }
                }
            }
            0 if i < 0x4000 => { let v = self.bios_latch >> ((i & 3) * 8); if N == 4 { v } else { v & ((1 << (8 * N)) - 1) } }
            _ => { let v = self.open_bus() >> ((i & 3) * 8); if N == 4 { v } else { v & ((1 << (8 * N)) - 1) } }
        }
    }
    /// Reads outside of any memory return the last instruction fetched. The Minish Cap needs it: it follows a null
    /// pointer to an animation, and only a nonzero value there gets it out.
    /// shortcut: a DMA from there also gets this value instead of its previous one, until a game needs it.
    #[cold]
    fn open_bus(&self) -> u32 {
        let pc = self.r[15];
        let word = self.peek::<4>(pc & !3);
        if self.thumb { (word >> ((pc & 2) * 8) & 0xFFFF) * 0x10001 } else { word }
    }
    /// Extra cycles of a data access.
    #[inline(always)]
    fn wait<const N: usize>(&mut self, a: u32) {
        self.cyc -= match a >> 24 {
            2 => if N == 4 { 5 } else { 2 },
            5 | 6 => (N == 4) as i32,
            8.. => if N == 4 { self.waits.rom32 } else { self.waits.rom16 },
            _ => 0,
        };
    }
    pub fn wr8(&mut self, a: u32, v: u32) {
        let i = a as usize;
        match a >> 24 {
            2 => { self.wait::<1>(a); self.ewram[i & 0x3FFFF] = v as u8 }
            3 => self.iwram[i & 0x7FFF] = v as u8,
            4 => { let s = (a & 1) * 8; self.io_write(a, (v & 255) << s, 0xFF << s) }
            // Video memory has no byte lanes: background/palette bytes are doubled, sprites ignored.
            5 => self.wr16(a, (v & 255) * 0x101),
            6 if vram_addr(i) < if self.io[0] & 7 > 2 { 0x14000 } else { 0x10000 } => self.wr16(a, (v & 255) * 0x101),
            14 | 15 => self.save_write(a, v as u8),
            _ => {}
        }
    }
    pub fn wr16(&mut self, a: u32, v: u32) {
        let (i, b) = (a as usize & !1, (v as u16).to_le_bytes());
        match a >> 24 {
            4 => self.io_write(a, v, 0xFFFF),
            14 | 15 => self.save_write(a, (v >> ((a & 1) * 8)) as u8),
            13 if self.is_eeprom(a) => if self.eeprom.write(v & 1 != 0, &mut self.save) {
                self.save_dirty = true;
                self.eeprom_ready = self.now() + 108_368; // 6.5 ms: Carrera Power Slide starts wrongly if it is faster
            },
            8 if (0x0800_00C4..0x0800_00CA).contains(&a) => if let Some(r) = &mut self.rtc { r.write(a & 14, v as u8, &self.clock) },
            _ => self.write(i, b),
        }
    }
    pub fn wr32(&mut self, a: u32, v: u32) {
        match a >> 24 {
            4 => { self.io_write(a & !3, v, 0xFFFF); self.io_write(a & !3 | 2, v >> 16, 0xFFFF) }
            14 | 15 => self.save_write(a, (v >> ((a & 3) * 8)) as u8),
            _ => self.write(a as usize & !3, v.to_le_bytes()),
        }
    }
    #[inline(always)]
    fn write<const N: usize>(&mut self, i: usize, b: [u8; N]) {
        self.wait::<N>(i as u32);
        let at = i >> 24;
        let (m, i): (&mut [u8], usize) = match at {
            2 => (&mut self.ewram, i & 0x3FFFF),
            3 => (&mut self.iwram, i & 0x7FFF),
            5 => (&mut self.pal, i & 0x3FF),
            6 => (&mut self.vram, vram_addr(i)),
            7 => (&mut self.oam, i & 0x3FF),
            _ => return,
        };
        self.video_dirty |= matches!(at, 6 | 7);
        m[i..i + N].copy_from_slice(&b);
    }

    // ---- Cartridge save memory ----
    fn is_eeprom(&self, a: u32) -> bool {
        // Cartridges above 16 MB only leave the last 256 bytes to the EEPROM
        self.save_kind == SaveKind::Eeprom && a >> 24 == 13 && (self.rom.len() <= 0x100_0000 || a & 0xFF_FF00 == 0xFF_FF00)
    }
    fn save_read(&mut self, a: u32) -> u8 {
        self.cyc -= self.waits.sram;
        let i = a as usize & 0xFFFF;
        match self.save_kind {
            SaveKind::None | SaveKind::Eeprom => 0xFF,
            SaveKind::Sram => self.save[i & 0x7FFF],
            _ if self.flash_id && i < 2 => {
                (if self.save_kind == SaveKind::Flash128 { [0xC2, 0x09] } else { [0x32, 0x1B] })[i]
            }
            _ => self.save[self.flash_bank | i],
        }
    }
    fn save_write(&mut self, a: u32, v: u8) {
        let i = a as usize & 0xFFFF;
        match self.save_kind {
            SaveKind::None | SaveKind::Eeprom => return,
            SaveKind::Sram => { self.save[i & 0x7FFF] = v; self.save_dirty = true; return }
            _ => {}
        }
        match (self.flash_state, i, v) {
            (3, ..) => { self.save[self.flash_bank | i] &= v; self.save_dirty = true; self.flash_state = 0 }
            (4, ..) => {
                if self.save_kind == SaveKind::Flash128 { self.flash_bank = (v as usize & 1) << 16 }
                self.flash_state = 0;
            }
            (0, 0x5555, 0xAA) => self.flash_state = 1,
            (1, 0x2AAA, 0x55) => self.flash_state = 2,
            (2, _, 0x30) if self.flash_erase => {
                let s = self.flash_bank | i & 0xF000;
                self.save[s..s + 0x1000].fill(0xFF);
                self.save_dirty = true;
                (self.flash_erase, self.flash_state) = (false, 0);
            }
            (2, 0x5555, cmd) => {
                self.flash_state = 0;
                match cmd {
                    0x90 => self.flash_id = true,
                    0xF0 => self.flash_id = false,
                    0x80 => self.flash_erase = true,
                    0x10 if self.flash_erase => { self.save.fill(0xFF); self.save_dirty = true; self.flash_erase = false }
                    0xA0 => self.flash_state = 3,
                    0xB0 => self.flash_state = 4,
                    _ => {}
                }
            }
            (_, _, 0xF0) => (self.flash_id, self.flash_erase, self.flash_state) = (false, false, 0),
            _ => self.flash_state = 0,
        }
    }

    // ---- Dispatcher ----
    pub fn load_save(&mut self, d: &[u8]) { let n = d.len().min(self.save.len()); self.save[..n].copy_from_slice(&d[..n]) }
    /// A part of a frame, for two consoles that must stay together.
    pub(crate) fn run_for(&mut self, cycles: u64) {
        self.stop_at = self.now() + cycles;
        self.run();
        self.stop_at = u64::MAX;
    }
    /// The same for consoles that share one time.
    pub(crate) fn run_until(&mut self, at: u64) {
        self.stop_at = at;
        while self.now() < at { self.frame_done = false; self.run() }
        self.stop_at = u64::MAX;
    }
    /// A console that has just been turned on, with the compiled code of this one if it plays the same game.
    pub(crate) fn again(&self, rom: &'static [u8], compiled: bool) -> Gba { let code: &[&[Entry]] = if compiled { &[&self.entries] } else { &[] }; Gba::new(rom, code) }
    /// What recognises the compiled code of this game.
    pub(crate) fn compiled(&self) -> u64 { self.entries.iter().fold(0, |h, e| (h ^ e.0 as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15).rotate_left(29)) }
    /// Everything that decides what this console will do.
    pub(crate) fn state(&self, hash: impl Fn(u64, &[u8]) -> u64, h: u64) -> u64 {
        let h = [&self.ewram[..], &self.iwram, &self.save].into_iter().fold(h, &hash);
        let h = self.r[..15].iter().fold(h, |h, r| hash(h, &r.to_le_bytes()));
        hash(hash(h, &self.next.to_le_bytes()), &self.now().to_le_bytes())
    }
    /// False: the keys of the other players have not come yet, and `run_frame` would do nothing.
    pub fn ready(&self) -> bool { self.group.as_ref().is_none_or(|g| g.ready()) }
    pub fn run_frame(&mut self) {
        if let Some(mut g) = self.group.take() { g.run_frame(self); self.group = Some(g); return }
        let codes = std::mem::take(&mut self.codes);
        crate::patches::write(self, &codes);
        self.codes = codes;
        if let Some(l) = &mut self.link { l.receive() }
        self.frame_done = false;
        self.run();
    }
    fn run(&mut self) {
        while !self.frame_done {
            if self.cyc <= 0 { self.events(); if self.now() >= self.stop_at { return } continue }
            let pc = self.next;
            if pc < 0x4000 { self.bios_return(pc); continue }
            if pc >> 25 == 4 {
                let i = self.index.get((pc as usize & 0x1FF_FFFF) >> 1).copied().unwrap_or(0) as usize;
                if i != 0 {
                    let (addr, f) = self.entries[i - 1];
                    if addr == pc | self.thumb as u32 { f(self); self.jumped = true; continue }
                }
                if self.jumped && !self.entries.is_empty() { self.misses.insert(pc | self.thumb as u32); }
            }
            self.interpret();
        }
    }
    fn charge_fetch(&mut self, pc: u32, cost: i32, f: cpu::Fetch) {
        match pc >> 24 {
            8.. => self.charge(cost, f.seq, f.jump, f.data, 0),
            2 => self.cyc -= cost + 2 * (f.seq + f.jump),
            _ => self.cyc -= cost,
        }
    }
    /// Fallback for code that only exists at run time (copied to RAM) or was not discovered.
    fn interpret(&mut self) {
        let pc = self.next;
        let size = if self.thumb { 2 } else { 4 };
        let fetch = |g: &mut Gba, a: u32| { let c = g.cyc; let v = if size == 2 { g.rd16(a) } else { g.rd32(a) }; g.cyc = c; v }; // see charge_fetch
        // Two instructions are fetched ahead: self-modifying code can see the old ones
        if self.jumped || self.pipe_at != pc | self.thumb as u32 { self.pipe = [fetch(self, pc), fetch(self, pc.wrapping_add(size))] }
        let op = self.pipe[0];
        self.pipe = [self.pipe[1], fetch(self, pc.wrapping_add(2 * size))];
        let next = pc.wrapping_add(size);
        self.pipe_at = next | self.thumb as u32;
        self.next = next;
        if self.thumb {
            self.charge_fetch(pc, cpu::t_cost(op), cpu::t_fetch(op));
            cpu::t_exec(self, op, pc);
        } else {
            self.charge_fetch(pc, cpu::a_cost(op), cpu::a_fetch(op));
            if self.cond(op >> 28) { cpu::a_exec(self, op, pc) }
        }
        self.jumped = self.next != next;
        let conditional = if size == 2 { op >> 12 == 13 } else { op >> 28 != 14 };
        if self.jumped && conditional { self.charge_fetch(pc, cpu::TAKEN.0, cpu::TAKEN.1) }
    }
}

fn bank(mode: u32) -> usize {
    match mode & 31 { 0x11 => 1, 0x12 => 2, 0x13 => 3, 0x17 => 4, 0x1B => 5, _ => 0 }
}
fn vram_addr(i: usize) -> usize { let i = i & 0x1FFFF; if i >= 0x18000 { i - 0x8000 } else { i } }
