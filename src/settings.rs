//! Player settings and the panel that edits them, drawn over the paused game.
use font8x8::{UnicodeFonts, BASIC_FONTS, LATIN_FONTS};
use sdl2::{controller::Button, keyboard::Scancode};
use crate::{cart::{Clock, CLOCKS}, patches::{self, Patch}, screen::FILTERS};
use std::{collections::BTreeMap, fs, path::{Path, PathBuf}, process::{Child, Command, Stdio}};

/// Name in the settings file and in `--keys`, label in the panel. The first ten follow the KEYINPUT bits.
pub const KEYS: [(&str, &str); 11] = [
    ("A", "A"), ("B", "B"), ("SELECT", "Select"), ("START", "Start"), ("RIGHT", "Droite"), ("LEFT", "Gauche"),
    ("UP", "Haut"), ("DOWN", "Bas"), ("R", "R"), ("L", "L"), ("FAST", "Accéléré"),
];
/// Screen shapes: name in the settings file, label, width in pixels (0 = shape of the window).
pub const SCREENS: [(&str, &str, usize); 6] = [
    ("GBA", "GBA (3:2)", 240), ("16:9", "16:9", 284), ("21:9", "21:9", 382), ("31:9", "31:9", 550), ("32:9", "32:9", 568),
    ("WINDOW", "Fenêtre", 0),
];
const VOLUME: usize = 0;
const SCREEN: usize = 1;
const FULL: usize = 2;
const SMOOTH: usize = 3;
const INFO: usize = 4;
const COLORS: usize = 5;
const FILTER: usize = 6;
const CLOCK: usize = 7;
const HOUR: usize = 8;
const MINUTE: usize = 9;
const RENDER: usize = 10;
const SAVES: usize = 11;
const TRAIL: usize = 12;
const CLOUDS: usize = 13;
const MOUSE: usize = 14;
const HOST: usize = 15;
const JOIN: usize = 16;
const BEGIN: usize = 17;
const RESTORE: usize = 18;
const SEEN: usize = 19;
const NAME: usize = 20;
const FIRST_KEY: usize = 21;
const FIRST_PATCH: usize = 100; // after the keys
const KEY_ITEMS: [usize; KEYS.len()] = {
    let (mut all, mut i) = ([FIRST_KEY; KEYS.len()], 0);
    while i < all.len() { all[i] += i; i += 1 }
    all
};
/// Tabs of the panel, and the settings in each of them.
const TABS: [(&str, &[usize]); 6] = [
    ("Image", &[SCREEN, FULL, COLORS, FILTER, TRAIL, RENDER, CLOUDS]), ("FPS", &[SMOOTH, INFO]),
    ("Jeu", &[VOLUME, CLOCK, HOUR, MINUTE, SAVES, RESTORE, MOUSE]), ("Link", &[HOST, JOIN, BEGIN, SEEN, NAME]),
    ("Patch", &[]), // `PATCHES`: those of the game
    ("Touches", &KEY_ITEMS),
];
const PATCHES: usize = 4;
/// Smoothing: label, and frames of delay to see movements coming.
pub const SMOOTHS: [(&str, usize); 4] = [("non", 0), ("Fluidité", 1), ("Fluidité+", 3), ("Fluidité++", 4)];
/// The level that also generates frames for games that draw the whole screen again.
pub const FRAMEGEN: usize = 3;

/// Who the player wants to play with.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Online { Off, Host, Join }

pub struct Settings {
    pub online: Online,
    /// Of the last host.
    pub address: String,
    /// Where players meet, see `lobby.rs`. Nothing: only direct connections.
    pub server: String,
    pub known: crate::lobby::Known,
    /// What the file has of it.
    kept: String,
    /// Shown on the page of the server, under this name.
    pub seen: bool,
    pub name: String,
    /// How the connection goes; one line or two.
    pub online_text: String,
    /// The game can wait for the others (Pokémon): each player starts and stops when they want.
    pub can_wait: bool,
    /// The host begins, for the other games.
    pub begin: bool,
    /// Begin by itself with so many players.
    pub players: usize,
    pub volume: i32,
    pub screen: usize,
    pub full: bool,
    pub smooth: usize,
    pub info: bool,
    pub gba_colors: bool,
    pub filter: usize,
    /// The old picture fades slowly, as on the original screen.
    pub trail: bool,
    /// Drawing by the graphics card.
    pub vulkan: bool,
    /// The 3D view; only with `vulkan`.
    pub deep: bool,
    /// Shadows of clouds, in the 3D view.
    pub clouds: bool,
    /// Patches of this game.
    pub patches: Vec<Patch>,
    game: String,
    /// For each game, the names of the patches that are on, between `|`.
    chosen: BTreeMap<String, String>,
    /// Clicks in the menus of the game.
    pub mouse: bool,
    /// Folder of the saves; empty: next to the executable.
    pub saves: String,
    /// Dated copies of the save, the newest first; the one that is shown (0: none), and the one to go back to.
    pub copies: Vec<String>,
    pub copy: usize,
    pub restore: Option<String>,
    /// Why it did not work.
    pub copy_text: String,
    pub clock: Clock,
    /// Whether the game has a clock at all.
    pub has_clock: bool,
    pub keys: [Scancode; KEYS.len()],
    pub pad: [Button; KEYS.len()],
    path: Option<PathBuf>,
}

