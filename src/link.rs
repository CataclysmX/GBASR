//! Link cable over a network, for the 3rd generation Pokémon games.
//!
//! A real cable exchanges a word 9 times per frame, far too often to wait for an answer from the network each time. These
//! games send packets of 9 transfers (a checksum, then 8 words) and ignore those that only hold zeros. So each console runs
//! at full speed on a cable of its own, which gives it the packets that have arrived, or an empty one. The host joins the
//! packets of everybody in rows: all consoles get the same rows in the same order.
use std::collections::VecDeque;

pub const PLAYERS: usize = 4;
const WORDS: usize = 8;
const ABSENT: u16 = 0xFFFF; // what a cable reads where nobody is ready
const MASTER: u16 = 0x8FFF; // the host sends it to end the handshake
const FRAME: u64 = 280_896;
const GAP: u64 = 12_608; // between two transfers of a packet, as the games do it
const GRACE: u32 = 120; // frames before the console notices that the others have left
pub type Words = [u16; WORDS];

/// `round`: how many times the cable had started when it was sent. What belongs to another round is thrown away.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Message {
    /// What a console shows during the handshake.
    Word { round: u16, from: u8, word: u16 },
    Start { round: u16, words: [u16; PLAYERS] },
    Packet { round: u16, from: u8, packet: Words },
    Row { round: u16, row: [Words; PLAYERS] },
    /// The game has closed its port, or the player is gone.
    Leave { round: u16, from: u8 },
}
use Message::*;

pub struct Link {
    id: usize,
    round: u16,
    words: [u16; PLAYERS],
    open: bool,
    /// Packets are being exchanged; the handshake is over.
    started: bool,
    slot: usize,
    mine: Words,
    row: [Words; PLAYERS],
    rows: VecDeque<[Words; PLAYERS]>,
    queues: [VecDeque<Words>; PLAYERS], // host only
    start: Option<[u16; PLAYERS]>,
    /// Who is not on the cable of this round, or no longer.
    left: [bool; PLAYERS],
    alone: u32,
    /// When the current transfer ends.
    pub(crate) at: u64,
    pub inbox: VecDeque<Message>,
    /// To send to the host, or from the host to everybody else.
    pub outbox: Vec<Message>,
}

impl Link {
    /// Player 0 is the host.
    pub fn new(id: usize) -> Link {
        Link { id, round: 0, words: [ABSENT; PLAYERS], open: false, started: false, slot: 0, mine: [0; WORDS], row: Default::default(), rows: VecDeque::new(),
            queues: Default::default(), start: None, left: [true; PLAYERS], alone: 0, at: u64::MAX, inbox: VecDeque::new(), outbox: Vec::new() }
    }
    pub(crate) fn round(&self) -> u16 { self.round }
    pub(crate) fn set_round(&mut self, round: u16) { self.round = round }
    /// What somebody who has just come must know.
    pub(crate) fn known(&self) -> Vec<Message> {
        (0..PLAYERS).filter(|i| self.words[*i] != ABSENT).map(|i| Word { round: self.round, from: i as u8, word: self.words[i] }).collect()
    }
    /// The connection with a player is lost.
    pub(crate) fn gone(&mut self, id: u8) {
        self.inbox.push_back(Word { round: self.round, from: id, word: ABSENT });
        self.inbox.push_back(Leave { round: self.round, from: id });
    }
    /// Bits 2 to 5 of SIOCNT: not the first console, somebody else is ready, number of the player.
    pub(crate) fn status(&self) -> u16 {
        let ready = self.started || (0..PLAYERS).any(|i| i != self.id && self.words[i] != ABSENT);
        (self.id != 0) as u16 * 4 | ready as u16 * 8 | (self.id as u16) << 4
    }
    /// The game changed the registers: `word` is ready to be sent, or None once the port is used for something else.
    pub(crate) fn set(&mut self, word: Option<u16>, now: u64) {
        let open = word.is_some();
        if open != self.open {
            if self.started { self.outbox.push(Leave { round: self.round, from: self.id as u8 }) }
            self.open = open;
            (self.started, self.slot, self.start, self.alone) = (false, 0, None, 0);
            self.rows.clear();
            self.at = if open && self.id != 0 { now + FRAME } else { u64::MAX };
        }
        let word = word.unwrap_or(ABSENT);
        // Not the end of the handshake: `Start` tells it, at the right moment
        if !self.started && word != MASTER && self.words[self.id] != word {
            self.words[self.id] = word;
            self.outbox.push(Word { round: self.round, from: self.id as u8, word });
        }
    }
    /// The host starts a transfer.
    /// The game is using the cable, and not only plugged in.
    pub(crate) fn in_use(&self) -> bool { self.open }
    pub(crate) fn begin(&mut self, now: u64) { if self.id == 0 && self.open { self.at = now + 2_620 * PLAYERS as u64 } }

    pub(crate) fn wait(&mut self) { self.at += GAP }

