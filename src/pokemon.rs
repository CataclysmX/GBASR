//! Patches of the third generation of Pokémon that need more than a value in memory. The compiled code cannot change, but
//! whatever a call returns to goes through the table of `Gba::run`: a hook takes that place while its patch is on, and
//! nothing is slower when it is off. The places are recognised by the shape of the code, the same in every version.
use crate::{Entry, Gba};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Hack { Exp(u32), Share, Battles, World, Scenes }
pub const NAMES: [(&str, Hack); 6] = [("Multi Exp", Hack::Share), ("Expérience x2", Hack::Exp(2)), ("Expérience x4", Hack::Exp(4)), ("Combats rapides", Hack::Battles), ("Exploration rapide", Hack::World), ("Transitions rapides", Hack::Scenes)];

const EXP_SHARE: u32 = 25;
const LUCKY_EGG: u32 = 40;
const POKEMON: u32 = 100; // bytes of one in the team

#[derive(Clone, Copy)]
struct Places {
    /// Cmd_getexp: experience of the one that fainted, item of each member of the team, twice, and "X gains N Exp. Points".
    result: u32, count: u32, member: u32, message: u32, print: u32,
    /// Its variables: share of those who hold an Exp. Share, the team, the one that gains, who fought, register that has the full experience.
    share: u32, team: u32, id: (u32, u32), fought: (u32, u32), full: usize,
    /// CallCallbacks, where it returns, gMain, and its byte with `inBattle`.
    game: u32, again: u32, main: u32, battle: u32,
    /// gPaletteFade, and whether its colours still wait to be shown: the fade stops until then.
    fade: u32, shown: u32,
}

/// Turned on: which ones, and the code that they replace.
pub(crate) struct Hacks { on: Vec<Hack>, p: Places, turns: u32, /** A scene was played in this turn. */ scene: bool, /** When the turn that was added started. */ free: Option<u64>, old: Vec<(usize, Entry)> }

/// Time that a turn may take without the rest of the console: two thirds of a picture.
const FREE: i32 = 190_000;

fn half(rom: &[u8], a: usize) -> u16 { rom.get(a..a + 2).map_or(0, |b| u16::from_le_bytes([b[0], b[1]])) }
fn literal(rom: &[u8], a: usize) -> Option<u32> {
    let at = (a + 4 & !3) + (half(rom, a) as usize & 255) * 4;
    (half(rom, a) >> 11 == 9).then(|| rom.get(at..at + 4)).flatten().map(|b| u32::from_le_bytes(b.try_into().unwrap()))
}
fn call(rom: &[u8], a: usize) -> Option<usize> {
    let (x, y) = (half(rom, a) as i32, half(rom, a + 2) as i32);
    (x >> 11 == 30 && y >> 11 == 31).then(|| (a as i32 + 4 + ((x << 21 >> 9) | (y & 0x7FF) << 1)) as usize)
}
/// The places with these instructions: (what they are, which bits count).
fn shapes<'a>(rom: &'a [u8], code: &'a [(u16, u16)]) -> impl Iterator<Item = usize> + 'a {
    (0..rom.len().saturating_sub(2 * code.len())).step_by(2).filter(|a| code.iter().enumerate().all(|(i, c)| half(rom, a + 2 * i) & c.1 == c.0))
}
/// The only one.
fn shape(rom: &[u8], code: &[(u16, u16)]) -> Option<usize> {
    let mut all = shapes(rom, code);
    all.next().filter(|_| all.next().is_none())
}

/// Tasks that play a scene, one step after the other: how a fight starts, Fly, falling in a hole...
const SCENE: [(u16, u16); 20] = [(0xB500, 0xFF8F), (0x0600, 0xFFFF), (0x0E00, 0xFFFF), (0x4D00, 0xFF00), (0x4A00, 0xFF00), (0x0081, 0xFFFF), (0x1809, 0xFFFF), (0x00C9, 0xFFFF), (0x188C, 0xFFFF), (0x2100, 0xFF00),
    (0x5E00, 0xFE00), (0x0080, 0xFFFF), (0x1940, 0xFFFF), (0x6801, 0xFFFF), (0x1C20, 0xFFFF), (0xF000, 0xF800), (0xF800, 0xF800), (0x0600, 0xFFFF), (0x2800, 0xFFFF), (0xD100, 0xFF00)];