impl Default for Settings {
    fn default() -> Settings {
        use Button as P;
        use Scancode::*;
        Settings {
            online: Online::Off, address: String::new(), server: crate::lobby::SERVER.into(), known: Default::default(), kept: String::new(), seen: false, name: String::new(), online_text: String::new(), can_wait: false, begin: false, players: 0,
            volume: 25, screen: 0, full: false, smooth: 0, info: false, gba_colors: false, filter: 0, trail: false, vulkan: false, deep: false, clouds: true, patches: Vec::new(), game: String::new(), chosen: BTreeMap::new(), mouse: false, saves: String::new(), clock: Clock::default(), has_clock: true,
            keys: [X, Z, Backspace, Return, Right, Left, Up, Down, S, A, Tab],
            pad: [P::A, P::B, P::Back, P::Start, P::DPadRight, P::DPadLeft, P::DPadUp, P::DPadDown, P::RightShoulder, P::LeftShoulder, P::Y],
            copies: Vec::new(), copy: 0, restore: None, copy_text: String::new(), path: None,
        }
    }
}

impl Settings {
    pub fn load() -> Settings {
        let mut s = Settings::default();
        match sdl2::filesystem::pref_path("", "gbasr") {
            Ok(dir) => {
                let path = PathBuf::from(dir).join("settings.txt");
                match fs::read_to_string(&path) {
                    Ok(text) => s.parse(&text),
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                    Err(e) => eprintln!("cannot read {}: {e}", path.display()),
                }
                s.path = Some(path);
            }
            Err(e) => eprintln!("no settings directory: {e}"),
        }
        s
    }
    fn parse(&mut self, text: &str) {
        for (name, val) in text.lines().filter_map(|l| l.split_once('=')) {
            match name {
                "VOLUME" => if let Ok(v) = val.parse::<i32>() { self.volume = v.clamp(0, 100) },
                "SCREEN" => if let Some(i) = SCREENS.iter().position(|s| s.0 == val) { self.screen = i },
                "FULLSCREEN" => self.full = val == "1",
                "SMOOTH" => if let Ok(v) = val.parse::<usize>() { self.smooth = v.min(SMOOTHS.len() - 1) },
                "INFO" => self.info = val == "1",
                "CLOCK" => if let Some(i) = CLOCKS.iter().position(|c| c.0 == val) { self.clock.mode = i },
                "CLOCK_OFFSET" => if let Ok(v) = val.parse::<i64>() { self.clock.offset = v.rem_euclid(24 * 60) },
                "ADDRESS" => self.address = val.to_string(),
                "SERVER" => self.server = val.to_string(),
                "SERVER_KEY" => { self.kept = val.to_string(); *self.known.lock().unwrap() = self.kept.clone() }
                "SEEN" => self.seen = val == "1",
                "NAME" => self.name = val.chars().take(16).collect(),
                "SAVES" => self.saves = val.to_string(),
                "CLOUDS" => self.clouds = val == "1",
                "MOUSE" => self.mouse = val == "1",
                "TRAIL" => self.trail = val == "1",
                "GBA_COLORS" => self.gba_colors = val == "1",
                "RENDER" => (self.vulkan, self.deep) = (val != "SDL2", val == "3D"),
                "FILTER" => if let Some(i) = FILTERS.iter().position(|f| f.0 == val) { self.filter = i },
                _ if name.starts_with("PATCHES_") => { self.chosen.insert(name[8..].into(), val.into()); }
                _ => {
                    let (list, name) = match name.strip_prefix("PAD_") { Some(n) => (true, n), None => (false, name) };
                    let Some(i) = KEYS.iter().position(|k| k.0 == name) else { continue };
                    if list {
                        if let Some(b) = Button::from_string(val) { self.pad[i] = b }
                    } else if let Some(k) = Scancode::from_name(val) { self.keys[i] = k }
                }
            }
        }
    }
    fn render(&self) -> usize { self.vulkan as usize + (self.vulkan && self.deep) as usize }
    fn text(&self) -> String {
        let patches: String = self.chosen.iter().map(|(game, names)| format!("PATCHES_{game}={names}\n")).collect();
        let keys: String = KEYS.iter().zip(&self.keys).map(|(k, s)| format!("{}={}\n", k.0, s.name())).collect();
        let pad: String = KEYS.iter().zip(&self.pad).map(|(k, b)| format!("PAD_{}={}\n", k.0, b.string())).collect();
        format!("VOLUME={}\nSCREEN={}\nFULLSCREEN={}\nSMOOTH={}\nINFO={}\nGBA_COLORS={}\nFILTER={}\nRENDER={}\nCLOCK={}\nCLOCK_OFFSET={}\nADDRESS={}\nSERVER={}\nSERVER_KEY={}\nSEEN={}\nNAME={}\nSAVES={}\nTRAIL={}\nCLOUDS={}\nMOUSE={}\n{keys}{pad}{patches}",
            self.volume, SCREENS[self.screen].0, self.full as u8, self.smooth, self.info as u8, self.gba_colors as u8, FILTERS[self.filter].0, ["SDL2", "VULKAN", "3D"][self.render()], CLOCKS[self.clock.mode].0, self.clock.offset, self.address, self.server, self.known.lock().unwrap(), self.seen as u8, self.name, self.saves, self.trail as u8, self.clouds as u8, self.mouse as u8)
    }
    /// Clouds need to know what is on the screen: not for pictures that are made between two others.
    pub fn clouds_can(&self) -> bool { self.deep || self.smooth != 0 && self.smooth != FRAMEGEN }
    pub fn set_patches(&mut self, game: String, all: Vec<Patch>) {
        let on: Vec<&str> = self.chosen.get(&game).map_or(Vec::new(), |c| c.split('|').collect());
        self.patches = all.into_iter().map(|mut p| { p.on = !p.broken && on.contains(&p.name.as_str()); p }).collect();
        self.game = game;
    }
    fn turn_patch(&mut self, i: usize) {
        let p = &mut self.patches[i];
        if p.broken { return }
        p.on = !p.on;
        let names: Vec<&str> = self.patches.iter().filter(|p| p.on).map(|p| p.name.as_str()).collect();
        self.chosen.insert(self.game.clone(), names.join("|"));
    }
    /// Writes the key of the server the first time that it is seen.
    pub fn keep_key(&mut self) {
        let now = self.known.lock().unwrap().clone();
        if now != self.kept { self.kept = now; self.save() }
    }
    pub fn save(&self) {
        let Some(p) = &self.path else { return };
        if let Err(e) = fs::write(p, self.text()) { eprintln!("cannot write {}: {e}", p.display()) }
    }
}