    fn next_round(&mut self) {
        self.round = self.round.wrapping_add(1);
        self.words = [ABSENT; PLAYERS];
        self.queues = Default::default();
        self.rows.clear();
    }
    /// Reads what has arrived, before each frame.
    pub(crate) fn receive(&mut self) {
        while let Some(m) = self.inbox.pop_front() {
            match m {
                Word { round, from, word } if round == self.round && from as usize != self.id => {
                    self.words[from as usize % PLAYERS] = word;
                    if self.id == 0 { self.outbox.push(m) }
                }
                Start { round, words } => {
                    self.next_round();
                    self.round = round;
                    self.left = words.map(|w| w == ABSENT);
                    if self.open { self.start = Some(words) }
                }
                Packet { round, from, packet } if round == self.round && self.id == 0 && self.queues[from as usize % PLAYERS].len() < 3600 => self.queues[from as usize % PLAYERS].push_back(packet),
                Leave { round, from } if round == self.round && from as usize != self.id => {
                    self.left[from as usize % PLAYERS] = true;
                    self.words[from as usize % PLAYERS] = ABSENT;
                    if self.id == 0 { self.outbox.push(m) }
                }
                Row { round, row } if round == self.round && (self.started || self.start.is_some()) && self.rows.len() < 3600 => self.rows.push_back(row),
                _ => {}
            }
        }
    }
    /// The end of a transfer: what the game sent becomes what everybody reads. None if nothing happens on the cable.
    pub(crate) fn transfer(&mut self, sent: u16) -> Option<[u16; PLAYERS]> {
        let now = std::mem::replace(&mut self.at, u64::MAX);
        if self.id != 0 { self.at = now + if self.started && self.slot < WORDS { GAP } else if self.started { FRAME - GAP * WORDS as u64 } else { FRAME } }
        if !self.started {
            if let Some(words) = self.start.take() { self.started = true; return Some(words) }
            let ready = (1..PLAYERS).any(|i| self.words[i] != ABSENT);
            if self.id == 0 && sent == MASTER && ready {
                let mut words = self.words;
                words[0] = MASTER;
                self.next_round();
                self.left = words.map(|w| w == ABSENT);
                self.outbox.push(Start { round: self.round, words });
                self.started = true;
                return Some(words);
            }
            let mut words = self.words;
            words[self.id] = sent;
            // A console that is not the first one has no clock: nothing happens until the first one is there
            return (words[0] != ABSENT).then_some(words);
        }
        if self.slot == 0 {
            // The others left, and nothing more is on its way. They may close a little earlier: not an error at once
            let gone = if self.id == 0 { (1..PLAYERS).all(|i| self.left[i] && self.queues[i].is_empty()) } else { self.left[0] && self.rows.is_empty() };
            self.alone = if gone { self.alone + 1 } else { 0 };
            if self.alone > GRACE { return (self.id == 0).then_some([ABSENT; PLAYERS]) }
            if self.id == 0 {
                self.row = std::array::from_fn(|i| self.queues[i].pop_front().unwrap_or_default());
                if self.row != <[Words; PLAYERS]>::default() { self.outbox.push(Row { round: self.round, row: self.row }) }
            } else { self.row = self.rows.pop_front().unwrap_or_default() }
            self.slot = 1;
            // Rows come late, so each game must find its own checksum correct: the network has its own checks
            return Some([sent; PLAYERS]);
        }
        let i = self.slot - 1;
        self.mine[i] = sent;
        self.slot = (self.slot + 1) % (WORDS + 1);
        if self.slot == 0 && self.mine != [0; WORDS] {
            if self.id == 0 { self.queues[0].push_back(self.mine) } else { self.outbox.push(Packet { round: self.round, from: self.id as u8, packet: self.mine }) }
        }
        Some(std::array::from_fn(|p| self.row[p][i]))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Plays the part of two games: a handshake, then packets that take 5 rounds to arrive.
    #[test]
    fn both_consoles_read_the_same_rows_however_late() {
        let mut all = [Link::new(0), Link::new(1)];
        let mut wire: VecDeque<(usize, usize, Message)> = VecDeque::new();
        let mut read: [Vec<[u16; PLAYERS]>; 2] = Default::default();
        for l in &mut all { l.set(Some(0xB9A0), 0) }
        for t in 0..60 {
            for i in 0..2 {
                while wire.iter().any(|m| m.0 <= t && m.1 == i) { let k = wire.iter().position(|m| m.1 == i).unwrap(); let m = wire.remove(k).unwrap(); all[i].inbox.push_back(m.2) }
                all[i].receive();
                let l = &mut all[i];
                if !l.started {
                    let word = if i == 0 && t > 20 { MASTER } else { 0xB9A0 };
                    let words = l.transfer(word);
                    if l.started { assert_eq!(words, Some([MASTER, 0xB9A0, ABSENT, ABSENT])) }
                } else {
                    assert_eq!(l.transfer(77), Some([77; PLAYERS]), "each game finds its own checksum");
                    for w in 0..WORDS as u16 {
                        let words = l.transfer(if t < 40 { (t as u16) << 8 | (i as u16) << 4 | w + 1 } else { 0 }).unwrap();
                        if words != [0; PLAYERS] { read[i].push(words) }
                    }
                }
                for m in l.outbox.drain(..) { wire.push_back((t + 5, 1 - i, m)) }
            }
        }
        assert!(read[0].len() > 100 && read[0].iter().any(|w| w[0] != 0 && w[1] != 0));
        assert_eq!(read[0], read[1]);
        // The guest leaves: the host is told after a while, not at once
        all[1].set(None, 0);
        all[0].inbox.extend(all[1].outbox.drain(..));
        all[0].receive();
        let mut frames = 0;
        while all[0].transfer(77) != Some([ABSENT; PLAYERS]) { frames += 1; assert!(frames < 2000) }
        assert!(frames > GRACE);
    }
}
