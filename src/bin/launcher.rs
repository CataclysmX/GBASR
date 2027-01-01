//! Window that lists the games of `roms/`, compiles the chosen one if needed, then starts it.
#![cfg_attr(windows, windows_subsystem = "windows")]
use gbasr::{frontend, gift::Gift, print, roms, text};
use sdl2::{controller::{Button, GameController}, event::Event, keyboard::Scancode, mouse::MouseButton, pixels::PixelFormatEnum};
use std::{io::Read, collections::VecDeque, fs, path::{Path, PathBuf}, process::{Child, Command, Stdio}, time::{Duration, Instant, SystemTime}};

const W: usize = 480;
const H: usize = 270;
const ROWS: usize = 21;
const TOP: usize = 22;

#[derive(Clone, Copy, PartialEq, Debug)]
enum State { Ready, Old, Missing }

struct Game { rom: PathBuf, name: String, state: State, gift: bool }

/// A game to compile, then to start if the player asked for it.
struct Wait { rom: PathBuf, name: String, play: bool }
struct Job { child: Child, game: Wait, since: Instant, step: usize, step_at: f32 }

/// What needs the same key twice.
#[derive(Clone, Copy, PartialEq, Default)]
enum Ask { #[default] Nothing, AddAll, Quit }

/// Steps done (the translation, then each of the 16 parts), and the part of the total time spent by then.
// shortcut: measured on a Pokémon game with the engine already compiled; the first time, the bar stays longer in the middle
const STEPS: [(usize, f32); 5] = [(0, 0.0), (1, 0.05), (2, 0.82), (9, 0.87), (17, 0.93)];
/// How far a compilation is, `time` seconds after its start, when step `step` was reached after `at` seconds. Between two
/// steps it slows down but never stops nor goes past the next one.
fn progress(step: usize, at: f32, time: f32) -> f32 {
    let (from, to) = (STEPS[step].1, STEPS.get(step + 1).map_or(1.0, |s| s.1));
    let expected = if from > 0.0 { at * (to - from) / from } else { 2.0 };
    from + (to - from) * (1.0 - (-1.5 * (time - at) / expected.max(0.1)).exp())
}

/// A gift on its way: the two consoles, and the save to write.
struct Giving { pair: Gift, save: PathBuf, kept: bool, message: String }

#[derive(Default)]
struct Launcher { gift: Option<PathBuf>, giving: Option<Giving>, games: Vec<Game>, query: String, at: usize, message: String, ask: Ask, queue: VecDeque<Wait>, done: usize, failed: usize, job: Option<Job>, playing: Option<Child>, server: Server, /** The window says that Rust is missing. */ no_rust: bool }

/// The meeting server of `server/`, on this computer only. It stops with the launcher.
#[derive(Default)]
struct Server(Option<Child>);
impl Drop for Server { fn drop(&mut self) { if let Some(c) = &mut self.0 { let _ = c.kill(); let _ = c.wait(); } } }

/// Date of the last change to what the games are made of.
// shortcut: file dates, so moving between git versions marks games as old; keep a version in each game if it annoys
fn newest(dir: &Path) -> SystemTime {
    fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| !p.ends_with("launcher.rs"))
        .map(|p| if p.is_dir() { newest(&p) } else { date(&p).unwrap_or(SystemTime::UNIX_EPOCH) })
        .max().unwrap_or(SystemTime::UNIX_EPOCH)
}
fn date(p: &Path) -> Option<SystemTime> { fs::metadata(p).and_then(|m| m.modified()).ok() }
/// Translations that the compiled game does not have yet.
fn new_texts(folder: &Path, exe: Option<SystemTime>) -> bool {
    let file = folder.join(text::FILE);
    // The file is only read when it is newer: exporting it changes nothing in the game
    exe.is_some() && date(&file) > exe && fs::read_to_string(file).is_ok_and(|t| text::translated(&t))
}
fn state(exe: Option<SystemTime>, source: SystemTime) -> State {
    match exe { None => State::Missing, Some(d) if d < source => State::Old, _ => State::Ready }
}
/// The cartridges that shops used to give a Pokémon.
/// Programs that send a gift have no title, and one of two codes; the name of the file is not always telling.
fn is_gift(name: &str, header: &[u8]) -> bool {
    roms::matches(name, "distribution") || header.len() >= 0xB0 && header[0xA0..0xAC] == [0; 12] && [b"BUUJ", b"AGBJ"].iter().any(|c| header[0xAC..0xB0] == **c)
}
fn header(rom: &Path) -> Vec<u8> {
    let mut h = vec![0; 0xC0];
    match fs::File::open(rom).and_then(|mut f| f.read_exact(&mut h)) { Ok(()) => h, Err(_) => Vec::new() }
}
fn can_receive(g: &Game) -> bool { g.state != State::Missing && roms::matches(&g.name, "pok version") && !g.gift }
const ROOM: u64 = 5_000_000_000; // never fill the disk more than this: the games also save there
fn free() -> u64 {
    #[cfg(unix)]
    unsafe {
        let mut s = std::mem::zeroed();
        let path = std::ffi::CString::new(roms::root()).expect("path");
        if libc::statvfs(path.as_ptr(), &mut s) == 0 { return s.f_bavail as u64 * s.f_frsize as u64 }
    }
    #[cfg(windows)]
    {
        extern "system" { fn GetDiskFreeSpaceExW(dir: *const u16, free: *mut u64, total: *mut u64, all_free: *mut u64) -> i32; }
        let dir: Vec<u16> = roms::root().encode_utf16().chain([0]).collect();
        let mut free = 0;
        // SAFETY: a text that ends with 0, and a place for the answer; the others may be null
        if unsafe { GetDiskFreeSpaceExW(dir.as_ptr(), &mut free, std::ptr::null_mut(), std::ptr::null_mut()) } != 0 { return free }
    }
    u64::MAX
}