#[derive(PartialEq, Debug)]
pub enum Action { Stay, Close, Quit }

/// What the player just pressed.
#[derive(Clone, Copy, PartialEq)]
pub enum Press { Key(Scancode), Pad(Button) }

#[derive(Default)]
/// Row 0 is the tab bar; the last row leaves the game.
pub struct Panel { tab: usize, row: usize, waiting: bool,
    /// The address of the host is being typed, or on its row the name of the player.
    pub typing: bool,
    /// The last address is still there: typing replaces it.
    kept: bool, picker: Option<Child> }

/// Opens the folder chooser of the desktop, in a program of its own: the window keeps answering meanwhile.
fn pick_folder() -> Option<Child> {
    let run = |c: &mut Command| c.stdin(Stdio::null()).stdout(Stdio::piped()).spawn().ok();
    let title = "Dossier des sauvegardes";
    if cfg!(windows) {
        let script = format!("[Console]::OutputEncoding = [Text.Encoding]::UTF8; Add-Type -AssemblyName System.Windows.Forms; $d = New-Object Windows.Forms.FolderBrowserDialog; $d.Description = '{title}'; if ($d.ShowDialog() -eq 'OK') {{ $d.SelectedPath }}");
        return run(Command::new("powershell").args(["-NoProfile", "-STA", "-Command", &script]));
    }
    run(Command::new("kdialog").args(["--title", title, "--getexistingdirectory"]))
        .or_else(|| run(Command::new("zenity").args(["--file-selection", "--directory", "--title", title])))
}

/// A control already in use is swapped, so that no button is left without one.
fn assign<T: PartialEq + Copy>(list: &mut [T], i: usize, new: T) {
    if let Some(other) = list.iter().position(|x| *x == new) { list[other] = list[i] }
    list[i] = new;
}

impl Panel {
    /// The settings of the current tab.
    fn items(&self, s: &Settings) -> Vec<usize> {
        if self.tab != PATCHES { return TABS[self.tab].1.to_vec() }
        // shortcut: what the panel can hold; make it scroll if a file has more
        (0..s.patches.len().min(11)).map(|i| FIRST_PATCH + i).collect()
    }
    /// The setting on the current row.
    fn item(&self, s: &Settings) -> Option<usize> { self.items(s).get(self.row.checked_sub(1)?).copied() }

