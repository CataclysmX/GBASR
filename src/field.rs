//! Wider maps for games that keep the whole map in memory: the margins are drawn from it, since the game only
//! prepares the tiles of the original screen. The map is located by looking for what is on the screen in it.
use crate::{ppu::{color_blend, Regs, H}, Gba};

/// A game whose map can be read. In both cases a wrong guess is harmless: it does not match the screen.
#[derive(Clone, Copy, PartialEq)]
enum Kind {
    /// FireRed and LeafGreen, in any language.
    Kanto,
    /// Ruby, Sapphire and Emerald, in any language.
    Hoenn,
    /// The Minish Cap (Europe).
    Minish,
}

/// Where the map is in memory, and where the screen is on the map.
#[derive(Default)]
pub(crate) struct World {
    groups: Option<u32>, // gMapGroups, once it was looked for
    map: u32,    // width, height and address of the blocks
    header: u32, // address of the layout
    /// Map tile at the top left of the screen, and the tile of the background it was in.
    at: Option<((i32, i32), (i32, i32))>,
    wait: u32, // frames before the next search
    live: Vec<Person>,
    awake: Vec<(u32, [i32; 2])>, // characters that the game itself moves, and the block where each one started
}

pub(crate) const COLS: i32 = 76; // 32:9 is 71 tiles wide, plus one partial tile on each side
pub(crate) const ROWS: i32 = 22;
pub(crate) const LEFT: i32 = 23; // tiles stored on the left of the original screen

/// Tilemap entries of the backgrounds around the screen.
#[derive(Clone)]
pub(crate) struct Field { pub tiles: Vec<[u16; 3]>, pub scroll: (i32, i32), pub layers: u8, pub people: Vec<Person>,
    /// The same further away, for the 3D view: AROUND tiles, from AROUND_AT relative to the first tile of the screen.
    /// With whether one cannot walk there.
    pub around: Vec<([u16; 3], bool)>,
    /// Under the open sky, when the game tells it.
    pub open: Option<bool>,
    /// Pixel of the map at the top left of the screen.
    pub at: [i32; 2] }
pub(crate) const AROUND: (i32, i32) = (80, 48);
pub(crate) const AROUND_AT: (i32, i32) = (-25, -24);

/// A character outside of the original screen, that the game does not draw. Or one that it draws (`shown`), only
/// there to follow its movements through the edge of the screen.
#[derive(Clone)]
pub(crate) struct Person { pub id: u32, pub x: i32, pub y: i32, pub w: i32, pub h: i32, flip: bool, tiles: Vec<u8>, pub colors: [u16; 16], pub shown: bool }
impl Person {
    /// Index of the color at a point, 0 if transparent.
    pub(crate) fn index(&self, x: i32, y: i32) -> u8 {
        let x = if self.flip { self.w - 1 - x } else { x };
        let at = (y / 8 * (self.w / 8) + x / 8) * 32 + y % 8 * 4 + x % 8 / 2;
        self.tiles[at as usize] >> (x % 2 * 4) & 15
    }
    pub(crate) fn color(&self, index: u8) -> Option<u16> { (index != 0).then(|| self.colors[index as usize]) }
    pub(crate) fn pixels(&self) -> Vec<u8> { (0..self.w * self.h).map(|i| self.index(i % self.w, i / self.w)).collect() }
}

impl Field {
    /// Entry shown by background `bg` at a pixel of the original screen, or beyond it.
    pub(crate) fn entry(&self, bg: usize, x: i32, y: i32, hofs: i32, vofs: i32) -> Option<usize> {
        let from = |ofs: i32, base: i32| (ofs - base + 256).rem_euclid(512) - 256;
        let col = (x + from(hofs, self.scroll.0)).div_euclid(8) + LEFT;
        let row = (y + from(vofs, self.scroll.1)).div_euclid(8);
        if !self.covers(bg) || !(0..COLS).contains(&col) || !(0..ROWS).contains(&row) { return None }
        Some(self.cell(bg, col, row))
    }
    /// Entry of a stored cell, 0 beyond them.
    pub(crate) fn cell(&self, bg: usize, col: i32, row: i32) -> usize {
        if (0..COLS).contains(&col) && (0..ROWS).contains(&row) { self.tiles[(row * COLS + col) as usize][bg - 1] as usize } else { 0 }
    }
    pub(crate) fn covers(&self, bg: usize) -> bool { self.layers >> bg & 1 != 0 }
}

/// The map of a Pokémon game: blocks of 2x2 tiles on three layers.
struct Blocks { kind: Kind, w: u32, h: u32, map: u32, border: u32, size: (i32, i32), sets: [(u32, u32); 2], second: u32, near: Vec<Near> }