impl Launcher {
    /// Reads the folders again; the same game stays selected.
    fn load(&mut self) {
        let selected = self.selected().map(|g| g.name.clone());
        let source = newest(&Path::new(roms::root()).join("src"));
        self.games = roms::list().into_iter().map(|rom| {
            let name = roms::title(&rom);
            let folder = roms::folder(&name);
            let exe = date(&roms::exe(&folder, &name));
            Game { state: if new_texts(&folder, exe) { State::Old } else { state(exe, source) }, gift: is_gift(&name, &header(&rom)), rom, name }
        }).collect();
        self.games.sort_by_key(|g| g.state == State::Missing); // stable: still alphabetical
        self.at = self.shown().iter().position(|g| Some(&g.name) == selected.as_ref()).unwrap_or(0);
    }
    fn shown(&self) -> Vec<&Game> { self.games.iter().filter(|g| roms::matches(&g.name, &self.query) && (self.gift.is_none() || can_receive(g))).collect() }
    fn selected(&self) -> Option<&Game> { self.shown().get(self.at).copied() }
    /// First line on the screen: the selection stays in the middle.
    fn first(&self) -> usize { self.at.saturating_sub(ROWS / 2).min(self.shown().len().saturating_sub(ROWS)) }
    fn go(&mut self, by: isize) { self.at = self.at.saturating_add_signed(by).min(self.shown().len().saturating_sub(1)) }

