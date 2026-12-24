//! Patches of each game: values kept in its memory, turned on in the settings. Written like the codes of a CodeBreaker, so
//! that those found elsewhere work. The ROM is never changed: its code is already compiled.
use crate::{pokemon::{self, Hack}, Gba};

/// Those that come with the program, checked on these versions of the games.
const KNOWN: &str = include_str!("patches.txt");
/// File of the player, next to the game.
pub const FILE: &str = "patchs.txt";

#[derive(Default, Clone, Debug, PartialEq)]
pub struct Patch {
    pub name: String,
    pub on: bool,
    /// A line that this program does not understand: it cannot be turned on.
    pub broken: bool,
    codes: Vec<(u32, u16)>,
    /// Written once when the player turns it off, for what the game does not put back.
    off: Vec<(u32, u16)>,
    running: bool,
    /// Not in the memory: a hook in the code of the game.
    hack: Option<Hack>,
}

/// Name of the game in the settings and in the list: its code in the ROM, and its version.
pub fn game(rom: &[u8]) -> String {
    let code = rom.get(0xAC..0xB0).unwrap_or(b"????");
    let code: String = code.iter().map(|c| if c.is_ascii_alphanumeric() { *c as char } else { '_' }).collect();
    format!("{code}{}", rom.get(0xBC).unwrap_or(&0))
}

/// Everything that this ROM can have.
pub fn all(rom: &[u8], own: &str) -> Vec<Patch> {
    let mut all = list(&game(rom), own);
    if pokemon::can(rom) { all.splice(0..0, pokemon::NAMES.map(|(n, h)| Patch { name: n.into(), hack: Some(h), ..Patch::default() })); }
    all
}

/// The patches of a game, then those of the player.
pub fn list(game: &str, own: &str) -> Vec<Patch> {
    let known = KNOWN.split("\n== ").find_map(|part| part.strip_prefix(game)).unwrap_or("");
    let mut all = read(known);
    for p in read(own) { if all.iter().all(|a| a.name != p.name) { all.push(p) } }
    all
}

fn read(text: &str) -> Vec<Patch> {
    let mut all: Vec<Patch> = Vec::new();
    for line in text.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')) {
        if let Some(name) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            // `|` separates them in the settings
            all.push(Patch { name: name.trim().replace('|', "/"), ..Patch::default() });
            continue;
        }
        let Some(p) = all.last_mut() else { continue };
        let (list, line) = match line.strip_prefix('-') { Some(l) => (&mut p.off, l), None => (&mut p.codes, line) };
        match code(line) {
            // The first codes of a list describe the game, for the real device
            Some((a, _)) if a >> 28 < 2 => {}
            Some(c) => list.push(c),
            None => p.broken = true,
        }
    }
    for p in &mut all { p.broken |= p.codes.is_empty() }
    all
}

fn code(line: &str) -> Option<(u32, u16)> {
    let digits: String = line.split_whitespace().collect();
    if digits.len() != 12 || !digits.is_ascii() { return None }
    let (a, v) = (u32::from_str_radix(&digits[..8], 16).ok()?, u16::from_str_radix(&digits[8..], 16).ok()?);
    let memory = matches!(a >> 24 & 15, 2 | 3);
    matches!(a >> 28, 0 | 1).then_some((a, v)).or((matches!(a >> 28, 2 | 3 | 6 | 7 | 8 | 10 | 12) && memory).then_some((a, v)))
}

/// The console was replaced by a new one: everything is to be given again.
pub fn restart(all: &mut [Patch]) { for p in all { p.running = false } }

/// Gives the game what the player chose.
pub fn update(g: &mut Gba, all: &mut [Patch]) {
    if all.iter().all(|p| p.on == p.running) { return }
    for p in all.iter_mut() {
        if p.running && !p.on { write(g, &p.off) }
        p.running = p.on;
    }
    g.codes = all.iter().filter(|p| p.on).flat_map(|p| p.codes.clone()).collect();
    pokemon::install(g, all.iter().filter(|p| p.on).filter_map(|p| p.hack).collect());
}

/// To do before each frame. 3: byte, 8: 16 bits, 2: more bits, 6: fewer bits; 7 and A: the next one only if equal, or different.
/// C, that a CodeBreaker does not have: copies the byte that is there to that many bytes before.
pub(crate) fn write(g: &mut Gba, codes: &[(u32, u16)]) {
    let mut skip = false;
    for &(code, value) in codes {
        if std::mem::take(&mut skip) { continue }
        let a = code & 0x0FFF_FFFF;
        let (m, i) = if a >> 24 == 2 { (&mut g.ewram, a as usize & 0x3FFFF) } else { (&mut g.iwram, a as usize & 0x7FFF) };
        if code >> 28 == 3 { m[i] = value as u8; continue }
        if code >> 28 == 12 { if let Some(to) = i.checked_sub(value as usize) { m[to] = m[i] } continue }
        let i = i & !1;
        let old = u16::from_le_bytes([m[i], m[i + 1]]);
        let new = match code >> 28 {
            7 => { skip = old != value; continue }
            10 => { skip = old == value; continue }
            2 => old | value,
            6 => old & value,
            _ => value,
        };
        m[i..i + 2].copy_from_slice(&new.to_le_bytes());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_of_a_file_change_the_memory_until_they_are_off() {
        let text = "# note\n[Vie]\n0000ABCD 0007\n32000010 0063\nC2000010 0004\n72000020 0001\n82000030 1234\nA2000020 0001\n83000040 5678\n- 32000010 0005\n[Autre]\n42000000 0001\n[Vide]\n";
        let mut all = list("????0", text);
        assert_eq!(all.iter().map(|p| (p.name.as_str(), p.broken)).collect::<Vec<_>>(), [("Vie", false), ("Autre", true), ("Vide", true)]);
        let mut g = Gba::new(Box::leak(vec![0; 0x200].into_boxed_slice()), &[]);
        all[0].on = true;
        update(&mut g, &mut all);
        let codes = g.codes.clone();
        write(&mut g, &codes);
        assert_eq!(g.ewram[0xC], 0x63);
        assert_eq!((g.ewram[0x10], g.ewram[0x30], g.iwram[0x40], g.iwram[0x41]), (0x63, 0, 0x78, 0x56));
        all[0].on = false;
        update(&mut g, &mut all);
        assert_eq!((g.ewram[0x10], g.codes.len()), (5, 0));
    }

    #[test]
    fn those_of_the_program_are_all_right() {
        for part in KNOWN.split("\n== ").skip(1) {
            let all = list(&part[..5], "");
            assert!(!all.is_empty() && all.iter().all(|p| !p.broken && p.name.chars().count() <= 21), "{}", &part[..5]);
        }
    }
}
