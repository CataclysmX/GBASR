//! Texts of a game: found in its ROM, written in a PO file (the usual format of translators), and put back before the
//! game is compiled. The ROM in `roms/` never changes.
use std::{collections::{BTreeMap, BTreeSet, HashMap}, fmt::Write, fs, path::Path};

pub const FILE: &str = "textes.po";
pub const TABLE: &str = "table.tbl";
pub const PROBLEMS: &str = "textes-problemes.txt";
const LONGEST: usize = 2000;

/// How the bytes of a game are read as characters.
pub struct Table { chars: HashMap<Vec<u8>, String>, bytes: HashMap<String, Vec<u8>>, end: u8, newline: Option<u8>, kind: Kind, /** Of the longest entry. */ most: usize, letters: [bool; 256] }
#[derive(PartialEq, Clone, Copy)]
enum Kind { Ascii, Pokemon, File }

/// Generation 3 of Pokémon, in European languages.
const POKEMON: &[(u8, &str)] = &[(0x00, " ÀÁÂÇÈÉÊËÌ"), (0x0B, "ÎÏÒÓÔŒÙÚÛÑßàá"), (0x19, "çèéêëì"), (0x20, "îïòóôœùúûñºª"), (0x2D, "&+"), (0x35, "=;"), (0x51, "¿¡"),
    (0x5A, "Í%()"), (0x68, "â"), (0x6F, "í"), (0x79, "↑↓←→"), (0x85, "<>"), (0xA1, "0123456789!?.-·…“”‘’♂♀"), (0xB8, ",×/ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz▶:ÄÖÜäöü")];
const NAMES: [(&str, u8); 5] = [("{JOUEUR}", 1), ("{VAR1}", 2), ("{VAR2}", 3), ("{VAR3}", 4), ("{RIVAL}", 6)];
/// Bytes that follow 0xFC and its command.
const ARGS: [usize; 25] = [0, 1, 1, 1, 3, 1, 1, 0, 1, 0, 0, 2, 1, 1, 1, 0, 2, 1, 1, 1, 1, 0, 0, 0, 0];

/// What translators type, for alphabets that do not have it.
const INSTEAD: &str = "’' ‘' '’ “\" ”\" \"” «\" »\" –- —- …... œoe ŒOE æae ÆAE àa âa áa äa ãa åa ça ée èe êe ëe îi ïi íi ìi ôo öo óo òo õo ùu ûu üu úu ñn ýy ÿy ÀA ÂA ÁA ÄA ÇC ÉE ÈE ÊE ËE ÎI ÏI ÍI ÌI ÔO ÖO ÓO ÒO ÙU ÛU ÜU ÚU ÑN";