    /// Starts a program that writes in `out/<log>`.
    fn start(c: &mut Command, log: &str, add: bool) -> std::io::Result<Child> {
        let out = Path::new(roms::root()).join("out");
        fs::create_dir_all(&out)?;
        let f = fs::OpenOptions::new().create(true).write(true).append(add).truncate(!add).open(out.join(log))?;
        c.stdin(Stdio::null()).stdout(f.try_clone()?).stderr(f).spawn()
    }
    fn play(&mut self, name: &str) {
        match Launcher::start(&mut Command::new(roms::exe(&roms::folder(name), name)), "game.log", false) {
            Ok(c) => { self.playing = Some(c); self.message.clear() }
            Err(e) => self.message = format!("Impossible de démarrer : {e}"),
        }
    }
    /// Writes the texts of the selected game, to translate them.
    /// Starts the meeting server, or stops it.
    fn meet(&mut self) {
        let was = self.server.0.as_mut().is_some_and(|c| matches!(c.try_wait(), Ok(None)));
        self.server = Server::default();
        if was { self.message = "Serveur de rencontre arrêté.".into(); return }
        self.no_rust = !roms::has_rust();
        if self.no_rust { return }
        let dir = Path::new(roms::root()).join("server");
        // shortcut: the window waits, some seconds the first time and nothing afterwards
        let run = || -> Result<Child, String> {
            let log = "server.log";
            let ok = Self::start(Command::new("cargo").args(["build", "--release", "--quiet", "--manifest-path"]).arg(dir.join("Cargo.toml")).arg("--target-dir").arg(dir.join("target")), log, false)
                .and_then(|mut c| c.wait()).map_err(|e| e.to_string())?.success();
            if !ok { return Err("Serveur non compilé : voir out/server.log".into()) }
            let exe = dir.join("target/release").join(format!("gbasr-server{}", std::env::consts::EXE_SUFFIX));
            let mut c = Self::start(&mut Command::new(exe), log, true).map_err(|e| e.to_string())?;
            std::thread::sleep(Duration::from_millis(200));
            if let Ok(Some(_)) = c.try_wait() { return Err("Serveur : déjà lancé ailleurs ? Voir out/server.log".into()) }
            Ok(c)
        };
        self.message = match run() { Ok(c) => { self.server.0 = Some(c); "Serveur lancé : http://127.0.0.1:47421/  F9: arrêter".into() } Err(e) => e };
    }
    fn texts(&mut self) {
        let Some(g) = self.selected() else { return };
        self.message = match fs::read(&g.rom).map_err(|e| e.to_string()).and_then(|r| text::export(&r, &roms::folder(&g.name), &g.name)) {
            Ok(0) => "Aucun texte trouvé : alphabet inconnu, voir README.".into(),
            Ok(n) => format!("{n} textes dans textes.po (dossier out). Traduire, puis F5"),
            Err(e) => e,
        };
    }
    fn waiting(&self, name: &str) -> bool { self.queue.iter().any(|w| w.name == name) || self.compiling(name) }
    fn compiling(&self, name: &str) -> bool { self.job.as_ref().is_some_and(|j| j.game.name == name) }
    /// Adds the selected game to the queue. In front of the others when it must start afterwards.
    fn add(&mut self, play: bool) {
        let Some(g) = self.selected() else { return };
        let (rom, name) = (g.rom.clone(), g.name.clone());
        if let Some(j) = self.job.as_mut().filter(|j| j.game.name == name) { j.game.play |= play; return }
        if !play && self.waiting(&name) { return }
        self.queue.retain(|w| w.name != name);
        if play { self.queue.push_front(Wait { rom, name, play }) } else { self.queue.push_back(Wait { rom, name, play }) }
        self.message.clear();
    }
    /// Every game of the list that is not up to date, once confirmed.
    fn add_all(&mut self, sure: bool) {
        let new: Vec<Wait> = self.shown().iter().filter(|g| g.state != State::Ready && !g.gift && !self.waiting(&g.name))
            .map(|g| Wait { rom: g.rom.clone(), name: g.name.clone(), play: false }).collect();
        if new.is_empty() { self.message = "Rien à ajouter : ces jeux sont prêts ou en attente.".into(); return }
        if sure { self.queue.extend(new); self.message.clear(); return }
        // Measured on six games: 15 to 40 s each, and 2 to 3 times the size of the ROM
        let size = new.iter().filter_map(|w| fs::metadata(&w.rom).ok()).map(|m| m.len()).sum::<u64>() as f32 * 2.5e-9;
        let minutes = new.len().div_ceil(2);
        let time = if minutes < 60 { format!("{minutes} min") } else { format!("{} h {:02}", minutes / 60, minutes % 60) };
        self.message = format!("F6 encore : {} jeux, environ {time}, {size:.1} Go", new.len());
        self.ask = Ask::AddAll;
    }
    /// Starts the next compilation. Through cargo, so that the recompiler itself is up to date.
    fn next(&mut self) {
        // A running game keeps the processor for itself
        if self.job.is_some() || self.playing.is_some() || self.queue.is_empty() { return }
        if free() < ROOM { self.queue.clear(); self.message = "File arrêtée : moins de 5 Go libres sur le disque.".into(); return }
        self.no_rust = !roms::has_rust();
        if self.no_rust { self.queue.clear(); return }
        let game = self.queue.pop_front().unwrap();
        let mut c = Command::new("cargo");
        c.args(["run", "--release", "--quiet", "--bin", "recomp", "--manifest-path"]).arg(Path::new(roms::root()).join("Cargo.toml")).arg("--").arg(&game.rom);
        match Launcher::start(&mut c, "launcher.log", self.done + self.failed > 0) {
            Ok(child) => self.job = Some(Job { child, game, since: Instant::now(), step: 0, step_at: 0.0 }),
            Err(e) => {
                self.queue.clear();
                self.message = format!("Impossible de démarrer : {e}");
            }
        }
    }
    fn enter(&mut self) {
        if let Some(rom) = self.gift.clone() { return if let Some(g) = self.selected() { let (game, name) = (g.rom.clone(), g.name.clone()); self.give(&rom, &game, &name) } }
        match self.selected() {
            Some(g) if g.gift => { self.gift = Some(g.rom.clone()); self.query.clear(); self.at = 0; self.message.clear() }
            Some(g) if g.state != State::Missing => { let n = g.name.clone(); self.play(&n) }
            _ => self.add(true),
        }
    }
    fn give(&mut self, sender: &Path, game: &Path, name: &str) {
        let Some(save) = frontend::save_of(name) else { return self.message = "Ce jeu n'a pas encore de sauvegarde.".into() };
        let read = |p: &Path| fs::read(p).map(|d| &*d.leak()); // shortcut: 20 MB kept until the launcher closes, for each gift
        match (read(sender), read(game), fs::read(&save)) {
            (Ok(s), Ok(g), Ok(d)) => self.giving = Some(Giving { pair: Gift::new(s, g, &d), save, kept: false, message: String::new() }),
            (Err(e), ..) | (_, Err(e), _) | (.., Err(e)) => self.message = format!("Lecture impossible : {e}"),
        }
    }
    /// Follows what was started. True when a game has just ended.
    fn follow(&mut self) -> bool {
        let ended = match self.playing.as_mut().map(|c| c.try_wait()) {
            None | Some(Ok(None)) => false,
            Some(end) => {
                if !end.is_ok_and(|s| s.unwrap().success()) { self.message = "Le jeu s'est arrêté sur une erreur : voir out/game.log".into() }
                self.playing = None;
                true
            }
        };
        if let Some(job) = &mut self.job {
            // What is left from the game before is older
            let new = |p: &Path| p.metadata().and_then(|m| m.modified()).is_ok_and(|t| t.elapsed().is_ok_and(|e| e < job.since.elapsed()));
            let parts = fs::read_dir(Path::new(roms::root()).join("target/games/release/deps")).into_iter().flatten().flatten().map(|f| f.path())
                .filter(|p| p.extension().is_some_and(|e| e == "rlib") && p.file_name().is_some_and(|n| n.to_string_lossy().starts_with("libpart")) && new(p)).count();
            let built = parts + new(&roms::folder(&job.game.name).join("build-tmp/Cargo.toml")) as usize;
            let step = STEPS.iter().rposition(|s| s.0 <= built).unwrap_or(0);
            if step > job.step { (job.step, job.step_at) = (step, job.since.elapsed().as_secs_f32()) }
            let ok = match job.child.try_wait() { Ok(None) => None, Ok(Some(s)) => Some(s.success()), Err(_) => Some(false) };
            if let Some(ok) = ok { self.finished(ok) }
        }
        self.next();
        ended
    }
    fn finished(&mut self, ok: bool) {
        let Some(job) = self.job.take() else { return };
        self.load();
        if ok { self.done += 1 } else { self.failed += 1 }
        if self.queue.is_empty() {
            self.message = match (self.done, self.failed) {
                (1, 0) if roms::folder(&job.game.name).join(text::PROBLEMS).exists() => "Compilé. Textes refusés : textes-problemes.txt".into(),
                (1, 0) => "Compilation terminée.".into(),
                (n, 0) => format!("{n} jeux compilés."),
                (0, 1) => "La compilation a échoué : voir out/launcher.log".into(),
                (n, f) => format!("{n} compilés, {f} en échec : voir out/launcher.log"),
            };
            (self.done, self.failed) = (0, 0);
        }
        if ok && job.game.play && self.playing.is_none() && self.giving.is_none() { self.play(&job.game.name) }
    }