/// A map around the current one: its number, where it starts (in blocks of the current map) and its data in the ROM.
struct Near { group: u32, number: u32, from: [i32; 2], size: [i32; 2], blocks: u32, second: u32, events: u32 }

/// Characters of one release; names from the pokefirered, pokeemerald and pokeruby projects.
struct Cast {
    code: &'static [u8; 4],
    version: u8,
    objects: u32, // gObjectEvents
    sprites: u32, // gSprites
    save: u32,    // gSaveBlock1, or gSaveBlock1Ptr when it is in the internal memory
    templates: u32,
    flags: u32,
    vars: u32,
    unfaded: u32,                      // gPlttBufferUnfaded
    drawings: (u32, u32),              // gObjectEventGraphicsInfoPointers, and their number
    palettes: std::ops::Range<u32>,    // sObjectEventSpritePalettes is there
}
const CASTS: [Cast; 3] = [
    Cast { // FireRed (France)
        code: b"BPRF", version: 0, objects: 0x0203_6E38, sprites: 0x0202_063C, save: 0x0300_4F58, templates: 0x8E0, flags: 0xEE0, vars: 0x1000,
        unfaded: 0x0203_71F8, drawings: (0x0839_A1A0, 152), palettes: 0x0839_F000..0x083A_0000,
    },
    Cast { // Emerald (France)
        code: b"BPEF", version: 0, objects: 0x0203_7350, sprites: 0x0202_0630, save: 0x0300_5D8C, templates: 0xC70, flags: 0x1270, vars: 0x139C,
        unfaded: 0x0203_7714, drawings: (0x0850_A50C, 239), palettes: 0x0851_0A00..0x0851_0D00,
    },
    Cast { // Sapphire (France, 1.1)
        code: b"AXPF", version: 1, objects: 0x0300_48B0, sprites: 0x0202_0004, save: 0x0202_5734, templates: 0xC20, flags: 0x1220, vars: 0x1340,
        unfaded: 0x0202_EAC8, drawings: (0x0837_484C, 218), palettes: 0x0837_A300..0x0837_A600,
    },
];

/// One number for each character of the game: map group, map, and number in this map.
fn who(group: u32, map: u32, id: u32) -> u32 { group << 16 | map << 8 | id }

impl Gba {
    /// Plain memory read, without any effect on the console; 0 outside of RAM and ROM.
    pub(crate) fn peek<const N: usize>(&self, a: u32) -> u32 {
        let (m, i): (&[u8], u32) = match a >> 24 {
            2 => (&self.ewram, a & 0x3FFFF),
            3 => (&self.iwram, a & 0x7FFF),
            8 | 9 => (self.rom, a & 0x1FF_FFFF),
            _ => return 0,
        };
        let mut b = [0; 4];
        if let Some(s) = m.get(i as usize..i as usize + N) { b[..N].copy_from_slice(s) }
        u32::from_le_bytes(b)
    }
    fn kind(&self) -> Option<Kind> {
        match self.rom.get(0xAC..0xB0)? {
            b"BZMP" => Some(Kind::Minish),
            c => match &c[..3] { b"BPR" | b"BPG" => Some(Kind::Kanto), b"BPE" | b"AXV" | b"AXP" => Some(Kind::Hoenn), _ => None },
        }
    }