    /// Text from the keyboard or the clipboard, for the address or the name.
    pub fn typed(&mut self, text: &str, s: &mut Settings) {
        let name = self.item(s) == Some(NAME);
        let (to, others, most) = if name { (&mut s.name, " -_.", 16) } else { (&mut s.address, ".:-_[]", 60) };
        if std::mem::take(&mut self.kept) { to.clear() }
        for c in text.chars().filter(|c| c.is_ascii_alphanumeric() || others.contains(*c)) { if to.len() < most { to.push(c) } }
    }

    /// Takes the folder that the player chose, once the chooser is closed.
    pub fn picked(&mut self, s: &mut Settings) {
        if !self.picker.as_mut().is_some_and(|c| !matches!(c.try_wait(), Ok(None))) { return }
        let Some(Ok(out)) = self.picker.take().map(|c| c.wait_with_output()) else { return };
        let folder = String::from_utf8_lossy(&out.stdout).trim_end_matches('\n').to_string();
        if out.status.success() && !folder.contains('\n') && Path::new(&folder).is_dir() { s.saves = folder; s.save() }
    }

    pub fn press(&mut self, p: Press, s: &mut Settings) -> Action {
        let item = self.item(s);
        if self.waiting {
            self.waiting = false;
            let key = item.expect("only keys wait") - FIRST_KEY;
            match p {
                Press::Key(Scancode::Escape) | Press::Pad(Button::Guide) => return Action::Stay,
                Press::Key(k) => assign(&mut s.keys, key, k),
                Press::Pad(b) => assign(&mut s.pad, key, b),
            }
            s.save();
            return Action::Stay;
        }
        if self.typing {
            match p {
                Press::Key(Scancode::Backspace) => { self.kept = false; if self.item(s) == Some(NAME) { s.name.pop() } else { s.address.pop() }; }
                Press::Key(Scancode::Return | Scancode::KpEnter) | Press::Pad(Button::A) => {
                    self.typing = false;
                    if self.item(s) == Some(NAME) { s.name = s.name.trim().into(); s.save() }
                    else if !s.address.is_empty() { s.online = Online::Join; s.save() }
                }
                Press::Key(Scancode::Escape) | Press::Pad(_) => self.typing = false,
                _ => {}
            }
            return Action::Stay;
        }
        // The panel always answers to the same controls, whatever the game uses
        let k = match p {
            Press::Key(k) => k,
            Press::Pad(Button::DPadUp) => Scancode::Up,
            Press::Pad(Button::DPadDown) => Scancode::Down,
            Press::Pad(Button::DPadLeft) => Scancode::Left,
            Press::Pad(Button::DPadRight) => Scancode::Right,
            Press::Pad(Button::LeftShoulder) => Scancode::PageUp,
            Press::Pad(Button::RightShoulder) => Scancode::PageDown,
            Press::Pad(Button::A) => Scancode::Return,
            Press::Pad(Button::B | Button::Guide) => Scancode::Escape,
            Press::Pad(_) => return Action::Stay,
        };
        let quit = self.items(s).len() + 1;
        let next = |i: usize, n: usize, left: bool| (i + if left { n - 1 } else { 1 }) % n;
        let left = matches!(k, Scancode::Left | Scancode::PageUp);
        match k {
            Scancode::Escape => return Action::Close,
            Scancode::Up => self.row = next(self.row, quit + 1, true),
            Scancode::Down => self.row = next(self.row, quit + 1, false),
            Scancode::PageUp | Scancode::PageDown | Scancode::Tab => (self.tab, self.row) = (next(self.tab, TABS.len(), left), 0),
            Scancode::Return if self.row == quit => return Action::Quit,
            Scancode::Left | Scancode::Right | Scancode::Return => match item {
                None if self.row == 0 => self.tab = next(self.tab, TABS.len(), left),
                None => {}
                Some(FIRST_KEY..FIRST_PATCH) => self.waiting = k == Scancode::Return,
                Some(item) => {
                    match item {
                        VOLUME => s.volume = (s.volume + if left { -5 } else { 5 }).clamp(0, 100),
                        SCREEN => s.screen = next(s.screen, SCREENS.len(), left),
                        FULL => s.full = !s.full,
                        SMOOTH => s.smooth = next(s.smooth, SMOOTHS.len(), left),
                        RENDER => { let r = next(s.render(), 3, left); (s.vulkan, s.deep) = (r > 0, r == 2) }
                        TRAIL => s.trail = !s.trail,
                        FIRST_PATCH.. => s.turn_patch(item - FIRST_PATCH),
                        CLOUDS => s.clouds = !s.clouds,
                        MOUSE => s.mouse = !s.mouse,
                        BEGIN => s.begin = !s.can_wait && s.online == Online::Host,
                        HOST => s.online = if s.online == Online::Host { Online::Off } else { Online::Host },
                        JOIN if s.online == Online::Join => s.online = Online::Off,
                        JOIN => (self.typing, self.kept) = (k == Scancode::Return, true),
                        SEEN => s.seen = !s.seen,
                        NAME => (self.typing, self.kept) = (k == Scancode::Return, true),
                        RESTORE if k == Scancode::Return => if s.copy > 0 { s.restore = s.copies.get(s.copy - 1).cloned() },
                        RESTORE => s.copy = next(s.copy, s.copies.len() + 1, left),
                        SAVES if k == Scancode::Return => { if self.picker.is_none() { self.picker = pick_folder() } }
                        SAVES => s.saves.clear(),
                        COLORS => s.gba_colors = !s.gba_colors,
                        CLOCK => s.clock.mode = next(s.clock.mode, CLOCKS.len(), left),
                        HOUR => s.clock.shift(if left { -60 } else { 60 }),
                        MINUTE => s.clock.shift(if left { -1 } else { 1 }),
                        FILTER => s.filter = next(s.filter, FILTERS.len(), left),
                        _ => s.info = !s.info,
                    }
                    s.save();
                }
            },
            _ => {}
        }
        Action::Stay
    }