    /// False to leave.
    fn press(&mut self, k: Scancode) -> bool {
        if self.no_rust { self.no_rust = !matches!(k, Scancode::Return | Scancode::KpEnter | Scancode::Escape); return true }
        let ask = std::mem::take(&mut self.ask);
        if ask != Ask::Nothing { self.message.clear() }
        match k {
            Scancode::Up => self.go(-1),
            Scancode::Down => self.go(1),
            Scancode::PageUp | Scancode::Left => self.go(-(ROWS as isize)),
            Scancode::PageDown | Scancode::Right => self.go(ROWS as isize),
            Scancode::Home => self.at = 0,
            Scancode::End => self.go(isize::MAX),
            Scancode::Backspace => { self.query.pop(); self.at = 0 }
            Scancode::Escape if self.query.is_empty() && self.gift.is_none() => {
                if self.queue.is_empty() || ask == Ask::Quit { return false }
                self.message = "Échap encore : quitter et oublier la file".into();
                self.ask = Ask::Quit;
            }
            Scancode::Escape if self.query.is_empty() => { self.gift = None; self.at = 0 }
            Scancode::Escape => { self.query.clear(); self.at = 0 }
            Scancode::Return | Scancode::KpEnter => self.enter(),
            Scancode::F5 if self.gift.is_none() => self.add(false),
            Scancode::F6 if self.gift.is_none() => self.add_all(ask == Ask::AddAll),
            Scancode::F8 => self.queue.clear(),
            Scancode::F9 => self.meet(),
            Scancode::F7 if self.gift.is_none() => self.texts(),
            Scancode::Delete => if let Some(n) = self.selected().map(|g| g.name.clone()) { self.queue.retain(|w| w.name != n) },
            _ => {}
        }
        true
    }