impl Table {
    fn new(pairs: impl Iterator<Item = (Vec<u8>, String)>, end: u8, newline: Option<u8>, kind: Kind) -> Table {
        let mut t = Table { chars: HashMap::new(), bytes: HashMap::new(), end, newline, kind, most: 1, letters: [false; 256] };
        for (b, c) in pairs {
            // A character that is there twice: the second one is shown as a code, to come back as it was
            if c.contains(['{', '}', '\n']) || t.bytes.contains_key(&c) { continue }
            t.bytes.insert(c.clone(), b.clone());
            t.most = t.most.max(b.len());
            if b.len() == 1 { t.letters[b[0] as usize] = c.chars().all(char::is_alphabetic) }
            t.chars.insert(b, c);
        }
        t
    }
    /// `file`: a table for this game, lines `41=A`, and `/00` for the byte that ends a text.
    fn choose(rom: &[u8], file: Option<&str>) -> Result<Table, String> {
        if let Some(f) = file {
            let hex = |s: &str| (!s.is_empty() && s.len() % 2 == 0 && s.is_ascii()).then(|| (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).ok()).collect::<Option<Vec<u8>>>()).flatten();
            let (mut pairs, mut end, mut newline) = (Vec::new(), 0, None);
            for (n, l) in f.lines().enumerate().map(|(n, l)| (n + 1, l.trim_start_matches('\u{feff}'))).filter(|l| !l.1.trim().is_empty()) {
                let bad = || format!("{TABLE}, ligne {n} : attendu 41=A, 0A=\\n ou /00");
                if let Some(e) = l.strip_prefix('/') { end = *hex(e.trim()).filter(|h| h.len() == 1).ok_or_else(bad)?.first().unwrap(); continue }
                let (b, c) = l.split_once('=').ok_or_else(bad)?;
                let b = hex(b.trim()).filter(|b| b.len() <= 4).ok_or_else(bad)?;
                if c == "\\n" && b.len() == 1 { newline = Some(b[0]) } else if c.is_empty() { return Err(bad()) } else { pairs.push((b, c.to_string())) }
            }
            return Ok(Table::new(pairs.into_iter(), end, newline, Kind::File));
        }
        // The Japanese ones have another alphabet
        if crate::net::can(rom) && rom[0xAF] != b'J' {
            return Ok(Table::new(POKEMON.iter().flat_map(|(at, s)| s.chars().enumerate().map(move |(i, c)| (vec![at + i as u8], c.to_string()))), 0xFF, Some(0xFE), Kind::Pokemon));
        }
        let all = (0x20..0x7F).chain(0xA1..=0xFF).map(|b: u8| (vec![b], (b as char).to_string()));
        Ok(Table::new(all, 0, Some(0x0A), Kind::Ascii))
    }
    /// Length of the special code at the start of `b`; 0: an ordinary character.
    fn code(&self, b: &[u8]) -> usize {
        if self.kind != Kind::Pokemon { return 0 }
        match b[0] { 0xFC => 2 + b.get(1).and_then(|c| ARGS.get(*c as usize)).copied().unwrap_or(0), 0xFD | 0xF7..=0xF9 => 2, _ => 0 }
    }
    fn char(&self, b: &[u8]) -> Option<(usize, &str)> { (1..=self.most.min(b.len())).rev().find_map(|n| self.chars.get(&b[..n]).map(|c| (n, c.as_str()))) }
    /// Length of the text, without its end.
    fn len(&self, b: &[u8]) -> Option<usize> {
        let mut i = 0;
        while i < LONGEST.min(b.len()) {
            if b[i] == self.end { return Some(i) }
            i += self.code(&b[i..]).max(self.char(&b[i..]).map_or(1, |c| c.0));
        }
        None
    }
    fn decode(&self, b: &[u8]) -> String {
        let (mut s, mut i) = (String::new(), 0);
        while i < b.len() {
            let n = self.code(&b[i..]).min(b.len() - i);
            if n > 0 {
                match NAMES.iter().find(|x| b[i] == 0xFD && x.1 == b[i + n - 1]) {
                    Some(x) => s.push_str(x.0),
                    None => { s.push('{'); for c in &b[i..i + n] { write!(s, "{c:02X}").unwrap() } s.push('}') }
                }
                i += n;
                continue;
            }
            match (b[i], self.char(&b[i..])) {
                (0xFB, _) if self.kind == Kind::Pokemon => s.push_str("{P}\n"),
                (0xFA, _) if self.kind == Kind::Pokemon => s.push_str("{L}\n"),
                (c, _) if Some(c) == self.newline => s.push('\n'),
                (_, Some((n, c))) => { s.push_str(c); i += n; continue }
                (c, _) => write!(s, "{{{c:02X}}}").unwrap(),
            }
            i += 1;
        }
        s
    }
    fn encode(&self, s: &str) -> Result<Vec<u8>, String> {
        let (mut b, mut rest) = (Vec::new(), s);
        while let Some(c) = rest.chars().next() {
            if c == '{' {
                let (code, after) = rest.split_once('}').ok_or("accolade { sans }")?;
                rest = after;
                let hex = &code[1..];
                match (hex, NAMES.iter().find(|n| n.0[1..n.0.len() - 1] == *hex)) {
                    ("P" | "L", _) if self.kind == Kind::Pokemon => {
                        b.push(if hex == "P" { 0xFB } else { 0xFA });
                        rest = rest.strip_prefix('\n').unwrap_or(rest);
                    }
                    (_, Some(n)) if self.kind == Kind::Pokemon => b.extend([0xFD, n.1]),
                    _ if !hex.is_empty() && hex.len() % 2 == 0 && hex.bytes().all(|c| c.is_ascii_hexdigit()) => b.extend((0..hex.len()).step_by(2).map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())),
                    _ => return Err(format!("code inconnu : {{{hex}}}")),
                }
                continue;
            }
            if c == '\n' { b.push(self.newline.ok_or("retour à la ligne impossible")?); rest = &rest[1..]; continue }
            if c == '\r' { rest = &rest[1..]; continue }
            // Tables may have entries of several characters
            let ends = rest.char_indices().map(|(i, c)| i + c.len_utf8()).take(8).collect::<Vec<_>>();
            if let Some((e, x)) = ends.iter().rev().find_map(|e| self.bytes.get(&rest[..*e]).map(|x| (*e, x))) { b.extend(x); rest = &rest[e..]; continue }
            let other = if c == '\u{a0}' || c == '\u{202f}' { Some(" ") } else { INSTEAD.split(' ').find_map(|x| x.strip_prefix(c)) };
            let other = other.and_then(|o| o.chars().map(|c| self.bytes.get(c.encode_utf8(&mut [0; 4]) as &str)).collect::<Option<Vec<_>>>());
            b.extend(other.ok_or_else(|| format!("caractère absent du jeu : {c}"))?.into_iter().flatten());
            rest = &rest[c.len_utf8()..];
        }
        Ok(b)
    }
}

