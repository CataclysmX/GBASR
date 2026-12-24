//! Link cable for any game: every computer runs the consoles of all the players on a real cable, and only the keys
//! travel. All of them must compute exactly the same thing: same program, same games, same saves, same clock.
use crate::{gift::Wire, link::PLAYERS, roms, Entry, Gba};
use std::{collections::VecDeque, fs, path::PathBuf};

const FRAME: u64 = 280_896; // cycles
const FIRST: u64 = 41_900; // just after the end of the first picture; it is the same for all consoles
const SLICE: u64 = 1_000; // shorter than any transfer: nobody can miss the start of one
const WAITING: usize = 600; // more keys than that in advance: the other one is not playing the game

/// What decides the timing of the consoles: two programs that differ here would drift apart.
const ENGINE: [&str; 8] = [include_str!("cpu.rs"), include_str!("gba.rs"), include_str!("bios.rs"), include_str!("apu.rs"), include_str!("cart.rs"),
    include_str!("gift.rs"), include_str!("group.rs"), include_str!("bin/recomp.rs")];

fn hash(h: u64, data: &[u8]) -> u64 {
    data.chunks(8).fold(h, |h, c| { let mut b = [0; 8]; b[..c.len()].copy_from_slice(c); (h ^ u64::from_le_bytes(b)).wrapping_mul(0x9E37_79B9_7F4A_7C15).rotate_left(29) })
}

/// A player as the others must know them. The game itself is never sent, only what recognises it.
#[derive(Clone, PartialEq, Debug)]
pub struct Info { pub engine: u64, size: u32, rom: u64, title: [u8; 16], code: u64, save: Vec<u8> }
impl Info {
    pub fn new(g: &Gba) -> Info {
        let engine = ENGINE.iter().fold(0, |h, s| hash(h, s.as_bytes()));
        Info { engine, size: g.rom.len() as u32, rom: hash(0, g.rom), title: std::array::from_fn(|i| g.rom.get(0xA0 + i).copied().unwrap_or(0)), code: g.compiled(), save: g.save.clone() }
    }
    pub fn write(&self) -> Vec<u8> {
        let mut b = self.engine.to_le_bytes().to_vec();
        b.extend(self.size.to_le_bytes());
        b.extend(self.rom.to_le_bytes());
        b.extend(self.title);
        b.extend(self.code.to_le_bytes());
        b.extend((self.save.len() as u32).to_le_bytes());
        b.extend(&self.save);
        b
    }
    fn read(b: &mut &[u8]) -> Option<Info> {
        let engine = u64::from_le_bytes(take(b)?);
        let (size, rom, title, code) = (u32::from_le_bytes(take(b)?), u64::from_le_bytes(take(b)?), take(b)?, u64::from_le_bytes(take(b)?));
        let n = u32::from_le_bytes(take(b)?) as usize;
        if n > 0x20000 || n > b.len() { return None }
        let (save, rest) = b.split_at(n);
        *b = rest;
        Some(Info { engine, size, rom, title, code, save: save.to_vec() })
    }
    pub fn from(mut b: &[u8]) -> Option<Info> { Info::read(&mut b).filter(|_| b.is_empty()) }
    /// Name in the cartridge, for the messages.
    pub fn name(&self) -> String { self.title[..12].iter().filter(|c| c.is_ascii_graphic() || **c == b' ').map(|c| *c as char).collect::<String>().trim().to_string() }
    /// The same game on this computer: the one that is running, or one of `roms/`.
    fn find(&self, g: &Gba, mine: &Info) -> Option<&'static [u8]> {
        if (self.size, self.rom) == (mine.size, mine.rom) { return Some(g.rom) }
        let same = |p: &PathBuf| {
            use std::io::{Read, Seek, SeekFrom};
            let mut head = [0; 16];
            let mut f = fs::File::open(p).ok()?;
            f.seek(SeekFrom::Start(0xA0)).and_then(|_| f.read_exact(&mut head)).ok()?;
            if head != self.title { return None }
            let mut d = fs::read(p).ok()?;
            d.resize(d.len().next_multiple_of(4), 0); // as recomp does
            (d.len() == self.size as usize && hash(0, &d) == self.rom).then_some(d)
        };
        // shortcut: kept until the program ends, at most three games for each session
        roms::list().iter().find_map(same).map(|d| &*d.leak())
    }
}
fn take<const N: usize>(b: &mut &[u8]) -> Option<[u8; N]> { let (a, rest) = b.split_first_chunk::<N>()?; *b = rest; Some(*a) }