    fn draw(&self) -> Vec<u16> {
        let (grey, white, yellow, dark) = (0x6318, 0x7FFF, 0x03FF, 0x4210);
        let mut fb = vec![0x1884u16; W * H];
        let mut text = |x: usize, y: usize, t: &str, color| print(&mut fb, W, x, y, t, color);
        if self.no_rust {
            for (i, line) in roms::NO_RUST.iter().enumerate() { text(8, 20 + i * 12, line, if i == 0 { yellow } else { white }) }
            text(8, 258, "Entrée: continuer", dark);
            return fb;
        }
        let shown = self.shown();
        text(8, 6, &if self.query.is_empty() { if self.gift.is_some() { "Quel jeu reçoit le cadeau ?" } else { "Tape un nom pour chercher" }.into() } else { format!("Chercher : {}_", self.query) }, white);
        let count = format!("{} {}", shown.len(), if shown.len() == 1 { "jeu" } else { "jeux" });
        text(W - 8 - count.len() * 8, 6, &count, dark);
        for (row, (i, g)) in shown.iter().enumerate().skip(self.first()).take(ROWS).enumerate() {
            let (y, color) = (TOP + row * 10, if i == self.at { yellow } else { grey });
            if i == self.at { text(2, y, ">", color) }
            text(12, y, &g.name.chars().take(46).collect::<String>(), color);
            let (label, color) = if self.compiling(&g.name) { ("en cours", yellow) } else if self.waiting(&g.name) { ("en attente", white) } else { match g.state { State::Ready => ("prêt", 0x2FEB), State::Old => ("ancien", 0x02BF), State::Missing => ("à compiler", dark) } };
            text(392, y, label, color);
        }
        if self.gift.is_some() && shown.is_empty() { text(12, TOP, "Compile d'abord un jeu Pokémon.", grey) }
        if self.games.is_empty() { text(12, TOP, "Aucun jeu : mets tes fichiers .gba dans le dossier roms", grey) }
        // The names are often longer than their line
        let name: Vec<char> = self.selected().map_or(Vec::new(), |g| g.name.chars().collect());
        let lines = if self.job.is_some() { 1 } else { 2 };
        for (i, line) in name.chunks(58).take(lines).enumerate() { text(8, 236 + i * 9 - 6 * self.job.is_some() as usize, &line.iter().collect::<String>(), white) }
        if self.job.is_some() {
            let help = if self.queue.is_empty() { "F5: ajouter ce jeu   F6: ajouter toute la liste" } else { "Suppr: retirer   F8: vider la file   F6: tout ajouter" };
            if self.message.is_empty() { text(8, 238, help, dark) } else { text(8, 238, &self.message, yellow) }
        }
        let old = self.selected().is_some_and(|g| g.state == State::Old);
        let (line, color) = match &self.job {
            Some(j) => {
                let at = self.done + self.failed + 1;
                let rank = if at + self.queue.len() > 1 { format!("{at}/{} ", at + self.queue.len()) } else { String::new() };
                (format!("Compilation {rank}{} s : {}", j.since.elapsed().as_secs(), j.game.name), yellow)
            }
            _ if !self.message.is_empty() => (self.message.clone(), yellow),
            _ if self.gift.is_some() => ("Entrée: donner le cadeau   Échap: annuler".into(), dark),
            _ if self.selected().is_some_and(|g| g.gift) => ("Entrée: envoyer ce cadeau à un jeu   Échap: quitter".into(), dark),
            _ => (format!("Entrée: jouer F5: {} F6: tout F7: textes F9: serveur", if old { "refaire" } else { "compiler" }), dark),
        };
        if let Some(j) = &self.job {
            let part = progress(j.step, j.step_at, j.since.elapsed().as_secs_f32()).min(0.99);
            text(432, 258, &format!("{:3.0} %", part * 100.0), yellow);
            for y in 247..254 { for x in 8..W - 8 {
                let edge = y == 247 || y == 253 || x == 8 || x == W - 9;
                if edge || ((x - 8) as f32) < part * (W - 16) as f32 { fb[y * W + x] = if edge { grey } else { yellow } }
            } }
        }
        let mut text = |x: usize, y: usize, t: &str, color| print(&mut fb, W, x, y, t, color);
        text(8, 258, &line.chars().take(if self.job.is_some() { 52 } else { 58 }).collect::<String>(), color);
        fb
    }
}