/// A text of the ROM.
pub struct Entry { at: usize, len: usize, pointers: Vec<usize>, room: usize, pub text: String }

/// Does this look like words, rather than drawings or code read as characters?
fn words(s: &str, least: usize) -> bool {
    let (mut all, mut letters, mut plain, mut vowels, mut caps, mut words, mut codes) = (0, 0, 0, 0, 0, 0, 0);
    let (mut same, mut hard, mut last, mut code) = (0, 0, ' ', false);
    let mut seen = BTreeSet::new();
    for c in s.chars() {
        if c == '{' { code = true; codes += 1; last = ' ' }
        if code { code = c != '}'; continue }
        if c.is_whitespace() { (last, hard) = (' ', 0); continue }
        all += 1;
        if c.is_alphabetic() {
            letters += 1;
            seen.insert(c.to_ascii_lowercase());
            plain += c.is_ascii() as usize;
            words += !last.is_alphabetic() as usize;
            // A capital inside a word, as in "xaHB"
            caps += (last.is_lowercase() && c.is_uppercase()) as usize;
            same = if c == last { same + 1 } else { 0 };
            let vowel = !c.is_ascii() || "aeiouyAEIOUY".contains(c);
            vowels += vowel as usize;
            hard = if vowel { 0 } else { hard + 1 };
            if same > 1 || hard > 5 { return false }
        } else {
            hard = 0;
            if !c.is_ascii() && !"…“”‘’¿¡«»·♂♀".contains(c) { codes += 1 }
        }
        last = c;
    }
    letters >= least && letters * 4 >= all * 3 - 3.min(all) && plain * 4 >= letters * 3 && vowels * 6 >= letters && vowels * 5 <= letters * 4
        && caps * 12 <= letters && codes <= 2 + letters / 4 && seen.len() >= (letters / 3).clamp(2, 4) && words * 14 >= letters / 2
}

fn word(rom: &[u8], p: usize) -> usize { u32::from_le_bytes(rom[p..p + 4].try_into().unwrap()) as usize }
/// Is the word at `p` really used as an address? Pictures and sounds hold any number. Either code reads it, or it is in a
/// list with others.
fn address(rom: &[u8], p: usize) -> bool {
    let half = |a: usize| u16::from_le_bytes([rom[a], rom[a + 1]]) as usize;
    let rom_word = |a: usize| (0x0800_00C0..0x0800_0000 + rom.len()).contains(&word(rom, a));
    (1..=8).any(|i| p >= 4 * i && rom_word(p - 4 * i) || p + 4 * i + 4 <= rom.len() && rom_word(p + 4 * i))
        || (p.saturating_sub(1024)..p).step_by(2).any(|a| half(a) >> 11 == 9 && (a + 4 & !3) + (half(a) & 255) * 4 == p)
        || (p.saturating_sub(4096)..p).step_by(4).any(|a| word(rom, a) & 0x0FFF_0000 == 0x059F_0000 && a + 8 + (word(rom, a) & 0xFFF) == p)
}