/// Everything that a session starts from, the same for all.
#[derive(Clone, PartialEq, Debug)]
pub struct Begin { /** Frames between a key and its effect. */ pub delay: u8, pub clock: i64, pub players: Vec<Info> }
impl Begin {
    pub fn write(&self) -> Vec<u8> {
        let mut b = vec![self.delay, self.players.len() as u8];
        b.extend(self.clock.to_le_bytes());
        for p in &self.players { b.extend(p.write()) }
        b
    }
    pub fn from(mut b: &[u8]) -> Option<Begin> {
        let [delay, n] = take(&mut b)?;
        if !(1..=30).contains(&delay) || !(2..=PLAYERS as u8).contains(&n) { return None }
        let clock = i64::from_le_bytes(take(&mut b)?);
        let players = (0..n).map(|_| Info::read(&mut b)).collect::<Option<Vec<_>>>()?;
        b.is_empty().then_some(Begin { delay, clock, players })
    }
}

pub struct Group {
    me: usize,
    others: Vec<Option<Gba>>, // None: the one on the screen
    keys: Vec<VecDeque<u16>>,
    gone: [bool; PLAYERS],
    pub(crate) mine: u16,
    /// Keys to send: player, keys.
    pub outbox: Vec<(u8, u16)>,
    at: u64,
    frame: u32,
    clock: i64,
    /// The compiled code of the player's console, when this session cannot use it.
    pub(crate) compiled: Option<(Vec<u32>, Vec<Entry>)>,
    /// Every second, a summary of all the consoles: it must be the same everywhere.
    pub check: Option<(u32, u64)>,
}

impl Group {
    /// Restarts the console `g` of player `me`, with those of the others around it.
    pub fn start(g: &mut Gba, me: usize, b: &Begin) -> Result<(), String> {
        let mine = b.players.get(me).ok_or("Joueur inconnu.")?;
        crate::pokemon::install(g, Vec::new()); // the consoles share this code
        // Compiled and interpreted code do not see interrupts at the same moment: the same one for all, or none
        let compiled = b.players.iter().all(|p| (p.size, p.rom, p.code) == (mine.size, mine.rom, mine.code));
        let mut others = Vec::new();
        for (i, p) in b.players.iter().enumerate() {
            if i == me { others.push(None); continue }
            let rom = p.find(g, mine).ok_or_else(|| format!("Il te manque le jeu\ndu joueur {} : {}", i + 1, p.name()))?;
            let mut o = g.again(rom, compiled);
            o.load_save(&p.save);
            o.blind = true;
            others.push(Some(o));
        }
        let mut new = g.again(g.rom, compiled);
        new.load_save(&mine.save);
        new.set_width(g.width);
        new.misses = std::mem::take(&mut g.misses);
        let code = (!compiled).then(|| g.take_code());
        *g = new;
        for (i, o) in others.iter_mut().enumerate() { o.as_mut().unwrap_or(&mut *g).wire = Some(Wire::new(i as u16)) }
        let keys = b.players.iter().map(|_| VecDeque::from(vec![0; b.delay as usize])).collect();
        g.group = Some(Box::new(Group { me, others, keys, gone: [false; PLAYERS], mine: 0, outbox: Vec::new(), at: 0, frame: 0, clock: b.clock, compiled: code, check: None }));
        Ok(())
    }
    /// The keys of everybody have come for the next frame.
    pub fn ready(&self) -> bool { self.keys.iter().all(|k| !k.is_empty()) }
    /// Keys from another player. False when they make no sense.
    pub fn receive(&mut self, from: u8, keys: u16) -> bool {
        let from = from as usize;
        if from == self.me || from >= self.keys.len() || self.gone[from] || self.keys[from].len() >= WAITING { return false }
        self.keys[from].push_back(keys & 0x3FF);
        true
    }
    /// The host only: from now on, it presses nothing in the place of a player who has left.
    pub fn leave(&mut self, id: u8, delay: u8) {
        if id as usize >= self.keys.len() || std::mem::replace(&mut self.gone[id as usize], true) { return }
        for _ in 0..delay { self.press(id as usize, 0) }
    }
    fn press(&mut self, id: usize, keys: u16) { self.keys[id].push_back(keys); self.outbox.push((id as u8, keys)) }