impl Giving {
    /// The save is only written once complete, after a copy of the one before.
    fn frame(&mut self, keys: u16) {
        self.pair.sender.set_keys(keys);
        if self.pair.received() { self.pair.player.set_keys(keys) }
        self.pair.run_frame();
        let Some(new) = self.pair.saved() else { return };
        let write = || {
            if !self.kept {
                let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_secs());
                fs::copy(&self.save, self.save.with_file_name(format!("{}.{now}.avant-cadeau.sav", roms::title(&self.save))))?;
            }
            frontend::write_save(&self.save, new)
        };
        match write() {
            Ok(()) => (self.kept, self.message) = (true, "Cadeau enregistré ! Ancienne sauvegarde copiée à côté.".into()),
            Err(e) => self.message = format!("Sauvegarde impossible : {e}"),
        }
    }
    fn draw(&self) -> Vec<u16> {
        let mut fb = vec![0x1884u16; W * H];
        let mut text = |x: usize, y: usize, t: &str, color| print(&mut fb, W, x, y, t, color);
        text(8, 24, "Distribution", 0x7FFF);
        text(248, 24, "Ton jeu", 0x7FFF);
        text(8, 212, &self.message.chars().take(58).collect::<String>(), 0x03FF);
        text(8, 236, "Flèches: choisir   Entrée: A   Espace: Start", 0x6318);
        text(8, 250, "Échap: revenir à la liste", 0x6318);
        for (g, x) in [(&self.pair.sender, 0), (&self.pair.player, 240)] {
            for y in 0..160 { fb[(y + 40) * W + x..][..240].copy_from_slice(&g.fb[y * 240..][..240]) }
        }
        fb
    }
}