fn find(rom: &[u8], t: &Table) -> Vec<Entry> {
    let mut targets: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    let mut last = 0;
    for p in (0..rom.len().saturating_sub(4)).step_by(if t.kind == Kind::Pokemon { 1 } else { 4 }) {
        if rom[p + 3] & 0xFE != 8 { continue }
        let at = word(rom, p) - 0x0800_0000;
        if at < 0xC0 || at >= rom.len() { continue }
        // The scripts of Pokémon put addresses anywhere, but after a few known commands
        if p % 4 != 0 {
            let after = |n: usize, test: &dyn Fn(&[u8]) -> bool| p >= n && test(&rom[p - n..p]);
            if !(after(2, &|b| b == [0x0F, 0] || b[0] == 0x85 && b[1] < 3) || after(1, &|b| b == [0x67]) || after(6, &|b| b[0] == 0x5C && b[1] < 16) || p == last + 4) { continue }
            last = p;
        }
        targets.entry(at).or_default().push(p);
    }
    let mut all: BTreeMap<usize, Entry> = BTreeMap::new();
    let new = |all: &mut BTreeMap<usize, Entry>, at: usize, len: usize, pointers: Vec<usize>, room: usize, least: usize| {
        let text = t.decode(&rom[at..at + len]);
        if !words(&text, least) || t.encode(&text).as_deref() != Ok(&rom[at..at + len]) { return }
        all.entry(at).or_insert(Entry { at, len, pointers, room, text });
    };
    let mut add = |at: usize, len: usize, pointers: Vec<usize>, least: usize| new(&mut all, at, len, pointers, len, least);
    for (at, mut pointers) in targets {
        let Some(len) = t.len(&rom[at..]).filter(|n| *n >= 2) else { continue };
        // Those of scripts were checked above. Without any, the text can only change where it is
        pointers.retain(|p| p % 4 != 0 || address(rom, *p));
        add(at, len, pointers, if t.kind == Kind::Pokemon { 2 } else { 3 });
    }
    // Texts come together: a few letters alone are something else
    let letters = |e: &Entry| e.text.chars().filter(|c| c.is_alphabetic()).count();
    let (mut group, mut sum, mut end) = (Vec::new(), 0, 0);
    let mut alone = Vec::new();
    for e in all.values() {
        if e.at > end + 8 { if sum < 24 { alone.append(&mut group) } (group, sum) = (Vec::new(), 0) }
        group.push(e.at);
        sum += letters(e);
        end = end.max(e.at + e.len);
    }
    if sum < 24 { alone.append(&mut group) }
    for at in alone { all.remove(&at); }
    let mut add = |at: usize, len: usize, pointers: Vec<usize>, room: usize, least: usize| new(&mut all, at, len, pointers, room, least);
    // Lists of names at regular places, that no address points to
    let name = |at: usize| -> Option<usize> {
        if at == 0 || !t.letters[rom[at] as usize] || t.letters[rom[at - 1] as usize] { return None }
        let n = rom[at..].iter().take(20).position(|b| *b == t.end).filter(|n| *n >= 2)?;
        t.decode(&rom[at..at + n]).chars().all(|c| c.is_alphanumeric() || " -'’.♂♀".contains(c)).then_some(n)
    };
    let names: BTreeMap<usize, usize> = (0..rom.len() - 24).filter_map(|at| Some((at, name(at)?))).collect();
    let mut lists: Vec<(usize, usize, usize)> = Vec::new(); // how many, start, distance
    for at in names.keys() {
        for d in 6..=64 {
            if names.contains_key(&at.wrapping_sub(d)) { continue }
            let n = (1..).take_while(|i| names.contains_key(&(at + i * d))).count() + 1;
            if n >= 20 { lists.push((n, *at, d)) }
        }
    }
    lists.sort_unstable_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    let mut taken = BTreeSet::new();
    for (n, start, d) in lists {
        let places: Vec<usize> = (0..n).map(|i| start + i * d).collect();
        if places.iter().any(|p| taken.contains(p)) { continue }
        // The longest name says how much room there is
        let room = places.iter().map(|p| names[p]).max().unwrap();
        for p in places { taken.insert(p); add(p, names[&p], Vec::new(), room, 2) }
    }
    // Texts that the game reaches in its own way
    if t.kind != Kind::Pokemon {
        let mut start = 0;
        for end in (0..rom.len()).filter(|i| rom[*i] == t.end) {
            if (6..LONGEST).contains(&(end - start)) { add(start, end - start, Vec::new(), end - start, 6) }
            start = end + 1;
        }
    }
    all.into_values().collect()
}