fn places(rom: &[u8]) -> Option<Places> {
    let all = |v: u16| (v, 0xFFFF);
    let (bl, bl2, beq, bne) = ((0xF000, 0xF800), (0xF800, 0xF800), (0xD000, 0xFF00), (0xD100, 0xFF00));
    let result = shape(rom, &[all(0x2107), bl, bl2, all(0x0400), all(0x0C01), all(0x2E00), beq, all(0x0C44)])? + 6;
    let count = shape(rom, &[bl, bl2, all(0x0600), all(0x0E04), all(0x2C19), bne, all(0x3601), all(0x3701)])? + 4;
    let member = shape(rom, &[bl, bl2, all(0x0600), all(0x0E04), (0x4D00, 0xFF00), all(0x2C19), beq])? + 4;
    let call_print = (member..member + 0x400).step_by(2).find(|a| half(rom, *a) == 0x200D && call(rom, a + 2).is_some())? + 2;
    let team = (member - 0x60..member).step_by(2).find(|a| half(rom, *a) == 0x4348 && half(rom, a + 2) >> 8 == 0x49)? + 2;
    let state = literal(rom, member + 4)?;
    // Ruby and Sapphire have these variables at a fixed address, the others behind a pointer
    let ruby = state == 0x0200_0000;
    let body = shape(rom, &[all(0x6820), all(0x2800), beq, bl, bl2, all(0x6860), all(0x2800), beq, bl, bl2, all(0xBC10), all(0xBC01), all(0x4700)])?;
    let game = (body - 0x30..body).step_by(2).rev().find(|a| half(rom, *a) == 0xB510)?;
    let main = (game..body).step_by(2).find(|a| half(rom, *a) >> 8 == 0x4C).and_then(|a| literal(rom, a))?;
    let again = (0..0x2000).step_by(2).find(|a| call(rom, *a) == Some(game))? + 4;
    let fade = shape(rom, &[all(0xB500), (0x4800, 0xFF00), all(0x6800), all(0x2800), beq, all(0x20FF)])?;
    let fade = (literal(rom, fade + 2)?, literal(rom, (fade + 12..fade + 32).step_by(2).find(|a| half(rom, a + 2) == 0x7A40)?)?);
    let rom_at = |a: usize| 0x0800_0000 + a as u32;
    Some(Places {
        result: rom_at(result), count: rom_at(count), member: rom_at(member), message: rom_at(call_print + 4), print: rom_at(call(rom, call_print)?),
        share: literal(rom, result + 0x60)?, team: literal(rom, team)?,
        id: if ruby { (0, 0x0201_6018) } else { (state, 0x10) }, fought: if ruby { (0, 0x0201_605F) } else { (state, 0x53) }, full: if ruby { 10 } else { 9 },
        shown: fade.0, fade: fade.1, game: rom_at(game), again: rom_at(again), main, battle: main + if ruby { 0x43D } else { 0x439 },
    })
}

pub fn can(rom: &[u8]) -> bool { rom.get(0xA0..0xA7) == Some(b"POKEMON") && places(rom).is_some() }

/// Puts these hooks, and takes away those from before.
pub(crate) fn install(g: &mut Gba, on: Vec<Hack>) {
    if let Some(h) = g.hacks.take() { for (i, e) in h.old { g.entries[i] = e } }
    if on.is_empty() { return }
    let Some(p) = places(g.rom) else { return };
    let mut at = Vec::new();
    if on.iter().any(|h| matches!(h, Hack::Exp(_))) { at.push(p.result) }
    if on.contains(&Hack::Share) { at.extend([p.count, p.member, p.print]) }
    if on.iter().any(|h| matches!(h, Hack::Battles | Hack::World | Hack::Scenes)) { at.push(p.again) }
    if on.contains(&Hack::Scenes) { at.extend(shapes(g.rom, &SCENE).map(|a| 0x0800_0000 + a as u32)) }
    let mut old = Vec::new();
    for a in at {
        let i = g.index.get(a as usize >> 1 & 0xFF_FFFF).copied().unwrap_or(0) as usize;
        if i == 0 || g.entries[i - 1].0 != a | 1 { eprintln!("patch: {a:#x} is not compiled"); continue }
        old.push((i - 1, g.entries[i - 1]));
        g.entries[i - 1].1 = hook;
    }
    g.hacks = Some(Box::new(Hacks { on, p, turns: 0, scene: false, free: None, old }));
}