fn run() -> Result<(), String> {
    let sdl = sdl2::init()?;
    let video = sdl.video()?;
    let scale = video.desktop_display_mode(0).map_or(2, |m| (m.h * 2 / 3 / H as i32).max(2)) as u32;
    let window = video.window("GBASR", W as u32 * scale, H as u32 * scale).position_centered().resizable().build().map_err(|e| e.to_string())?;
    let mut canvas = window.into_canvas().build().map_err(|e| e.to_string())?;
    canvas.set_logical_size(W as u32, H as u32).map_err(|e| e.to_string())?;
    let creator = canvas.texture_creator();
    let mut picture = creator.create_texture_streaming(PixelFormatEnum::BGR555, W as u32, H as u32).map_err(|e| e.to_string())?;
    let pads = sdl.game_controller().map_err(|e| eprintln!("no gamepad: {e}")).ok();
    let mut open_pads: Vec<GameController> = Vec::new();
    let mut events = sdl.event_pump()?;
    video.text_input().start();
    let mut l = Launcher { no_rust: !roms::has_rust(), ..Launcher::default() };
    l.load();
    let mut next = Instant::now();
    loop {
        let first = if l.giving.is_some() { None } else { events.wait_event_timeout(50) };
        // While a game runs, the keys and buttons are for it
        let playing = l.playing.is_some();
        for e in first.into_iter().chain(events.poll_iter()).collect::<Vec<_>>() {
            let key = match e {
                Event::Quit { .. } => return Ok(()),
                Event::ControllerDeviceAdded { which, .. } => { if let Some(p) = &pads { open_pads.extend(p.open(which)) } continue }
                Event::ControllerDeviceRemoved { which, .. } => { open_pads.retain(|p| p.instance_id() != which); continue }
                _ if playing => continue,
                Event::TextInput { .. } | Event::MouseWheel { .. } | Event::MouseButtonDown { .. } if l.giving.is_some() => continue,
                Event::MouseButtonDown { .. } if l.no_rust => Scancode::Return,
                Event::TextInput { .. } | Event::MouseWheel { .. } if l.no_rust => continue,
                Event::TextInput { text, .. } => { l.query.push_str(&text); l.at = 0; continue }
                Event::MouseWheel { y, .. } => { l.go(-3 * y as isize); continue }
                Event::MouseButtonDown { mouse_btn: MouseButton::Left, y, clicks, .. } => {
                    let row = (y - TOP as i32).div_euclid(10);
                    if !(0..ROWS as i32).contains(&row) || l.first() + row as usize >= l.shown().len() { continue }
                    // The list moves under the first click of a double click: the second one keeps the selection
                    if clicks < 2 { l.at = l.first() + row as usize; continue }
                    Scancode::Return
                }
                // Held a bit long, a key must not answer the next question too
                Event::KeyDown { scancode: Some(Scancode::Return | Scancode::KpEnter | Scancode::Escape | Scancode::F6), repeat: true, .. } => continue,
                Event::KeyDown { scancode: Some(k), .. } => k,
                Event::ControllerButtonDown { button, .. } => match button {
                    Button::DPadUp => Scancode::Up,
                    Button::DPadDown => Scancode::Down,
                    Button::DPadLeft | Button::LeftShoulder => Scancode::PageUp,
                    Button::DPadRight | Button::RightShoulder => Scancode::PageDown,
                    Button::A | Button::Start => Scancode::Return,
                    Button::X => Scancode::F5,
                    Button::Y => Scancode::F6,
                    Button::Back => Scancode::Delete,
                    Button::B | Button::Guide => Scancode::Escape,
                    _ => continue,
                },
                _ => continue,
            };
            if l.giving.is_some() { if key == Scancode::Escape { l.giving = None; l.gift = None; l.at = 0 } continue }
            if !l.press(key) { return Ok(()) }
        }
        if let Some(g) = &mut l.giving {
            use Scancode as K;
            let mut keys = 0;
            for (i, (k, b)) in [(K::Return, Button::A), (K::Backspace, Button::X), (K::Tab, Button::Back), (K::Space, Button::Start), (K::Right, Button::DPadRight), (K::Left, Button::DPadLeft), (K::Up, Button::DPadUp), (K::Down, Button::DPadDown)].into_iter().enumerate() {
                if events.keyboard_state().is_scancode_pressed(k) || open_pads.iter().any(|p| p.button(b)) { keys |= 1 << i }
            }
            g.frame(keys);
            next = (next + Duration::from_nanos(16_742_706)).max(Instant::now() - Duration::from_millis(50));
            std::thread::sleep(next.saturating_duration_since(Instant::now()));
        }
        let ended = l.follow();
        let playing = l.playing.is_some();
        if playing { canvas.window_mut().hide(); std::thread::sleep(Duration::from_millis(50)); continue }
        if ended { canvas.window_mut().show(); canvas.window_mut().raise() }
        let bytes: Vec<u8> = l.giving.as_ref().map_or_else(|| l.draw(), Giving::draw).iter().flat_map(|p| p.to_ne_bytes()).collect();
        picture.update(None, &bytes, W * 2).map_err(|e| e.to_string())?;
        canvas.clear();
        canvas.copy(&picture, None, None)?;
        canvas.present();
    }
}