/// The table for this game, and its texts.
fn read(rom: &[u8], table: Option<&str>) -> Result<(Table, Vec<Entry>), String> {
    let mut t = Table::choose(rom, table)?;
    if t.kind == Kind::Ascii {
        // Some games go to the next line with 0x0D alone
        let count = |b: u8| rom.windows(3).filter(|w| w[1] == b && w[0].is_ascii_alphabetic() && w[2].is_ascii_alphabetic()).count();
        if count(0x0D) > count(0x0A) { t.newline = Some(0x0D) }
    }
    let all = find(rom, &t);
    // Only the accents that the game really uses can be drawn
    if t.kind == Kind::Ascii {
        let used: BTreeSet<char> = all.iter().filter(|e| !e.pointers.is_empty()).flat_map(|e| e.text.chars()).collect();
        t.bytes.retain(|c, _| c.is_ascii() || c.chars().all(|c| used.contains(&c)));
    }
    Ok((t, all))
}

fn quote(out: &mut String, key: &str, s: &str) {
    out.push_str(key);
    if s.contains('\n') { out.push_str(" \"\"") }
    for l in s.split_inclusive('\n') { write!(out, "{}\"{}\"", if s.contains('\n') { "\n" } else { " " }, l.replace('\\', "\\\\").replace('"', "\\\"").replace('\n', "\\n")).unwrap() }
    if s.is_empty() { out.push_str(" \"\"") }
    out.push('\n');
}

struct Line { place: String, from: String, to: String, sure: bool }
/// The entries of a PO file.
fn parse(po: &str) -> Vec<Line> {
    let (mut all, mut now, mut field) = (Vec::new(), [String::new(), String::new(), String::new()], 0);
    let mut sure = true;
    let mut finish = |now: &mut [String; 3], sure: bool| { let [place, from, to] = std::mem::take(now); if !from.is_empty() { all.push(Line { place, from, to, sure }) } };
    for l in po.trim_start_matches('\u{feff}').lines().map(str::trim) {
        if l.starts_with('#') {
            if field == 2 { finish(&mut now, sure); (field, sure) = (0, true) }
            if l.starts_with("#,") && l.contains("fuzzy") { sure = false }
            continue;
        }
        let rest = match ["msgctxt ", "msgid ", "msgstr "].iter().position(|k| l.starts_with(k)) {
            Some(f) => {
                if f < 2 && field == 2 { finish(&mut now, sure); sure = true }
                field = f;
                l.split_once(' ').unwrap().1.trim()
            }
            None => l,
        };
        let Some(q) = rest.strip_prefix('"').and_then(|r| r.strip_suffix('"')) else { continue };
        let mut chars = q.chars();
        while let Some(c) = chars.next() {
            now[field].push(if c != '\\' { c } else { match chars.next() { Some('n') => '\n', Some('r') => '\r', Some('t') => '\t', Some(c) => c, None => break } });
        }
    }
    finish(&mut now, sure);
    all
}

/// Has anything been translated in this file?
pub fn translated(po: &str) -> bool { parse(po).iter().any(|l| l.sure && !l.to.is_empty() && l.to != l.from) }

fn write(all: &[Entry], old: &[Line], title: &str) -> String {
    let done: HashMap<(&str, &str), &Line> = old.iter().map(|l| ((l.place.as_str(), l.from.as_str()), l)).collect();
    let mut out = format!("# {}\n# Traduire dans msgstr ; vide = texte d'origine. Garder les codes entre accolades.\n# Pokemon : {{P}} = nouvelle page, {{L}} = ligne suivante.\nmsgid \"\"\nmsgstr \"\"\n\"Content-Type: text/plain; charset=UTF-8\\n\"\n\"Content-Transfer-Encoding: 8bit\\n\"\n", title.replace('\n', " "));
    for e in all {
        let place = format!("{:07X}", e.at);
        let line = done.get(&(place.as_str(), e.text.as_str()));
        out.push('\n');
        if e.pointers.is_empty() { writeln!(out, "#. {} octets au plus", e.room).unwrap() }
        if line.is_some_and(|l| !l.sure) { out.push_str("#, fuzzy\n") }
        quote(&mut out, "msgctxt", &place);
        quote(&mut out, "msgid", &e.text);
        quote(&mut out, "msgstr", line.map_or("", |l| &l.to));
    }
    out
}

