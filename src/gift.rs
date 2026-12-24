//! "Distribution" cartridges: two consoles on a real cable, in the same program. The one of the player starts without its
//! game (Start and Select held on a real GBA) and gets a small program from the other one, which writes in the save.
use crate::{link::PLAYERS, Gba};

const SLICE: u64 = 1_000; // shorter than any transfer, so that both consoles see it end at the same time

/// The cable, seen from one of the consoles.
pub(crate) struct Wire {
    pub id: u16,
    /// The other console is ready too.
    pub ready: bool,
    /// The game starts a transfer: the word it sends, and when it ends.
    pub started: Option<(u16, u64)>,
    pub at: u64,
    pub words: [u16; PLAYERS],
}
impl Wire { pub fn new(id: u16) -> Wire { Wire { id, ready: true, started: None, at: u64::MAX, words: [0xFFFF; PLAYERS] } } }

/// What the BIOS of the player's console answers until the program has come.
#[derive(Default)]
struct Bios { next: u16, left: u16, header: Vec<u8> }
impl Bios {
    fn answer(&mut self, sent: u16) -> u16 {
        let word = self.next;
        if self.left > 0 {
            self.header.extend(sent.to_le_bytes());
            self.left -= 1;
            self.next = self.left << 8 | 2;
            return word;
        }
        self.next = match sent >> 8 {
            0x61 => { self.left = 0x60; self.header.clear(); 0x6002 }
            0x62 => 0x7202,
            0x63 | 0x64 => 0x7300,
            _ => 0,
        };
        word
    }
}

pub struct Gift {
    pub sender: Gba,
    pub player: Gba,
    bios: Option<Bios>,
    changed: bool,
    quiet: u32, // frames since the last write in the save
}

impl Gift {
    pub fn new(sender: &'static [u8], game: &'static [u8], save: &[u8]) -> Gift {
        let (mut sender, mut player) = (Gba::new(sender, &[]), Gba::new(game, &[]));
        sender.wire = Some(Wire::new(0));
        player.wire = Some(Wire::new(1));
        player.load_save(save);
        Gift { sender, player, bios: Some(Bios::default()), changed: false, quiet: 0 }
    }
    /// The program has arrived in the console of the player.
    pub fn received(&self) -> bool { self.bios.is_none() }

    /// The new save, once the program has finished writing it.
    pub fn saved(&self) -> Option<&[u8]> { (self.changed && self.quiet == 120).then_some(&self.player.save) }

    /// Until the console of the sender has drawn a picture.
    pub fn run_frame(&mut self) {
        self.sender.frame_done = false;
        while !self.sender.frame_done {
            self.sender.run_for(SLICE);
            let ready = self.sender.multi();
            if self.bios.is_none() {
                self.player.frame_done = false;
                self.player.run_for(SLICE);
                self.sender.wire.as_mut().unwrap().ready = self.player.multi();
            }
            self.player.wire.as_mut().unwrap().ready = ready;
            if let Some((word, at)) = self.sender.wire.as_mut().unwrap().started.take() {
                let other = match &mut self.bios { Some(b) => b.answer(word), None if self.player.multi() => self.player.io[0x95], None => 0xFFFF };
                let words = [word, other, 0xFFFF, 0xFFFF];
                if self.bios.is_none() { self.player.io[0x94] |= 0x80 } // it sees the transfer going on
                let wait = at.saturating_sub(self.sender.now());
                for (g, there) in [(&mut self.sender, true), (&mut self.player, self.bios.is_none())] {
                    let at = g.now() + wait;
                    if let (true, Some(w)) = (there, &mut g.wire) { (w.at, w.words) = (at, words) }
                }
            }
            if let Some([from, to]) = self.sender.multiboot.take() { self.boot(from, to) }
        }
        self.quiet += 1;
        if std::mem::take(&mut self.player.save_dirty) { (self.changed, self.quiet) = (true, 0) }
    }
    fn boot(&mut self, from: u32, to: u32) {
        let Some(bios) = self.bios.take() else { return };
        let mut program = bios.header;
        program.resize(0xC0, 0);
        program.extend((from..to.min(from + 0x3FF40)).map(|a| self.sender.rd8(a) as u8));
        program[0xC4] = 3; // came by the link port, to the second console
        program[0xC5] = 1;
        self.player.ewram[..program.len()].copy_from_slice(&program);
        // The BIOS leaves the port as it is, and the program waits for the end of the last transfers
        (self.player.io[0x94], self.player.io[0x9A]) = (0x2003, 0);
        self.player.next = 0x0200_00C0;
    }
}