    fn blocks(&self, kind: Kind, map: u32, header: u32) -> Option<Blocks> {
        let [w, h, blocks] = [0, 4, 8].map(|o| self.peek::<4>(map + o));
        let layout = self.peek::<4>(header);
        // The copy in memory has a border of 7 blocks, 8 on the right
        if layout >> 24 != 8 || blocks >> 24 != 2 || w < 16 || h < 15 || w * h > 0x2800 { return None }
        let [lw, lh, border, rom_map, first, second] = std::array::from_fn(|i| self.peek::<4>(layout + 4 * i as u32));
        if lw + 15 != w || lh + 14 != h || [border, rom_map, first, second].iter().any(|p| p >> 24 != 8) { return None }
        let size = if kind == Kind::Kanto { (self.peek::<1>(layout + 24) as i32, self.peek::<1>(layout + 25) as i32) } else { (2, 2) };
        if size.0 == 0 || size.1 == 0 { return None }
        let attributes = if kind == Kind::Kanto { 20 } else { 16 };
        let sets = [first, second].map(|s| (self.peek::<4>(s + 12), self.peek::<4>(s + attributes)));
        Some(Blocks { kind, w, h, map: blocks, border, size, sets, second, near: Vec::new() })
    }
    /// Block of the map at a tile: its drawing (10 bits), then where one cannot walk (2 bits).
    fn block(&self, b: &Blocks, tx: i32, ty: i32) -> u32 {
        let (x, y) = (tx >> 1, ty >> 1);
        let inside = (0..b.w as i32).contains(&x) && (0..b.h as i32).contains(&y);
        let block = if inside { self.peek::<2>(b.map + 2 * (x as u32 + b.w * y as u32)) } else { 0x3FF };
        if block & 0x3FF != 0x3FF { return block }
        let primary = if b.kind == Kind::Kanto { 640 } else { 512 };
        // The game only copies 7 blocks of the maps around: the next ones are in the ROM
        b.near.iter().find_map(|n| {
            let [x, y] = [x - 7 - n.from[0], y - 7 - n.from[1]];
            if !(0..n.size[0]).contains(&x) || !(0..n.size[1]).contains(&y) { return None }
            let block = self.peek::<2>(n.blocks + 2 * (x + y * n.size[0]) as u32);
            // shortcut: drawings that the game has not loaded give the border; read them from the ROM if it shows too much
            (block & 0x3FF != 0x3FF && (block & 0x3FF < primary || n.second == b.second)).then_some(block)
        }).unwrap_or_else(|| self.peek::<2>(b.border + 2 * ((x - 7).rem_euclid(b.size.0) + (y - 7).rem_euclid(b.size.1) * b.size.0) as u32) | 0xC00)
    }
    /// Entries of backgrounds 1 (front), 2 and 3 (back) at a tile of the map.
    fn block_tile(&self, b: &Blocks, tx: i32, ty: i32) -> [u16; 3] {
        let id = self.block(b, tx, ty) & 0x3FF;
        let primary = if b.kind == Kind::Kanto { 640 } else { 512 };
        let ((tiles, attributes), id) = if id < primary { (b.sets[0], id) } else { (b.sets[1], id - primary) };
        let corner = ((ty & 1) * 2 + (tx & 1)) as u32;
        let half = |o: u32| self.peek::<2>(tiles.wrapping_add(16 * id + o + 2 * corner)) as u16;
        let (low, high) = (half(0), half(8));
        let layers = if b.kind == Kind::Kanto { self.peek::<4>(attributes.wrapping_add(4 * id)) >> 29 & 3 } else { self.peek::<2>(attributes.wrapping_add(2 * id)) >> 12 };
        match layers { 1 => [0, high, low], 2 => [high, 0, low], _ => [high, low, 0x3014] }
    }

    /// gMapGroups, the longest list of lists of maps in the ROM; 0 when there is none.
    fn find_groups(&self) -> u32 {
        let rom = |p: u32| p >> 25 == 4 && p & 3 == 0 && (p as usize & 0x1FF_FFFF) + 32 <= self.rom.len();
        let word = |p: u32| self.peek::<4>(p);
        let map = |h: u32| rom(h) && rom(word(h)) && rom(word(h + 4)) && (word(h + 12) == 0 || rom(word(h + 12)))
            && [0, 4].iter().all(|o| (1..1024).contains(&word(word(h) + o))) && rom(word(word(h) + 12));
        let (mut best, mut run) = ((3, 0), 0);
        for a in (0x0800_0000..0x0800_0000 + self.rom.len() as u32 / 4 * 4).step_by(4) {
            let list = word(a);
            run = if rom(list) && map(word(list)) { run + 1 } else { 0 };
            if run > best.0 { best = (run, a - (run - 1) * 4) }
        }
        best.1
    }
    /// The maps connected to this one, then those connected to them.
    fn near(&self, groups: u32, header: u32) -> Vec<Near> {
        let mut all: Vec<Near> = Vec::new();
        if groups == 0 { return all }
        let size = |header: u32| [0, 4].map(|o| self.peek::<4>(self.peek::<4>(header) + o) as i32);
        let mut turn = vec![(header, [0, 0])];
        for _ in 0..2 {
            for (header, at) in std::mem::take(&mut turn) {
                let links = self.peek::<4>(header + 12);
                if links >> 24 != 8 { continue }
                for link in (0..self.peek::<4>(links).min(8)).map(|i| self.peek::<4>(links + 4) + i * 12) {
                    let (group, number, shift) = (self.peek::<1>(link + 8), self.peek::<1>(link + 9), self.peek::<4>(link + 4) as i32);
                    let other = self.peek::<4>(self.peek::<4>(groups + group * 4) + number * 4);
                    let layout = self.peek::<4>(other);
                    if other >> 24 != 8 || layout >> 24 != 8 { continue }
                    let (this, that) = (size(header), size(other));
                    let step = match self.peek::<1>(link) { 1 => [shift, this[1]], 2 => [shift, -that[1]], 3 => [-that[0], shift], 4 => [this[0], shift], _ => continue };
                    let from = [at[0] + step[0], at[1] + step[1]];
                    // The way back leads to the current map
                    if from == [0, 0] || all.iter().any(|n| (n.group, n.number) == (group, number)) { continue }
                    all.push(Near { group, number, from, size: that, blocks: self.peek::<4>(layout + 12), second: self.peek::<4>(layout + 20), events: self.peek::<4>(other + 4) });
                    turn.push((other, from));
                }
            }
        }
        all
    }