fn optional(p: &Path) -> Result<Option<String>, String> {
    match fs::read(p) {
        Ok(d) => String::from_utf8(d).map(Some).map_err(|_| format!("{} doit être enregistré en UTF-8", p.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("{} : {e}", p.display())),
    }
}

/// Writes the texts of a game in its folder. What was already translated stays. Returns how many there are.
pub fn export(rom: &[u8], folder: &Path, title: &str) -> Result<usize, String> {
    let (_, all) = read(rom, optional(&folder.join(TABLE))?.as_deref())?;
    let file = folder.join(FILE);
    let old = optional(&file)?;
    let lines = parse(old.as_deref().unwrap_or(""));
    if all.is_empty() { return Ok(0) }
    let error = |e: std::io::Error| format!("{} : {e}", file.display());
    fs::create_dir_all(folder).map_err(error)?;
    // Another table changes the texts, and the translations would no longer find theirs
    if old.is_some() { fs::copy(&file, file.with_extension("po.bak")).map_err(error)?; }
    crate::frontend::write_save(&file, write(&all, &lines, title).as_bytes()).map_err(error)?;
    Ok(all.len())
}

/// Puts the translated texts of `folder` in the ROM. Returns how many, and what could not be done.
pub fn import(rom: &mut Vec<u8>, folder: &Path) -> Result<(usize, Vec<String>), String> {
    let Some(po) = optional(&folder.join(FILE))? else { return Ok((0, Vec::new())) };
    let lines = parse(&po);
    if !lines.iter().any(|l| l.sure && !l.to.is_empty()) { return Ok((0, Vec::new())) }
    let (t, all) = read(rom, optional(&folder.join(TABLE))?.as_deref())?;
    Ok(put(rom, &t, &all, &lines))
}
fn put(rom: &mut Vec<u8>, t: &Table, all: &[Entry], lines: &[Line]) -> (usize, Vec<String>) {
    let (mut done, mut problems) = (0, Vec::new());
    // Longer texts go after the end of the ROM. Not with an EEPROM: above 16 MB, it answers at other addresses
    let eeprom = rom.windows(8).step_by(4).any(|w| w == b"EEPROM_V");
    let most = if eeprom && rom.len() <= 0x100_0000 { 0x100_0000 } else { 0x200_0000 };
    let pad = *rom.last().unwrap_or(&0);
    let unused = if pad == 0 || pad == 0xFF { rom.iter().rev().take_while(|b| **b == pad).count() } else { 0 };
    let (mut free, stop) = if rom.len() + 0x10_0000 <= most { (rom.len(), most) } else { ((rom.len() - unused + 0x100).next_multiple_of(4), rom.len()) };
    for l in lines.iter().filter(|l| l.sure && !l.to.is_empty() && l.to != l.from) {
        let mut problem = |why: String| problems.push(format!("{} « {} » : {why}", l.place, l.from.chars().take(40).collect::<String>().replace('\n', " ")));
        let found = usize::from_str_radix(&l.place, 16).ok().and_then(|at| all.binary_search_by_key(&at, |e| e.at).ok()).filter(|i| all[*i].text == l.from);
        let Some(i) = found else { problem("ce texte n'est pas dans cette version du jeu".into()); continue };
        let e = &all[i];
        let new = match t.encode(&l.to) { Ok(n) => n, Err(why) => { problem(why); continue } };
        if t.len(&[&new[..], &[t.end]].concat()) != Some(new.len()) { problem(format!("trop long, ou contient le code de fin {{{:02X}}}", t.end)); continue }
        // Another text may be the end of this one
        let shared = all.get(i + 1).is_some_and(|n| n.at <= e.at + e.len);
        if e.pointers.is_empty() || new.len() <= e.len && !shared {
            if new.len() > e.room { problem(format!("trop long : {} octets, {} au plus", new.len(), e.room)); continue }
            rom[e.at..e.at + new.len()].copy_from_slice(&new);
            rom[e.at + new.len()..=e.at + e.len.max(new.len())].fill(t.end);
        } else {
            if free + new.len() + 4 > stop { problem("plus de place dans la cartouche".into()); continue }
            let end = free + new.len();
            if rom.len() <= end { rom.resize((end + 1).next_multiple_of(4), t.end) }
            rom[free..end].copy_from_slice(&new);
            rom[end] = t.end;
            for p in &e.pointers { rom[*p..p + 4].copy_from_slice(&(0x0800_0000 + free as u32).to_le_bytes()) }
            free = (end + 1).next_multiple_of(4);
        }
        done += 1;
    }
    (done, problems)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn game() -> Vec<u8> {
        let mut rom = vec![0u8; 0x1000];
        rom[0x200..0x215].copy_from_slice(b"Hello world and moon\0");
        rom[0x215..0x222].copy_from_slice(b"Caf\xE9 \"d'ici\"\0"); // unaligned end, an accent
        rom[0x100..0x104].copy_from_slice(&0x0800_0200u32.to_le_bytes());
        rom[0x11C..0x120].copy_from_slice(&0x0800_0200u32.to_le_bytes());
        rom[0x140..0x144].copy_from_slice(&0x0800_0200u32.to_le_bytes()); // alone: a number like another
        rom[0x104..0x108].copy_from_slice(&0x0800_0215u32.to_le_bytes());
        rom[0x300..0x30E].copy_from_slice(b"No address at\0");
        rom
    }

    #[test]
    fn texts_go_out_and_come_back_longer() {
        let mut rom = game();
        let (t, all) = read(&rom, None).unwrap();
        assert_eq!(all.iter().map(|e| (e.at, e.text.as_str(), e.pointers.len())).collect::<Vec<_>>(), [(0x200, "Hello world and moon", 2), (0x215, "Café \"d'ici\"", 1), (0x300, "No address at", 0)]);
        let po = write(&all, &[], "x");
        assert!(!translated(&po));
        let po = po.replace("msgid \"Hello world and moon\"\nmsgstr \"\"", "msgid \"Hello world and moon\"\nmsgstr \"\"\n\"Bonjour à tous,\\n\"\n\"mes amis café\"")
            .replace("msgid \"No address at\"\nmsgstr \"\"", "msgid \"No address at\"\nmsgstr \"Beaucoup trop long\"")
            .replace("d'ici\\\"\"\nmsgstr \"\"", "d'ici\\\"\"\nmsgstr \"Thé\"");
        assert!(translated(&po));
        // Exported again: the translations stay
        let po = write(&all, &parse(&po), "x");
        let before = rom.len();
        let (done, problems) = put(&mut rom, &t, &all, &parse(&po));
        assert_eq!((done, problems.len()), (2, 1));
        assert!(problems[0].contains("18 octets, 13 au plus"));
        for p in [0x100, 0x11C] { assert_eq!(word(&rom, p), 0x0800_0000 + before) }
        assert_eq!(word(&rom, 0x140), 0x0800_0200);
        assert_eq!(&rom[before..before + 30], b"Bonjour a tous,\nmes amis caf\xE9\0"); // no "à" in this game
        assert_eq!(&rom[0x215..0x219], b"Th\xE9\0");
        // Not sure: left out
        assert!(!translated("#, fuzzy\nmsgctxt \"1\"\nmsgid \"a\"\nmsgstr \"b\"\n"));
        assert_eq!(parse("msgctxt \"1\"\nmsgid \"a\"\nmsgstr \"b\"\nmsgctxt \"2\"\nmsgid \"c\"\nmsgstr \"d\"\n").len(), 2);
    }

    #[test]
    fn alphabets() {
        let mut rom = vec![0; 0x200];
        rom[0xAC..0xB0].copy_from_slice(b"BPRF");
        let t = Table::choose(&rom, None).unwrap();
        let bytes = [0xBB, 0xE0, 0xFD, 1, 0xFE, 0xD5, 0xFB, 0xFC, 1, 2, 0x1B, 0xB4];
        let s = t.decode(&bytes);
        assert_eq!(s, "Al{JOUEUR}\na{P}\n{FC0102}é’");
        assert_eq!(t.encode(&s).unwrap(), bytes);
        assert_eq!(t.encode("é'").unwrap(), [0x1B, 0xB4]);
        assert!(t.encode("漢").is_err() && t.encode("{").is_err() && t.encode("{XYZ}").is_err());
        assert_eq!(t.len(&[0xFC, 1, 0xFF, 0xBB, 0xFF]), Some(4)); // an argument is not the end
        let t = Table::choose(&rom, Some("41=B\n8142=th\n0A=\\n\n/FE\n")).unwrap();
        assert_eq!((t.decode(&[0x81, 0x42, 0x41, 0x0A, 0x43]), t.encode("thB\n").unwrap()), ("thB\n{43}".into(), vec![0x81, 0x42, 0x41, 0x0A]));
        assert!(Table::choose(&rom, Some("zz=B")).is_err());
    }
}
