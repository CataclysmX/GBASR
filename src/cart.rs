//! Cartridge hardware behind the ROM bus: serial EEPROM and real-time clock.
use std::time::{Instant, SystemTime, UNIX_EPOCH};

/// Bit-serial EEPROM: 512 bytes (6-bit addresses) or 8 KB (14-bit).
#[derive(Default)]
pub struct Eeprom { addr_bits: usize, input: Vec<bool>, output: Vec<bool> }

impl Eeprom {
    /// The chip size is only visible in the length of the DMA that carries the first command.
    pub fn address_bits(&mut self, dma_len: u32) -> Option<usize> {
        if self.addr_bits != 0 { return None }
        self.addr_bits = match dma_len { 9 | 73 => 6, 17 | 81 => 14, _ => return None };
        Some(self.addr_bits)
    }
    /// True when `mem` was modified.
    pub fn write(&mut self, bit: bool, mem: &mut [u8]) -> bool {
        if self.input.is_empty() && !bit { return false } // commands start with a 1
        self.input.push(bit);
        let n = if self.addr_bits == 6 { 6 } else { 14 };
        if self.input.len() < 2 { return false }
        let read = self.input[1];
        if self.input.len() < if read { n + 3 } else { n + 67 } { return false }
        let bits = std::mem::take(&mut self.input);
        let at = bits[2..2 + n].iter().fold(0, |a, b| a << 1 | *b as usize) * 8 % mem.len();
        if read {
            // Popped from the end: 4 dummy bits, then the data, MSB first
            self.output = (0..64).map(|i| mem[at + 7 - i / 8] >> (i % 8) & 1 != 0).chain([false; 4]).collect();
        } else {
            self.output.clear();
            for (i, b) in bits[2 + n..2 + n + 64].chunks(8).enumerate() { mem[at + i] = b.iter().fold(0, |a, b| a << 1 | *b as u8) }
        }
        !read
    }
    /// 1 = ready when no data is waiting.
    pub fn read(&mut self) -> u32 { self.output.pop().unwrap_or(true) as u32 }
}

/// Seiko S-3511A clock on the cartridge GPIO port. Pins: 0 = SCK, 1 = SIO, 2 = CS.
pub struct Rtc { pins: u8, dir: u8, readable: bool, bits: u8, count: u32, cmd: Option<u8>, data: Vec<u8>, control: u8 }
impl Default for Rtc {
    fn default() -> Rtc { Rtc { pins: 0, dir: 0, readable: false, bits: 0, count: 0, cmd: None, data: Vec::new(), control: 0x40 } }
}

impl Rtc {
    pub fn read(&self, reg: u32) -> Option<u32> {
        self.readable.then_some(match reg { 4 => self.pins as u32, 6 => self.dir as u32, _ => 1 })
    }
    pub fn write(&mut self, reg: u32, v: u8, clock: &Clock) {
        match reg {
            6 => self.dir = v & 15,
            8 => self.readable = v & 1 != 0,
            _ => {
                let old = self.pins;
                self.pins = old & !self.dir | v & self.dir;
                if self.pins & 4 == 0 { (self.bits, self.count, self.cmd) = (0, 0, None) }
                else if old & 4 != 0 && old & 1 == 0 && self.pins & 1 != 0 { self.clock(clock) }
            }
        }
    }
    fn clock(&mut self, clock: &Clock) {
        if self.cmd.is_some_and(|c| c & 0x80 != 0) {
            let bit = self.data.get(self.count as usize / 8).map_or(0, |b| b >> (self.count % 8) & 1);
            self.pins = self.pins & !2 | bit << 1;
            self.count += 1;
            return;
        }
        self.bits |= (self.pins >> 1 & 1) << self.count;
        self.count += 1;
        if self.count < 8 { return }
        let byte = std::mem::take(&mut self.bits);
        self.count = 0;
        match self.cmd {
            None if byte & 15 == 6 => {
                self.cmd = Some(byte);
                match byte >> 4 & 7 {
                    0 => self.control = 0,
                    2 => self.data = date(self.control, clock.date()),
                    4 => self.data = vec![self.control],
                    6 => self.data = date(self.control, clock.date())[4..].to_vec(),
                    _ => self.data.clear(),
                }
            }
            Some(c) if c >> 4 & 7 == 4 => self.control = byte,
            _ => {} // shortcut: setting the date is ignored, the clock follows the settings of the player
        }
    }
}