    /// Finds the map in memory: nothing here depends on the language of the game.
    fn find_map(&self, kind: Kind) -> Option<(u32, u32)> {
        let maps: Vec<(u32, u32, u32)> = (0..0x7FF0).step_by(4).map(|o| 0x0300_0000 + o).filter_map(|a| {
            let [w, h, p] = [0, 4, 8].map(|o| self.peek::<4>(a + o));
            ((16..1024).contains(&w) && (15..1024).contains(&h) && p >> 24 == 2 && p & 1 == 0).then_some((a, w, h))
        }).collect();
        if maps.is_empty() { return None }
        (0..0x3FFF0).step_by(4).map(|o| 0x0200_0000 + o).filter(|&a| self.peek::<4>(a) >> 24 == 8).find_map(|a| {
            // The layout comes with the events, scripts and connections of the map
            if (1..4).any(|i| !matches!(self.peek::<4>(a + 4 * i) >> 24, 0 | 8)) { return None }
            maps.iter().find(|m| self.blocks(kind, m.0, a).is_some()).map(|m| (m.0, a))
        })
    }

    /// The map around the screen, if it is really what the game is showing.
    pub(crate) fn field(&mut self, regs: &Regs) -> Option<Field> {
        let kind = self.kind()?;
        if regs.io[0] & 7 != 0 || regs.io[0] & 0x80 != 0 { return None }
        let mut world = std::mem::take(&mut self.world);
        let field = self.locate(kind, &mut world, regs);
        self.world = world;
        field
    }
    fn locate(&self, kind: Kind, world: &mut World, regs: &Regs) -> Option<Field> {
        let mut blocks = None;
        if kind != Kind::Minish {
            blocks = self.blocks(kind, world.map, world.header);
            if blocks.is_none() {
                if world.wait > 0 { world.wait -= 1; return None }
                world.wait = 20;
                (world.map, world.header) = self.find_map(kind)?;
                (world.at, world.wait) = (None, 0);
                blocks = self.blocks(kind, world.map, world.header);
            }
        }
        if let Some(b) = &mut blocks { b.near = self.near(*world.groups.get_or_insert_with(|| self.find_groups()), world.header) }
        // Entries of the map at a tile; and tiles between two possible positions of the screen, size of the map
        let read = |x: i32, y: i32| match &blocks {
            Some(b) => self.block_tile(b, x, y),
            None => {
                let room = [0x0300_0C0E, 0x0300_0C10].map(|a| self.peek::<2>(a) as i32 / 8); // gRoomControls
                if !(0..room[0].min(128)).contains(&x) || !(0..room[1].min(128)).contains(&y) { return [0; 3] }
                [0x0200_2F00, 0x0201_9EE0, 0].map(|layer| self.peek::<2>(layer + 2 * (x + y * 128) as u32) as u16)
            }
        };
        let (step, size) = match &blocks { Some(b) => (2, (b.w as i32 * 2, b.h as i32 * 2)), None => (1, (128, 128)) };
        let layers: u8 = if kind == Kind::Minish { 0b0110 } else { 0b1110 };
        let layers = layers & (regs.io[0] >> 8) as u8;
        let main = if kind == Kind::Minish { 2 } else { 3 };
        if layers >> main & 1 == 0 { return None }
        let (hofs, vofs) = (regs.io[8 + main * 2] as i32 & 511, regs.io[9 + main * 2] as i32 & 511);
        let tile = ((hofs >> 3) & 31, (vofs >> 3) & 31);

        // Part of the screen that differs from the map with its top left tile at (x, y); animated doors and the like may
        let differs = |x: i32, y: i32, limit: u32| {
            let mut wrong = 0;
            for row in (1..20).step_by(3) {
                for col in (1..30).step_by(4) {
                    let e = read(x + col, y + row);
                    for bg in (1..4).filter(|bg| layers >> bg & 1 != 0) {
                        let base = (regs.io[4 + bg] as usize >> 8 & 31) * 0x800;
                        let at = base + (((tile.1 + row & 31) * 32 + (tile.0 + col & 31)) * 2) as usize;
                        wrong += (e[bg - 1] != u16::from_le_bytes([self.vram[at], self.vram[at + 1]])) as u32;
                    }
                    if wrong > limit { return wrong }
                }
            }
            wrong
        };
        let limit = layers.count_ones() * 56 / 8;
        let near = |v: i32| (v + 16 & 31) - 16;
        // The background scrolled by as much as the screen moved on the map
        let next = world.at.map(|((x, y), old)| (x + near(tile.0 - old.0), y + near(tile.1 - old.1)));
        let at = match next.filter(|&(x, y)| differs(x, y, limit) <= limit) {
            Some(at) => at,
            None => {
                world.at = None;
                if world.wait > 0 { world.wait -= 1; return None }
                world.wait = 6;
                let odd = |t: i32| if step == 2 { t & 1 } else { 0 };
                let mut best = (limit + 1, (0, 0));
                let mut second = limit + 1;
                for y in (odd(tile.1) - 14..size.1).step_by(step) {
                    for x in (odd(tile.0) - 14..size.0).step_by(step) {
                        let wrong = differs(x, y, limit);
                        if wrong < best.0 { (second, best) = (best.0, (wrong, (x, y))) } else { second = second.min(wrong) }
                    }
                }
                // Two places alike (the sea): it cannot be known yet
                if best.0 > limit || second < best.0 + limit / 3 { return None }
                world.wait = 0;
                best.1
            }
        };
        world.at = Some((at, tile));
        let mut tiles = Vec::with_capacity((COLS * ROWS) as usize);
        for row in 0..ROWS { for col in 0..COLS { tiles.push(read(at.0 + col - LEFT, at.1 + row)) } }
        let origin = (at.0 * 8 + (hofs & 7), at.1 * 8 + (vofs & 7));
        let people = self.cast().map_or(Vec::new(), |c| self.people(c, world, blocks.as_ref().map_or(&[], |b| &b.near), origin));
        // Kind of map: town, city, route or sea route
        let open = (kind != Kind::Minish).then(|| matches!(self.peek::<1>(world.header + 23), 1 | 2 | 3 | 6));
        let mut around = Vec::new();
        if self.deep { for row in 0..AROUND.1 { for col in 0..AROUND.0 { 
            let (x, y) = (at.0 + col + AROUND_AT.0, at.1 + row + AROUND_AT.1);
            around.push((read(x, y), match &blocks {
                Some(b) => self.block(b, x, y) >> 10 & 3 != 0,
                // gMapBottom.collisionData: one bit for each quarter of a block, then special shapes, then where one walks in another way
                None => (0..128).contains(&x) && (0..128).contains(&y) && match self.peek::<1>(0x0202_7EB4 + (x / 2 + y / 2 * 64) as u32) {
                    v @ 0..=15 => v >> (3 - (x & 1) - (y & 1) * 2) & 1 != 0,
                    v => v < 0x40,
                },
            }));
        } } }
        Some(Field { tiles, scroll: (hofs & !7, vofs & !7), layers, people, around, open, at: [origin.0, origin.1] })
    }