    /// A click, in points of the panel from its corner.
    pub fn click(&mut self, x: i32, y: i32, s: &mut Settings) -> Action {
        if self.waiting || self.typing { return Action::Stay }
        if y < 24 {
            if let Some(i) = (0..TABS.len()).find(|i| { let (left, size) = tab_at(*i); (left as i32 - 2..(left + size) as i32 + 2).contains(&x) }) { (self.tab, self.row) = (i, 0) }
            return Action::Stay;
        }
        let n = self.items(s).len();
        let Some(row) = (1..=n + 1).find(|r| { let top = row_at(*r, n) as i32; (top - 3..top + if n > 8 { 6 } else { 11 }).contains(&y) }) else { return Action::Stay };
        self.row = row;
        // The arrow on the left of a value goes back, the rest goes on
        let k = match self.item(s) { None | Some(SAVES | JOIN | BEGIN..) => Scancode::Return, _ if (96..116).contains(&x) => Scancode::Left, _ => Scancode::Right };
        self.press(Press::Key(k), s)
    }

    /// Draws in the middle of a `width` x 160 BGR555 picture.
    pub fn draw(&self, s: &Settings, fb: &mut [u16], width: usize) {
        for p in fb.iter_mut() { *p = *p >> 2 & 0x1CE7 }
        let yes = |b| if b { "< oui >" } else { "< non >" };
        let mut text = |x: usize, y: usize, t: &str, color| print(fb, width, (width - 240) / 2 + x, y, t, color);
        const SELECTED: u16 = 0x03FF;
        for (i, (name, _)) in TABS.iter().enumerate() {
            let (x, size) = tab_at(i);
            let color = if i != self.tab { 0x4210 } else if self.row == 0 { SELECTED } else { 0x7FFF };
            text(x, 5, name, color);
            if i == self.tab { text(x, 14, &"-".repeat(size / 8), color) }
        }
        let items = self.items(s);
        for row in 1..=items.len() + 1 {
            let y = row_at(row, items.len());
            let color = if row == self.row { SELECTED } else { 0x6318 };
            if row == self.row { text(4, y, ">", color) }
            let Some(&item) = items.get(row - 1) else { text(14, y, "Quitter le jeu", color); continue };
            if let Some(p) = item.checked_sub(FIRST_PATCH).map(|i| &s.patches[i]) {
                text(14, y, &p.name.chars().take(21).collect::<String>(), color);
                text(182, y, if p.broken { "erreur" } else { yes(p.on) }, color);
                continue;
            }
            let (label, value) = match item {
                VOLUME => ("Volume", format!("< {}% >", s.volume)),
                SCREEN => ("Écran", format!("< {} >", SCREENS[s.screen].1)),
                FULL => ("Plein écran", yes(s.full).into()),
                SMOOTH => ("Lissage", format!("< {} >", SMOOTHS[s.smooth].0)),
                INFO => ("Infos (FPS)", yes(s.info).into()),
                SAVES => ("Sauvegardes", if s.saves.is_empty() { "< à côté du jeu >".into() } else {
                    format!("< {} >", Path::new(&s.saves).file_name().unwrap_or_default().to_string_lossy().chars().take(13).collect::<String>()) }),
                RESTORE => ("Restaurer", match s.copy.checked_sub(1).and_then(|i| s.copies.get(i)) {
                    Some(c) => format!("< {}/{} {} >", &c[8..10], &c[5..7], &c[11..16]),
                    None => if s.copies.is_empty() { "aucune copie" } else { "< non >" }.into(),
                }),
                TRAIL => ("Rémanence", yes(s.trail).into()),
                CLOUDS => ("Nuages", if !s.clouds { "< non >" } else if !s.vulkan { "< en Vulkan >" } else if !s.clouds_can() { "< si Fluidité+ >" } else { "< oui >" }.into()),
                HOST => ("Héberger", yes(s.online == Online::Host).into()),
                JOIN => ("Rejoindre", if s.online == Online::Join { "< couper >" } else { "< code, adresse >" }.into()),
                BEGIN => ("Partie", if s.can_wait { "automatique" } else if s.online == Online::Host { "< lancer >" } else { "par l'hôte" }.into()),
                SEEN => ("Visible", yes(s.seen).into()),
                NAME => ("Pseudo", if s.name.is_empty() { "< aucun >".into() } else { s.name.clone() }),
                MOUSE => ("Souris", yes(s.mouse).into()),
                RENDER => ("Rendu", ["< SDL2 >", "< Vulkan >", "< 3D (essai) >"][s.render()].into()),
                COLORS => ("Couleurs", if s.gba_colors { "< écran GBA >" } else { "< vives >" }.into()),
                CLOCK => ("Horloge", format!("< {} >", CLOCKS[s.clock.mode].1)),
                HOUR => ("Heure", format!("< {:02} h >", s.clock.hour_minute().0)),
                MINUTE => ("Minutes", format!("< {:02} >", s.clock.hour_minute().1)),
                FILTER => ("Filtre", format!("< {} >", FILTERS[s.filter].1)),
                _ if self.waiting && row == self.row => (KEYS[item - FIRST_KEY].1, "touche ou bouton...".into()),
                _ => {
                    text(168, y, pad_label(s.pad[item - FIRST_KEY]), color);
                    let key: String = s.keys[item - FIRST_KEY].name().chars().take(9).collect();
                    (KEYS[item - FIRST_KEY].1, key)
                }
            };
            text(14, y, label, color);
            text(if item < FIRST_KEY { 104 } else { 88 }, y, &value, color);
        }
        if self.tab == PATCHES {
            if items.is_empty() { text(14, 40, "Aucun patch pour ce jeu.", 0x6318) }
            if items.len() < 6 { text(14, 108, "Les tiens: dans le fichier", 0x4210); text(14, 118, &format!("{}, à côté du jeu", patches::FILE), 0x4210) }
        }
        match self.item(s) {
            Some(RESTORE) => {
                let help = if !s.copy_text.is_empty() { &s.copy_text } else if s.copy > 0 { "Le jeu redémarre. L'actuelle\nest copiée avant." } else { "" };
                for (i, l) in help.lines().take(2).enumerate() { text(14, 122 + 8 * i, l, 0x4210) }
            }
            Some(MOUSE) => {
                text(14, 122, "Souris: clic = choisir,", 0x4210);
                text(14, 130, "droit = B, molette = choix", 0x4210);
            }
            Some(CLOCK | HOUR | MINUTE) if !s.has_clock => text(14, 124, "Ce jeu n'a pas d'horloge", 0x4210),
            _ => {}
        }
        if items.contains(&JOIN) {
            if self.typing {
                let name = self.item(s) == Some(NAME);
                text(14, 100, if name { "Pseudo:" } else { "Code ami, ou adresse:" }, 0x6318);
                let all = format!("{}_", if name { &s.name } else { &s.address });
                text(14, 112, &all.chars().skip(all.len().saturating_sub(28)).collect::<String>(), SELECTED);
                text(14, 126, "Ctrl+V: coller", 0x4210);
            } else {
                for (i, l) in s.online_text.lines().take(3).enumerate() { text(14, 98 + 9 * i, &l.chars().take(28).collect::<String>(), 0x6318) }
                text(14, 127, if s.can_wait { "En jeu: Club Link, au Centre" } else { "Lancer: le jeu redémarre" }, 0x4210);
            }
        }
        text(4, 150, if self.typing { if self.item(s) == Some(NAME) { "Entrée: garder" } else { "Entrée: se connecter" } } else if self.row == 0 { "Gauche/Droite: onglet" } else if self.item(s) == Some(SAVES) { "Entrée: choisir  >: défaut" } else if self.item(s) == Some(RESTORE) { if s.copy > 0 { "Entrée: relancer avec" } else { "Gauche/Droite: choisir" } } else { "Entrée: changer  Échap: jouer" }, 0x4210);
    }
}