/// The time given to the game.
#[derive(Clone, Copy)]
pub struct Clock { pub mode: usize, /** Minutes added to the real time, less than a day. */ pub offset: i64,
    /// With other players: seconds since 1970 of the time to show, the same in all time zones.
    pub fixed: Option<i64>, launch: (Instant, i64) }
/// Modes: name in the settings file, label.
pub const CLOCKS: [(&str, &str); 3] = [("REAL", "heure réelle"), ("DOUBLE", "réelle x2"), ("MANUAL", "manuelle")];
const DOUBLE: usize = 1;
const MANUAL: usize = 2;

impl Default for Clock {
    fn default() -> Clock { Clock { mode: 0, offset: 0, fixed: None, launch: (Instant::now(), real_time()) } }
}
impl Clock {
    fn date(&self) -> libc::tm {
        if let Some(t) = self.fixed { return broken_down(t, true) }
        local(self.time())
    }
    /// What `fixed` must be to show the time of this clock.
    pub fn shown(&self) -> i64 { seconds(&self.date()) }
    /// Seconds since 1970.
    fn time(&self) -> i64 {
        match self.mode {
            // From the time at the launch of the game
            DOUBLE => self.launch.1 + (self.launch.0.elapsed().as_secs_f64() * 2.0) as i64,
            MANUAL => real_time() + self.offset * 60,
            _ => real_time(),
        }
    }
    pub fn hour_minute(&self) -> (i32, i32) { let tm = self.date(); (tm.tm_hour, tm.tm_min) }
    /// Sets the clock by hand, from the time it shows. It then runs at normal speed, also between two sessions.
    pub fn shift(&mut self, minutes: i64) {
        self.offset = ((self.time() - real_time()).div_euclid(60) + minutes).rem_euclid(24 * 60);
        self.mode = MANUAL;
    }
}

fn real_time() -> i64 { SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64) }
fn local(t: i64) -> libc::tm { broken_down(t, false) }
fn broken_down(t: i64, utc: bool) -> libc::tm {
    let t = t as libc::time_t;
    // SAFETY: both pointers are valid during the call
    unsafe {
        let mut tm = std::mem::zeroed();
        #[cfg(unix)]
        if utc { libc::gmtime_r(&t, &mut tm); } else { libc::localtime_r(&t, &mut tm); }
        #[cfg(windows)]
        if utc { libc::gmtime_s(&mut tm, &t); } else { libc::localtime_s(&mut tm, &t); }
        tm
    }
}
/// The opposite, for a date after 1970.
fn seconds(tm: &libc::tm) -> i64 {
    // Years that begin in March: the leap day comes last
    let (m, y) = ((tm.tm_mon as i64 + 10) % 12, tm.tm_year as i64 + 1900 - (tm.tm_mon < 2) as i64);
    let days = 365 * y + y / 4 - y / 100 + y / 400 + (m * 306 + 5) / 10 + tm.tm_mday as i64 - 1 - 719_468;
    days * 86_400 + tm.tm_hour as i64 * 3600 + tm.tm_min as i64 * 60 + tm.tm_sec as i64
}
/// Now, as a file name that sorts by date.
pub(crate) fn stamp() -> String {
    let t = local(real_time());
    format!("{:04}-{:02}-{:02} {:02}h{:02}m{:02}", t.tm_year + 1900, t.tm_mon + 1, t.tm_mday, t.tm_hour, t.tm_min, t.tm_sec)
}