    fn cast(&self) -> Option<&'static Cast> {
        CASTS.iter().find(|c| self.rom.get(0xAC..0xB0) == Some(c.code) && self.rom.get(0xBC) == Some(&c.version))
    }

    /// Characters that the game moves but hides, because they are outside of the original screen. To call when the
    /// vertical blank starts, while the memory matches the next picture.
    pub(crate) fn sample_people(&mut self) {
        let Some(cast) = self.cast() else { return };
        let signed = |a: u32| self.peek::<2>(a) as i16 as i32;
        let active = |i: &u32| self.peek::<1>(cast.objects + i * 0x24) & 1 != 0;
        let sprite = |i: u32| cast.sprites + self.peek::<1>(cast.objects + i * 0x24 + 4).min(63) * 0x44;
        // Position without the offset of the camera
        let place = |s: u32| [0, 1].map(|k| signed(s + 0x20 + 2 * k) + signed(s + 0x24 + 2 * k) + self.peek::<1>(s + 0x28 + k) as i8 as i32);
        let (mut live, mut awake) = (Vec::new(), Vec::new());
        // Any character on the screen tells the offset: first the player, who may be hidden by a door or a scene
        let player = (0..16).filter(active).find(|i| self.peek::<1>(cast.objects + i * 0x24 + 8) == 255);
        for object in (0..16).filter(active).filter(|i| Some(*i) != player).map(|i| cast.objects + i * 0x24) {
            awake.push((who(self.peek::<1>(object + 10), self.peek::<1>(object + 9), self.peek::<1>(object + 8)), [12, 14].map(|k| signed(object + k))));
        }
        let guide = player.into_iter().chain((0..16).filter(active)).map(sprite).find(|s| self.peek::<1>(s + 0x3E) & 4 == 0);
        if let Some(guide) = guide {
            let [x, y] = place(guide);
            let camera = [(self.peek::<2>(guide + 2) & 511) as i32 - x, (self.peek::<2>(guide) & 255) as i32 - y];
            // Known modulo `size`, but the game only wakes up those who are around the screen
            let around = |v: i32, size: i32, last: i32| { let v = v.rem_euclid(size); if v > last { v - size } else { v } };
            for i in (0..16).filter(active).filter(|i| Some(*i) != player) {
                let object = cast.objects + i * 0x24;
                let s = sprite(i);
                let hidden_by_story = self.peek::<4>(object) >> 13 & 1 != 0;
                if hidden_by_story { continue }
                let shown = self.peek::<1>(s + 0x3E) & 4 == 0;
                let [a0, a1, a2] = [0, 2, 4].map(|k| self.peek::<2>(s + k));
                let (w, h) = match (a0 >> 14, a1 >> 14) { (0, 1) => (16, 16), (0, 2) => (32, 32), (2, 2) => (16, 32), _ => continue };
                let [x, y] = place(s);
                let from = 0x10000 + (a2 as usize & 0x3FF) * 32;
                let Some(tiles) = self.vram.get(from..from + (w * h / 2) as usize) else { continue };
                let slot = 0x200 + (a2 as usize >> 12) * 32;
                live.push(Person {
                    id: who(self.peek::<1>(object + 10), self.peek::<1>(object + 9), self.peek::<1>(object + 8)), x: around(x + camera[0], 512, 400), y: around(y + camera[1], 256, 216), w, h, flip: a1 & 0x1000 != 0, shown,
                    tiles: tiles.to_vec(), colors: std::array::from_fn(|c| u16::from_le_bytes([self.pal[slot + c * 2], self.pal[slot + c * 2 + 1]])),
                });
            }
        }
        (self.world.live, self.world.awake) = (live, awake);
    }

    /// Everyone to draw in the margins. `origin`: pixel of the map at the top left of the screen.
    fn people(&self, cast: &Cast, world: &World, near: &[Near], origin: (i32, i32)) -> Vec<Person> {
        let mut all = world.live.clone();
        let save = if cast.save >> 24 == 3 { self.peek::<4>(cast.save) } else { cast.save };
        let events = self.peek::<4>(world.header + 4);
        if save >> 24 != 2 || events >> 24 != 8 { return all }
        // Fades and weather change all colors: do the same as they did to the backgrounds
        let now: Vec<u16> = self.pal[..0x1A0].chunks(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        let plain: Vec<u16> = (0..0xD0).map(|i| self.peek::<2>(cast.unfaded + 2 * i) as u16).collect();
        let blend = color_blend(&plain, &now);
        let signed = |a: u32| self.peek::<2>(a) as i16 as i32;
        // The game wakes up, at each step, those who are in these blocks: 2 around the screen, more below
        let [left, top] = [0, 2].map(|k| signed(save + k));
        let full = world.awake.len() >= 15;
        // This map, whose characters are in the save, then its neighbors: where their characters are, how many, and from which block
        let here = (self.peek::<1>(save + 4), self.peek::<1>(save + 5));
        let mut maps = vec![(here, save + cast.templates, self.peek::<1>(events), [0, 0])];
        maps.extend(near.iter().filter(|n| n.events >> 24 == 8).map(|n| ((n.group, n.number), self.peek::<4>(n.events + 4), self.peek::<1>(n.events), n.from)));
        // Those that the game has not woken up stand where the map says
        for (map, t, from) in maps.into_iter().flat_map(|(map, list, n, from)| (0..n.min(64)).map(move |i| (map, list + i * 24, from))) {
            let [id, mut drawing, copy] = [0, 1, 2].map(|k| self.peek::<1>(t + k));
            if drawing >= 240 { drawing = self.peek::<2>(save + cast.vars + 0x20 + (drawing - 240) * 2) } // chosen by the story
            let flag = self.peek::<2>(t + 20);
            let gone = flag != 0 && self.peek::<1>(save + cast.flags + flag / 8) >> (flag % 8) & 1 != 0;
            let id = who(map.0, map.1, id);
            let block = [0, 1].map(|k| signed(t + 4 + 2 * k as u32) + from[k] + 7); // the map has a border of 7 blocks
            if copy != 0 || gone || drawing >= cast.drawings.1 || self.peek::<1>(t + 9) == 0x4C || world.awake.iter().any(|a| a.0 == id || a.1 == block) { continue }
            // There the game decides: this one was removed. Unless it had no room left
            if map == here && !full && (left - 2..=left + 17).contains(&block[0]) && (top..=top + 16).contains(&block[1]) { continue }
            let info = self.peek::<4>(cast.drawings.0 + drawing * 4);
            let (w, h) = (self.peek::<2>(info + 8) as i32, self.peek::<2>(info + 10) as i32);
            if !matches!((w, h), (16, 16) | (16, 32) | (32, 32)) { continue }
            let (x, y) = (block[0] * 16 + 8 - w / 2 - origin.0, block[1] * 16 + 16 - h - origin.1);
            if !(-200..440).contains(&x) || !(-h..H as i32).contains(&y) { continue }
            let look = match self.peek::<1>(t + 9) { 3 | 7 | 15 | 16 => 1, 5 | 9 | 14 => 2, 6 | 10 => 3, _ => 0 }; // south, north, west, east
            let images = self.peek::<4>(info + 28);
            let size = (w * h / 2) as u32;
            // Objects only have one picture
            let turned = if look > 0 && h == 32 && self.peek::<2>(images + look.min(2) * 8 + 4) == size { look } else { 0 };
            let from = (self.peek::<4>(images + turned.min(2) * 8) & 0x1FF_FFFF) as usize;
            let Some(tiles) = self.rom.get(from..from + size as usize) else { continue };
            let tag = self.peek::<2>(info + 2);
            let Some(palette) = cast.palettes.clone().step_by(4).find(|p| self.peek::<4>(p + 4) == tag && self.peek::<4>(*p) >> 24 == 8) else { continue };
            let palette = self.peek::<4>(palette);
            all.push(Person {
                id, x, y, w, h, flip: turned == 3, shown: false, tiles: tiles.to_vec(),
                colors: std::array::from_fn(|c| blend(self.peek::<2>(palette + 2 * c as u32) as u16)),
            });
        }
        all.retain(|p| p.x > -200 && p.x < 440 && p.y > -p.h && p.y < H as i32);
        all.sort_by_key(|p| -(p.y + p.h)); // the closest first
        all
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A made-up Ruby: a map of 30x25 blocks, shown from block (9, 8) of the copy in memory.
    #[test]
    fn characters_that_the_game_puts_to_sleep_stay_in_the_margins() {
        let cast = &CASTS[0];
        let mut rom = vec![0u8; 0x84_0000];
        let mut put = |a: u32, v: &[u32]| for (i, v) in v.iter().enumerate() { rom[(a as usize & 0x1FF_FFFF) + i * 4..][..4].copy_from_slice(&v.to_le_bytes()) };
        let (events, layout, info, images, palette, links, group, other) = (0x0800_1000, 0x0800_1100, 0x0800_1200, 0x0800_1300, 0x0800_1400, 0x0800_1500, 0x0800_1600, 0x0800_1700);
        put(layout, &[24, 20]);
        put(cast.drawings.0, &[info]);
        put(info, &[0x1100_0000, 0, 16 | 32 << 16]);
        put(info + 28, &[images]);
        put(images, &[0x0800_2000, 256]);
        put(cast.palettes.start, &[palette, 0x1100]);
        // A map to the north with one character, 2 blocks above its south edge
        put(links, &[1, links + 8, 2, 0, 3 | 1 << 8]);
        const GROUPS: u32 = 0x0800_1800;
        put(GROUPS + 12, &[group]);
        put(group, &[0, other]);
        put(other, &[layout, other + 32]);
        put(other + 32, &[1, other + 40]);
        put(other + 40, &[1, 5 | 18 << 16]);
        put(events, &[4]);
        let (tiles, blocks) = (0x0800_3000, 0x0800_8000);
        put(layout + 12, &[blocks]);
        put(layout + 0x40, &[1]); // the border is block 1
        put(blocks + (24 * 12 + 2) * 2, &[2 | 641 << 16]);
        for (block, tile) in [(1, 9), (2, 5), (769, 7)] { put(tiles + block * 16, &[tile]) }
        let mut g = Gba::new(Box::leak(rom.into_boxed_slice()), &[]);
        let (save, header) = (0x0201_0000, 0x0200_0100);
        g.wr32(cast.save, save);
        g.wr32(save, 5 | 2 << 16); // place of the screen on the map
        g.wr32(save + 4, 3);
        for (i, v) in [layout, events, 0, links].into_iter().enumerate() { g.wr32(header + i as u32 * 4, v) }
        // 3 blocks on the left of the screen, where the game no longer goes; 2 blocks, where it does; one that is awake elsewhere
        for (i, x) in [-5i32, -4, 16].into_iter().enumerate() {
            let t = save + cast.templates + i as u32 * 24;
            g.wr32(t, i as u32 + 1);
            g.wr32(t + 4, x as u32 & 0xFFFF | 3 << 16);
        }
        let mut world = World { header, awake: vec![(who(3, 0, 3), [0, 0])], ..World::default() };
        let ids = |g: &Gba, w: &World| { let mut v: Vec<u32> = g.people(cast, w, &g.near(GROUPS, header), (5 * 16, 4 * 16)).iter().map(|p| p.id).collect(); v.sort(); v };
        assert_eq!(ids(&g, &world), [who(3, 0, 1), who(3, 1, 1)]);
        // Beyond the 7 blocks that the game copies, the map to the north; its own drawings only if they are loaded
        let mut b = Blocks { kind: Kind::Kanto, w: 39, h: 34, map: 0x0202_0000, border: layout + 0x40, size: (1, 1), sets: [(tiles, tiles + 0x3800), (tiles + 0x3000, tiles + 0x3800)], second: 1, near: g.near(GROUPS, header) };
        let at = |b: &Blocks, x: i32, y: i32| g.block_tile(b, (x + 7) * 2, (y + 7) * 2)[1];
        assert_eq!([at(&b, 2, -8), at(&b, 3, -8), at(&b, 2, -21)], [5, 9, 9]);
        b.near[0].second = 1;
        assert_eq!(at(&b, 3, -8), 7);
        // Same number, but in another map: it hides nobody
        world.awake = vec![(who(3, 1, 3), [0, 0])];
        assert!(ids(&g, &world).contains(&who(3, 0, 3)));
    }

    #[test]
    fn hoenn_map_is_found_and_extends_the_screen() {
        let mut rom = vec![0u8; 0x10000];
        rom[0xAC..0xB0].copy_from_slice(b"AXVF");
        let put = |m: &mut [u8], a: usize, v: u32| m[a..a + 4].copy_from_slice(&v.to_le_bytes());
        // layout, tilesets (blocks then attributes), blocks, attributes
        for (i, v) in [30, 25, 0x0800_2000, 0x0800_2100, 0x0800_1100, 0x0800_1200].into_iter().enumerate() { put(&mut rom, 0x1000 + i * 4, v) }
        for (s, tiles, attributes) in [(0x1100, 0x0800_4000, 0x0800_3000), (0x1200, 0x0800_8000, 0x0800_3800)] { put(&mut rom, s + 12, tiles); put(&mut rom, s + 16, attributes) }
        for id in 0..1024usize {
            let (at, attr) = if id < 512 { (0x4000 + id * 16, 0x3000 + id * 2) } else { (0x8000 + (id - 512) * 16, 0x3800 + (id - 512) * 2) };
            for k in 0..8 { let v = (id * 8 + k) as u16 & 0xFFF | 0x1000; rom[at + k * 2..at + k * 2 + 2].copy_from_slice(&v.to_le_bytes()) }
            rom[attr + 1] = ((id % 3) << 4) as u8;
        }
        let mut g = Gba::new(Box::leak(rom.into_boxed_slice()), &[]);
        put(&mut g.iwram, 0x4870, 45);
        put(&mut g.iwram, 0x4874, 39);
        put(&mut g.iwram, 0x4878, 0x0202_9000);
        put(&mut g.ewram, 0x1E828, 0x0800_1000);
        for i in 0..45 * 39 { let id = ((i as u64 * 2654435761 % 4294967291) >> 9) as u16 % 1000; g.ewram[0x29000 + i * 2..][..2].copy_from_slice(&id.to_le_bytes()) }
        let blocks = g.blocks(Kind::Hoenn, 0x0300_4870, 0x0201_E828).unwrap();
        for ty in 0..32 { for tx in 0..32 {
            let e = g.block_tile(&blocks, 18 + tx, 16 + ty);
            for bg in 1..4 { let a = (28 + bg) * 0x800 + (ty * 32 + tx) as usize * 2; g.vram[a..a + 2].copy_from_slice(&e[bg - 1].to_le_bytes()) }
        } }
        let mut regs = Regs { io: [0; 0x2C], affine: [[0; 2]; 2] };
        regs.io[0] = 0xF00;
        for bg in 1..4 { regs.io[4 + bg] = ((28 + bg) << 8) as u16 }
        let field = g.field(&regs).expect("map found");
        for (x, y) in [(-40i32, 8), (300, 100)] {
            let want = g.block_tile(&blocks, 18 + x.div_euclid(8), 16 + y / 8);
            for bg in 1..4 { assert_eq!(field.entry(bg, x, y, 0, 0), Some(want[bg - 1] as usize)) }
        }
    }
}