fn main() {
    if let Err(e) = run() { eprintln!("{e}"); std::process::exit(1) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_server_starts_and_stops() {
        let mut l = Launcher::default();
        l.press(Scancode::F9);
        if l.message.contains("ailleurs") { return } // the one of the player
        assert!(l.message.starts_with("Serveur lancé"), "{}", l.message);
        assert!(std::net::TcpStream::connect("127.0.0.1:47421").is_ok());
        l.press(Scancode::F9);
        assert!(l.server.0.is_none() && std::net::TcpStream::connect("127.0.0.1:47421").is_err());
    }
    #[test]
    fn the_warning_without_rust_fits_and_closes() {
        assert!(roms::NO_RUST.iter().all(|t| t.chars().count() <= 58));
        let mut l = Launcher { no_rust: true, ..Launcher::default() };
        assert!(l.press(Scancode::F9) && l.no_rust && l.server.0.is_none(), "it hides the list: the other keys wait");
        assert!(l.press(Scancode::Escape) && !l.no_rust, "closes the warning, not the launcher");
    }
    #[test]
    fn a_game_is_found_and_the_list_stays_on_the_screen() {
        let t = |s| SystemTime::UNIX_EPOCH + Duration::from_secs(s);
        assert_eq!([state(None, t(5)), state(Some(t(4)), t(5)), state(Some(t(5)), t(5))], [State::Missing, State::Old, State::Ready]);
        let games = (0..50).map(|i| Game { rom: PathBuf::new(), name: format!("Jeu {i} (Europe)"), state: State::Missing, gift: false }).collect();
        let mut l = Launcher { games, ..Launcher::default() };
        l.press(Scancode::End);
        assert_eq!((l.at, l.first()), (49, 50 - ROWS));
        l.query = "EUR 4".into();
        l.at = 0;
        l.press(Scancode::Down);
        assert_eq!(l.selected().unwrap().name, "Jeu 14 (Europe)");
        l.query = "rien".into();
        l.press(Scancode::Down);
        l.press(Scancode::Escape);
        assert_eq!((l.at, l.query.as_str()), (0, ""));
        assert!(!l.press(Scancode::Escape));
        let mut h = vec![0; 0xC0];
        h[0xAC..0xB0].copy_from_slice(b"BUUJ");
        assert!(is_gift("BUUJ - Top 10 (FRE)", &h) && !is_gift("Jeu", &h[..9]));
        h[0xA0] = b'X';
        assert!(!is_gift("Jeu", &h));
        // New translations make a game old, but not an exported file alone
        let folder = std::env::temp_dir().join(format!("gbasr-texts-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let before = Some(SystemTime::UNIX_EPOCH);
        let po = "msgctxt \"1\"\nmsgid \"a\"\nmsgstr \"\"\n";
        fs::write(folder.join(text::FILE), po).unwrap();
        assert!(!new_texts(&folder, before));
        fs::write(folder.join(text::FILE), po.replace("msgstr \"\"", "msgstr \"b\"")).unwrap();
        assert!(new_texts(&folder, before) && !new_texts(&folder, None) && !new_texts(&folder, Some(SystemTime::now() + Duration::from_secs(60))));
        fs::remove_dir_all(&folder).unwrap();
        // The bar goes on, and never back
        let mut last = 0.0;
        for t in 0..80 {
            let at = [0.0, 0.3, 5.7, 6.0, 6.4];
            let time = t as f32 / 10.0;
            let step = at.iter().rposition(|a| *a <= time).unwrap();
            let p = progress(step, at[step], time);
            assert!(p >= last && p <= 1.0);
            last = p;
        }
        assert!(last > 0.99);
        // The queue: everything that is not ready, once confirmed; a game to play goes first
        l.query = "jeu 1 ".into();
        l.press(Scancode::F6);
        assert!(l.queue.is_empty() && l.ask == Ask::AddAll);
        l.press(Scancode::Down);
        l.press(Scancode::F6);
        assert!(l.queue.is_empty(), "another key in between cancels");
        l.press(Scancode::F6);
        assert_eq!(l.queue.len(), l.shown().len());
        l.press(Scancode::F5);
        assert_eq!(l.queue.len(), l.shown().len(), "never twice");
        let name = l.selected().unwrap().name.clone();
        l.press(Scancode::Return);
        assert!(l.queue[0].name == name && l.queue[0].play && l.queue.len() == l.shown().len());
        l.press(Scancode::Delete);
        assert!(!l.waiting(&name));
        l.press(Scancode::Escape);
        assert!(l.press(Scancode::Escape) && !l.press(Scancode::Escape), "the queue asks before it is lost");
        l.press(Scancode::F8);
        assert!(l.queue.is_empty());
        l.at = 0;
        // A gift only goes to compiled games of the same family
        for (name, state) in [("Pokemon - Aura Mew Distribution (Europe)", State::Missing), ("Pokemon - Version Rouge Feu (F)", State::Old), ("Pokemon - Version Rubis (F)", State::Missing)] {
            l.games.push(Game { rom: "x.gba".into(), name: name.into(), state, gift: is_gift(name, &[]) });
        }
        l.query = "mew".into();
        l.press(Scancode::Return);
        assert_eq!(l.shown().iter().map(|g| g.name.as_str()).collect::<Vec<_>>(), ["Pokemon - Version Rouge Feu (F)"]);
        assert!(l.press(Scancode::Escape) && l.gift.is_none() && l.shown().len() == 53);
        l.games.clear();
        l.press(Scancode::Down);
        l.draw();
    }
}