/// Date and time in BCD: year, month, day, weekday, hour, minute, second.
fn date(control: u8, tm: libc::tm) -> Vec<u8> {
    let (hour, pm) = if control & 0x40 != 0 { (tm.tm_hour, 0) } else { (tm.tm_hour % 12, (tm.tm_hour / 12) << 7) };
    let bcd = |v: i32| (v / 10 * 16 + v % 10) as u8;
    vec![bcd(tm.tm_year - 100), bcd(tm.tm_mon + 1), bcd(tm.tm_mday), bcd(tm.tm_wday), bcd(hour) | pm as u8, bcd(tm.tm_min), bcd(tm.tm_sec)]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_date_gives_its_seconds_back() {
        for t in (0..4_200_000_000i64).step_by(8_640_007) { assert_eq!(seconds(&broken_down(t, true)), t) }
    }
    #[test]
    fn eeprom_round_trip() {
        for (n, dma, size) in [(6, 73, 0x200), (14, 81, 0x2000)] {
            let (mut e, mut mem) = (Eeprom::default(), vec![0xFF; size]);
            assert_eq!(e.address_bits(dma), Some(n));
            let (addr, data) = (5u64, 0x0123_4567_89AB_CDEFu64);
            let msb = |v: u64, n: usize| (0..n).rev().map(move |i| v >> i & 1 != 0);
            let cmd: Vec<bool> = [true, false].into_iter().chain(msb(addr, n)).chain(msb(data, 64)).chain([false]).collect();
            assert_eq!(cmd.len(), dma as usize);
            assert_eq!(cmd.iter().filter(|b| e.write(**b, &mut mem)).count(), 1);
            assert_eq!(e.read(), 1);
            assert_eq!(mem[40..48], data.to_be_bytes());
            for b in [true, true].into_iter().chain(msb(addr, n)).chain([false]) { e.write(b, &mut mem); }
            assert_eq!((0..4).map(|_| e.read()).sum::<u32>(), 0);
            assert_eq!((0..64).fold(0u64, |a, _| a << 1 | e.read() as u64), data);
        }
    }

    #[test]
    fn rtc_reads_control_and_date() {
        let clock = Clock::default();
        let mut r = Rtc::default();
        let mut transfer = |cmd: u8, len: usize| -> Vec<u8> {
            r.write(8, 1, &clock);
            r.write(6, 7, &clock);
            r.write(4, 1, &clock);
            r.write(4, 5, &clock);
            for i in (0..8).rev() { let b = (cmd >> i & 1) << 1; r.write(4, 4 | b, &clock); r.write(4, 5 | b, &clock) }
            r.write(6, 5, &clock);
            let v = (0..len).map(|_| (0..8).fold(0, |a, i| { r.write(4, 4, &clock); r.write(4, 5, &clock); a | (r.read(4).unwrap() as u8 >> 1 & 1) << i })).collect();
            r.write(4, 1, &clock);
            v
        };
        assert_eq!(transfer(0x63, 1), [0x40]);
        let d = transfer(0x65, 7);
        assert!(d[0] >= 0x24 && (1..=0x12).contains(&d[1]) && (1..=0x31).contains(&d[2]) && d[4] < 0x24 && d[5] < 0x60, "{d:x?}");
    }

    #[test]
    fn clock_modes() {
        let mut c = Clock::default();
        c.launch.0 -= std::time::Duration::from_secs(1000);
        c.launch.1 -= 1000;
        c.mode = DOUBLE;
        assert!((c.time() - real_time() - 1000).abs() <= 1); // 1000 s ago, twice as fast
        c.mode = 0;
        let (h, m) = c.hour_minute();
        c.shift(-60);
        assert_eq!((c.mode, c.offset), (MANUAL, 23 * 60)); // never back in time
        let (h2, m2) = c.hour_minute();
        assert!((h2 * 60 + m2 - h * 60 - m + 60).rem_euclid(1440) <= 1);
        c.shift(60);
        assert_eq!(c.offset, 0);
    }
}