    pub(crate) fn run_frame(&mut self, g: &mut Gba) {
        if !self.ready() { return }
        self.press(self.me, self.mine);
        for i in 0..self.keys.len() { if self.gone[i] { self.press(i, 0) } }
        let mut all: Vec<&mut Gba> = self.others.iter_mut().map(|o| o.as_mut()).map(|o| o.ok_or(())).scan(Some(g), |g, o| Some(o.unwrap_or_else(|_| g.take().unwrap()))).collect();
        for (g, k) in all.iter_mut().zip(&mut self.keys) {
            g.clock.fixed = Some(self.clock + self.frame as i64 / 60);
            g.set_keys(k.pop_front().unwrap());
        }
        let end = FIRST + self.frame as u64 * FRAME;
        while self.at < end {
            self.at = (self.at + SLICE).min(end);
            for g in &mut all { g.run_until(self.at) }
            cable(&mut all);
        }
        for (i, g) in all.iter_mut().enumerate() { if i != self.me { g.apu.out.clear() } }
        if self.frame % 60 == 0 { self.check = Some((self.frame, all.iter().fold(0, |h, g| g.state(|h, d| hash(h, d), h)))) }
        self.frame += 1;
    }
}

/// Carries what the first console sends, and what the others answer.
fn cable(all: &mut [&mut Gba]) {
    let there: Vec<bool> = all.iter().map(|g| g.multi()).collect();
    let ready = there.iter().all(|t| *t);
    for g in all.iter_mut() { g.wire.as_mut().unwrap().ready = ready }
    let Some((word, at)) = all[0].wire.as_mut().unwrap().started.take() else { return };
    let mut words = [0xFFFF; PLAYERS];
    words[0] = word;
    for i in 1..all.len() { if there[i] { words[i] = all[i].io[0x95] } }
    for (g, there) in all.iter_mut().zip(there) {
        if !there { continue }
        g.io[0x94] |= 0x80; // everybody sees the transfer going on
        g.io[0x90..0x94].fill(0xFFFF);
        let w = g.wire.as_mut().unwrap();
        (w.at, w.words) = (at, words);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn computers_agree_and_go_on_without_a_player() {
        let rom = |n: u8| { let mut r = vec![0; 0x200]; r[..4].copy_from_slice(&0xEAFF_FFFEu32.to_le_bytes()); r[0x1FF] = n; &*r.leak() }; // an endless loop
        let mut all: Vec<Gba> = (0..3).map(|_| Gba::new(rom(0), &[])).collect();
        let b = Begin { delay: 2, clock: 5, players: all.iter().map(Info::new).collect() };
        let bytes = b.write();
        assert_eq!(Begin::from(&bytes).as_ref(), Some(&b));
        for n in 0..bytes.len() { assert_eq!(Begin::from(&bytes[..n]), None) }
        for (i, g) in all.iter_mut().enumerate() { Group::start(g, i, &b).unwrap() }
        // The third one leaves at once; the first one presses nothing in its place
        all.pop();
        all[0].group.as_mut().unwrap().leave(2, 2);
        let mut sums = Vec::new();
        for f in 0..130 {
            for i in 0..2 {
                all[i].set_keys((f % 7 * (i + 1)) as u16);
                assert!(all[i].ready());
                all[i].run_frame();
                let g = all[i].group.as_mut().unwrap();
                sums.extend(g.check.take());
                for (from, k) in std::mem::take(&mut g.outbox) { assert!(all[1 - i].group.as_mut().unwrap().receive(from, k)) }
            }
        }
        assert_eq!(sums.len(), 6);
        assert!(sums.chunks(2).all(|c| c[0] == c[1]));
        // Without the keys of the other, nothing moves
        for _ in 0..5 { all[0].run_frame() }
        assert!(!all[0].ready());
        assert!(!all[0].group.as_mut().unwrap().receive(0, 1) && !all[0].group.as_mut().unwrap().receive(9, 1));
        // A game that is not here
        let other = Begin { players: vec![b.players[0].clone(), Info::new(&Gba::new(rom(1), &[]))], ..b.clone() };
        assert!(Group::start(&mut all[0], 0, &other).unwrap_err().contains("joueur 2"));
        all[0].plug(None);
        assert!(all[0].ready() && all[0].group.is_none());
    }
}