/// Left and width of a tab.
fn tab_at(i: usize) -> (usize, usize) {
    let size = |i: usize| TABS[i].0.chars().count() * 8;
    (2 + (0..i).map(|i| size(i) + 4).sum::<usize>(), size(i))
}
/// Top of a row, the first one is 1. The keys fill the panel, the other tabs have room.
fn row_at(row: usize, rows: usize) -> usize { if row > rows { 138 } else { 28 + (row - 1) * if rows > 8 { 9 } else { 14 } } }

fn pad_label(b: Button) -> &'static str {
    use Button::*;
    match b {
        A => "A", B => "B", X => "X", Y => "Y", Back => "Select", Start => "Start", Guide => "Guide",
        LeftStick => "Stick G", RightStick => "Stick D", LeftShoulder => "L1", RightShoulder => "R1",
        DPadUp => "Haut", DPadDown => "Bas", DPadLeft => "Gauche", DPadRight => "Droite", _ => "Autre",
    }
}

pub fn print(fb: &mut [u16], width: usize, x: usize, y: usize, text: &str, color: u16) {
    for (i, c) in text.chars().enumerate() {
        let glyph = BASIC_FONTS.get(c).or_else(|| LATIN_FONTS.get(c)).unwrap_or_default();
        for (dy, bits) in glyph.iter().enumerate() {
            for dx in 0..8 {
                let px = x + i * 8 + dx;
                if bits >> dx & 1 != 0 && px < width { fb[(y + dy) * width + px] = color }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    #[test]
    fn folder_of_the_saves_comes_from_the_chooser() {
        let (mut p, mut s) = (Panel { tab: 2, row: 5, ..Panel::default() }, Settings::default());
        let choose = |p: &mut Panel, s: &mut Settings, folder: &str| {
            p.picker = Command::new("echo").arg(folder).stdout(Stdio::piped()).spawn().ok();
            while p.picker.is_some() { p.picked(s) }
        };
        choose(&mut p, &mut s, "/tmp");
        choose(&mut p, &mut s, "/no/such/folder");
        let mut again = Settings::default();
        again.parse(&s.text());
        assert_eq!(again.saves, "/tmp");
        if let Ok(f) = std::env::var("PANEL") { // to look at it
            let mut fb = vec![0x5294; 240 * 160];
            let tab = std::env::var("PANEL_TAB").map_or(3, |t| t.parse().unwrap());
            let row = std::env::var("PANEL_ROW").map_or(1, |t| t.parse().unwrap());
            (s.copies, s.copy) = (vec!["2026-12-24 12h30m05".into()], 1);
            s.online_text = "Code ami : K7P4QX\n1 joueur connecté\nIci : 192.168.100.120:47420".into();
            Panel { tab, row, typing: std::env::var("PANEL_TYPING").is_ok(), ..Panel::default() }.draw(&s, &mut fb, 240);
            let points: Vec<u8> = fb.iter().flat_map(|c| [c & 31, c >> 5 & 31, c >> 10 & 31].map(|v| (v << 3) as u8)).collect();
            fs::write(f, [b"P6 240 160 255\n".to_vec(), points].concat()).unwrap();
        }
        p.press(Press::Key(Scancode::Right), &mut s);
        assert_eq!(s.saves, "");
    }
    #[test]
    fn a_copy_of_the_save_is_chosen_then_asked_for() {
        let (mut p, mut s) = (Panel { tab: 2, row: 6, ..Panel::default() }, Settings::default());
        s.copies = vec!["2026-12-24 12h30m05".into(), "2026-12-23 09h00m00".into()];
        let mut press = |k| { p.press(Press::Key(k), &mut s); (s.copy, s.restore.clone()) };
        assert_eq!(press(Scancode::Return), (0, None));
        press(Scancode::Right);
        assert_eq!(press(Scancode::Right), (2, None));
        assert_eq!(press(Scancode::Return), (2, Some("2026-12-23 09h00m00".into())));
        assert_eq!(press(Scancode::Right).0, 0);
    }
    #[test]
    fn clicks_in_the_panel() {
        let (mut p, mut s) = (Panel::default(), Settings::default());
        let mut click = |x, y| p.click(x, y, &mut s);
        click(tab_at(2).0 as i32 + 5, 8);
        click(130, row_at(7, 7) as i32 + 3); // mouse
        click(108, row_at(1, 7) as i32 + 3); // quieter
        assert_eq!(click(200, 125), Action::Stay);
        assert_eq!(click(40, 140), Action::Quit);
        assert_eq!((s.mouse, s.volume), (true, 20));
        assert!(tab_at(5).0 + tab_at(5).1 <= 240);
    }
    #[test]
    fn a_name_is_typed_and_kept_and_nobody_is_seen_by_default() {
        let (mut p, mut s) = (Panel { tab: 3, row: 5, ..Panel::default() }, Settings::default());
        assert!(!s.seen);
        p.press(Press::Key(Scancode::Return), &mut s);
        p.typed("Ari\nVOLUME=9 et la suite", &mut s);
        p.press(Press::Key(Scancode::Return), &mut s);
        assert_eq!((s.name.as_str(), p.typing, s.online), ("AriVOLUME9 et la", false, Online::Off));
        assert!(s.text().contains("\nNAME=AriVOLUME9 et la\n"));
    }
    #[test]
    fn an_address_is_typed_over_the_last_one() {
        let (mut p, mut s) = (Panel { tab: 3, row: 2, ..Panel::default() }, Settings::default());
        s.address = "10.0.0.1".into();
        p.press(Press::Key(Scancode::Return), &mut s);
        p.typed("1.2.3.4\nX=1 :5", &mut s); // no line of its own in the settings file
        p.press(Press::Key(Scancode::Backspace), &mut s);
        p.typed("6", &mut s);
        assert_eq!((s.address.as_str(), s.online), ("1.2.3.4X1:6", Online::Off));
        p.press(Press::Key(Scancode::Return), &mut s);
        assert_eq!((p.typing, s.online), (false, Online::Join));
        p.press(Press::Key(Scancode::Return), &mut s);
        assert_eq!(s.online, Online::Off);
        for _ in 0..2 { p.press(Press::Key(Scancode::Return), &mut s); } // the same host again
        assert_eq!((s.address.as_str(), s.online), ("1.2.3.4X1:6", Online::Join));
    }
    #[test]
    fn render_goes_through_the_3d_view_and_is_kept() {
        let (mut p, mut s) = (Panel::default(), Settings::default());
        for _ in 0..TABS[0].1.iter().position(|i| *i == RENDER).unwrap() + 1 { p.press(Press::Key(Scancode::Down), &mut s); }
        for want in [(true, false), (true, true), (false, false)] {
            p.press(Press::Key(Scancode::Right), &mut s);
            let mut again = Settings::default();
            again.parse(&s.text());
            assert_eq!(((s.vulkan, s.deep), (again.vulkan, again.deep)), (want, want));
        }
    }

    #[test]
    fn panel_edits_and_settings_survive_a_reload() {
        let (mut p, mut s) = (Panel::default(), Settings::default());
        let known = || patches::list("????0", "[Un]\n32000000 0001\n[Deux]\n32000000 0002\n[Faux]\nabc");
        s.parse("PATCHES_AUTRE=X|Y");
        s.set_patches("????0".into(), known());
        let mut press = |k: Press| p.press(k, &mut s);
        let key = |k| Press::Key(k);
        press(key(Scancode::Down));
        press(key(Scancode::Right)); // 16:9
        press(Press::Pad(Button::DPadDown));
        press(Press::Pad(Button::A)); // full screen
        press(key(Scancode::Down));
        press(key(Scancode::Right)); // colors
        press(key(Scancode::Down));
        press(key(Scancode::Left)); // last filter
        press(Press::Pad(Button::RightShoulder));
        press(key(Scancode::Down));
        press(key(Scancode::Right)); // smoothing
        press(key(Scancode::Down));
        press(key(Scancode::Right)); // FPS
        press(key(Scancode::PageDown));
        press(key(Scancode::Down));
        press(key(Scancode::Left)); // volume
        for _ in 0..3 { press(key(Scancode::Down)); }
        press(key(Scancode::Right)); // one minute later: by hand
        press(key(Scancode::PageDown)); // link
        press(key(Scancode::PageDown)); // patches
        press(key(Scancode::Down));
        press(key(Scancode::Down));
        press(key(Scancode::Right)); // the second one
        press(key(Scancode::Down));
        press(key(Scancode::Right)); // cannot be read: stays off
        press(key(Scancode::PageDown)); // keys
        press(key(Scancode::Down)); // button A
        press(key(Scancode::Return));
        press(key(Scancode::Z)); // was B: swapped
        press(Press::Pad(Button::A));
        press(Press::Pad(Button::X));
        press(key(Scancode::Return));
        assert_eq!(press(key(Scancode::Escape)), Action::Stay); // cancels the capture only
        for _ in 0..2 { press(key(Scancode::Up)); }
        assert_eq!(press(key(Scancode::Return)), Action::Quit);
        assert_eq!(press(Press::Pad(Button::B)), Action::Close);
        assert_eq!((s.volume, s.screen, s.full, s.smooth, s.info), (20, 1, true, 1, true));
        assert_eq!((s.clock.mode, s.clock.offset), (2, 1));
        assert_eq!((s.clouds, s.mouse), (true, false));
        assert_eq!((s.gba_colors, s.filter), (true, FILTERS.len() - 1));
        assert_eq!(TABS[5].1.len(), KEYS.len());
        assert_eq!((s.keys[0], s.keys[1], s.pad[0]), (Scancode::Z, Scancode::X, Button::X));
        let mut t = Settings::default();
        t.parse(&s.text());
        assert_eq!(t.text(), s.text());
        assert!(t.text().contains("PATCHES_AUTRE=X|Y\n"));
        t.set_patches("????0".into(), known());
        assert_eq!(t.patches.iter().map(|p| p.on).collect::<Vec<_>>(), [false, true, false]);
        for tab in 0..TABS.len() { for w in [240, 568] { Panel { tab, row: p.row, ..Panel::default() }.draw(&s, &mut vec![0; w * 160], w) } }
    }
}