fn hook(g: &mut Gba) {
    let mut h = g.hacks.take().expect("hooks are only there with their patches");
    let at = g.next;
    let code = h.old.iter().find(|o| o.1.0 == at | 1).expect("one for each hook").1.1;
    let go = h.run(g, at);
    g.hacks = Some(h);
    if go { code(g) }
}

impl Hacks {
    /// Returns whether the game goes on with its own code from here.
    fn run(&mut self, g: &mut Gba, at: u32) -> bool {
        let p = self.p;
        let byte = |g: &Gba, (base, a): (u32, u32)| look::<1>(g, if base == 0 { a } else { look::<4>(g, base).wrapping_add(a) });
        let fought = |g: &Gba| byte(g, p.fought) & 1 != 0;
        if at == p.result {
            for h in &self.on { if let Hack::Exp(n) = h { g.r[0] *= n } }
            g.r[0] = g.r[0].min(0xFFFF); // the game keeps 16 bits
        } else if at == p.count {
            // Nobody holds the real one: those who fight have everything
            if g.r[0] & 255 == EXP_SHARE { g.r[0] = 0 }
        } else if at == p.member {
            let id = byte(g, p.id);
            let egg = look::<1>(g, p.team + id * POKEMON + 0x13) & 4 != 0;
            let full = look::<2>(g, g.r[p.full]);
            let mine = if fought(g) || egg { 0 } else { (full / 2).max(1) * if g.r[0] & 255 == LUCKY_EGG { 3 } else { 2 } / 2 };
            if mine > 0 { g.r[0] = EXP_SHARE }
            g.ewram[p.share as usize & 0x3FFFF..][..2].copy_from_slice(&(mine as u16).to_le_bytes());
        } else if at == p.print {
            // One message for each member of the team would be slower than the fight
            if g.r[14] == p.message | 1 && !fought(g) { g.next = p.message; return false }
        } else if at == p.again {
            // The game thinks several times for one picture. The music is not in there: it stays as it is
            let battle = look::<1>(g, p.battle) & 2 != 0;
            let scene = std::mem::take(&mut self.scene) || self.on.contains(&Hack::Scenes) && look::<1>(g, p.fade + 7) & 0x80 != 0;
            let most = if scene || battle && self.on.contains(&Hack::Battles) { 4 } else if !battle && self.on.contains(&Hack::World) { 2 } else { 0 };
            // What the last one did not use is given back, less a little: the next event stays after this moment
            if let Some(start) = self.free.take() { g.hold(-(FREE - 16 - (g.now() - start) as i64 as i32).max(0)) }
            let line = (g.io[3] as u32 + 228 - 160) % 228; // since the last picture
            self.turns += 1;
            // A fade made by the screen itself (mode 2) flips its "finished" bit at each turn, and only the next picture reads
            // it: with an even number of turns it would never end
            let last = look::<1>(g, p.fade + 9) & 0b1011 == 0b1010;
            if self.turns < most && !last && line < 200 && !g.linked() {
                // The same press must not count twice: newKeys and newAndRepeatedKeys
                let keys = p.main as usize + 0x2E & 0x7FFF;
                g.iwram[keys..keys + 4].fill(0);
                g.ewram[p.shown as usize & 0x3FFFC..][..4].fill(0);
                g.r[14] = p.again | 1;
                g.next = p.game;
                self.free = Some(g.now());
                g.hold(FREE);
                return false;
            }
            self.turns = 0;
        } else { self.scene = true }
        true
    }
}

/// Reads the memory without taking the game's time.
fn look<const N: usize>(g: &Gba, a: u32) -> u32 {
    let (m, i): (&[u8], usize) = match a >> 24 { 2 => (&g.ewram, a as usize & 0x3FFFF), 3 => (&g.iwram, a as usize & 0x7FFF), _ => return 0 };
    (0..N).fold(0, |v, k| v | (m.get(i + k).copied().unwrap_or(0) as u32) << (8 * k))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_hook_runs_before_the_code_and_leaves_it_as_it_was() {
        fn code(g: &mut Gba) { g.r[1] = g.r[0]; g.next = 0x0800_0200 }
        let entries: Vec<Entry> = vec![(0x0800_0101, code), (0x0800_0121, code), (0x0800_0141, code)];
        let mut g = Gba::new(Box::leak(vec![0; 0x400].into_boxed_slice()), &[&entries]);
        let p = Places { result: 0x0800_0100, count: 1, member: 0x0800_0120, message: 0x0800_0300, print: 0x0800_0140, share: 0x0200_0010, team: 0x0200_0100, id: (0, 0x0200_0000), fought: (0, 0x0200_0001), full: 9, game: 2, again: 3, main: 0, battle: 0, fade: 0, shown: 0 };
        g.hacks = Some(Box::new(Hacks { on: vec![Hack::Exp(2), Hack::Exp(4), Hack::Share], p, turns: 0, scene: false, free: None, old: (0..3).map(|i| (i, entries[i])).collect() }));
        let mut go = |g: &mut Gba, at: u32, r0: u32| { (g.next, g.r[0]) = (at, r0); hook(g); (g.r[1], look::<2>(g, p.share)) };
        assert_eq!(go(&mut g, p.result, 100).0, 800);
        assert_eq!(go(&mut g, p.result, 60000).0, 0xFFFF);
        g.r[9] = 0x0200_0020;
        g.ewram[0x20..0x22].copy_from_slice(&800u16.to_le_bytes());
        assert_eq!(go(&mut g, p.member, 0), (EXP_SHARE, 400)); // stayed behind
        assert_eq!(go(&mut g, p.member, LUCKY_EGG), (EXP_SHARE, 600));
        g.ewram[1] = 1;
        assert_eq!(go(&mut g, p.member, LUCKY_EGG), (LUCKY_EGG, 0)); // fought
        g.ewram[1] = 0;
        g.ewram[0x113] = 4;
        assert_eq!(go(&mut g, p.member, 0), (0, 0)); // an egg
        // The message: not for those who stayed behind
        g.r[14] = p.message | 1;
        (g.next, g.r[1]) = (p.print, 7);
        hook(&mut g);
        assert_eq!((g.next, g.r[1]), (p.message, 7));
        // Another turn in a fight, but not once a fade of the screen is finished: only the next picture sees it
        let p = Places { again: 0x0800_0100, game: 0x0800_0180, main: 0x0300_0000, battle: 0x0300_0100, fade: 0x0200_0200, shown: 0x0200_0210, result: 1, ..p };
        // Nor while the cable is used; plugged in only, it changes nothing
        for (mode, port, next) in [(0b0010, 0, p.game), (0b1010, 0, 0x0800_0200), (0b0010, 0x6000, 0x0800_0200)] {
            g.plug(Some(crate::link::Link::new(0)));
            g.wr16(0x0400_0134, 0);
            g.wr16(0x0400_0128, port);
            g.hacks = Some(Box::new(Hacks { on: vec![Hack::Battles], p, turns: 0, scene: false, free: None, old: (0..3).map(|i| (i, entries[i])).collect() }));
            g.iwram[0x100] = 2;
            g.ewram[0x209] = mode;
            g.io[3] = 0;
            g.next = p.again;
            hook(&mut g);
            assert_eq!(g.next, next);
        }
        install(&mut g, Vec::new());
        assert!(g.hacks.is_none() && g.entries.iter().all(|e| e.1 as usize == code as fn(&mut Gba) as usize));
    }
}
