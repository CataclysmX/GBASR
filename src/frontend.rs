//! SDL2 window, sound, keyboard and save file; plus a headless mode for tests.
use crate::{apu::RATE, backup, lobby::Lobby, mouse::Mouse, net::{self, Net}, patches, ppu::H, screen, settings::{Action, Online, Panel, print, Press, Settings, FRAMEGEN, KEYS, SCREENS, SMOOTHS}, smooth::{Plan, Smoother}, stage::Stage, vulkan::{Gpu, Source, INFO}, Entry, Gba};
use sdl2::{
    audio::{AudioQueue, AudioSpecDesired}, controller::{Axis, Button, GameController}, event::Event, keyboard::{Mod, Scancode}, mouse::MouseButton, pixels::PixelFormatEnum, rect::Rect,
    render::{Texture, TextureCreator, WindowCanvas}, video::{FullscreenType, Window, WindowContext},
    EventPump, GameControllerSubsystem, VideoSubsystem,
};
use std::{fs, path::{Path, PathBuf}, time::{Duration, Instant}};

const USAGE: &str = "options:
  --save FILE            save file (default: next to the executable, or in the folder chosen in the settings)
  --patches              with --headless: every patch that comes with the program
  --patch NAME           with --headless: this one (again for others)
  --host                 wait for other players at once, as in the « Link » tab of the settings
  --join ADDRESS         connect to the host at once
  --players N            with --host: begin by itself once there are N players (not for Pokémon)
  --interp               ignore the recompiled code (debugging)
  --headless N OUT.ppm   run N frames without a window, then write a screenshot
  --width N              with --headless: screen width, 240 to 568
  --smooth               with --headless: picture halfway between two frames, 4 times larger
  --series N             with --headless: one picture for each of the last N frames, OUT.PPM.<frame>
  --clicks F:X:Y,...     with --headless: click at frame F, in GBA pixels from the corner of the picture; X < 0: right button
  --every                with --smooth: smooth every frame, not only the last ones; a picture every 50 frames
  --3d                   with --smooth --vulkan: write also the 3D view in OUT.PPM.3d.ppm
  --vulkan               with --headless: draw also with the graphics card, compare, and write OUT.PPM.vulkan.ppm
  --keys 60:A,90:START   with --headless: press a key for 6 frames at a given frame
Esc (Guide or left stick click on a gamepad) opens the settings. Default keys: arrows, X=A, Z=B, A=L, S=R,
Enter=Start, Backspace=Select, Tab=fast forward";

/// Through a temporary file: a crash must not destroy the previous save.
pub fn write_save(path: &Path, data: &[u8]) -> std::io::Result<()> {
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    fs::write(&tmp, data).and_then(|_| fs::rename(&tmp, path))
}

/// The save in `folder`, or next to the executable when it is empty.
fn place(name: &str, folder: &str) -> PathBuf {
    if folder.is_empty() { std::env::current_exe().expect("executable path").with_file_name(name) } else { Path::new(folder).join(name) }
}

/// The save that a compiled game will use, for the launcher.
pub fn save_of(title: &str) -> Option<PathBuf> {
    let name = format!("{title}.sav");
    [Path::new(&Settings::load().saves).join(&name), crate::roms::folder(title).join(&name)].into_iter().find(|p| p.is_absolute() && p.is_file())
}

/// Where the save is. The first time, it is copied from where it was before: next to the executable, or to the original ROM.
fn find_save(rom_save: &str, folder: &str) -> PathBuf {
    let name = Path::new(rom_save).file_name().and_then(|n| n.to_str()).expect("save name");
    let new = place(name, folder);
    if new.exists() { return new }
    let Some(old) = [place(name, ""), rom_save.into()].into_iter().find(|p| p.exists()) else { return new };
    match fs::read(&old).and_then(|d| write_save(&new, &d)) {
        Ok(()) => new,
        Err(e) => { eprintln!("cannot copy the save to {}: {e}", new.display()); old }
    }
}

/// Goes on with the save of the current game in another folder. Another save that was there is renamed, never lost.
fn move_save(save: &mut PathBuf, folder: &str, g: &mut Gba) -> std::io::Result<()> {
    store_save(save, g);
    let new = place(save.file_name().and_then(|n| n.to_str()).expect("save name"), folder);
    if new == *save { return Ok(()) }
    if save.exists() {
        let mine = fs::read(&save)?;
        if new.exists() && fs::read(&new)? != mine {
            let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
            fs::rename(&new, new.with_extension(format!("{now}.old.sav")))?;
        }
        write_save(&new, &mine)?;
    } else if new.exists() { return Ok(()) } // nothing saved here yet: the one over there is read at the next start
    *save = new;
    Ok(())
}

/// Name of the game, from that of its ROM: "Legend of Zelda, The - The Minish Cap (Europe).sav" loses its extension and
/// what is in parentheses, and "The" goes back to its place.
fn title(save: &str) -> String {
    let name = Path::new(save).file_stem().unwrap_or_default().to_string_lossy();
    let name = name.split(" (").next().unwrap_or_default().trim();
    let (main, rest) = match name.split_once(" - ") { Some((m, r)) => (m, format!(" - {r}")), None => (name, String::new()) };
    match main.strip_suffix(", The") { Some(m) => format!("The {m}{rest}"), None => name.to_string() }
}

fn store_save(path: &Path, g: &mut Gba) {
    if !g.save_dirty { return }
    if let Err(e) = backup::keep(path, true) { eprintln!("cannot copy {}: {e}", path.display()) }
    match write_save(path, &g.save) {
        Ok(()) => g.save_dirty = false, // otherwise it is tried again
        Err(e) => eprintln!("cannot write save {}: {e}", path.display()),
    }
}

pub fn run(rom: &'static [u8], tables: &[&[Entry]], default_save: &str, misses: &str) {
    let mut save: Option<PathBuf> = None;
    let (mut headless, mut keys, mut interp, mut smooth, mut width, mut series) = (None, Vec::new(), false, false, 240, 0);
    let (mut vulkan, mut every, mut deep, mut clicks, mut patched) = (false, false, false, Vec::new(), false);
    let mut wanted: Vec<String> = Vec::new();
    let (mut online, mut players) = ((Online::Off, None), 0);
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        let mut val = || args.next().unwrap_or_else(|| { eprintln!("{USAGE}"); std::process::exit(2) });
        match a.as_str() {
            "--save" => save = Some(val().into()),
            "--interp" => interp = true,
            "--host" => online = (Online::Host, None),
            "--join" => online = (Online::Join, Some(val())),
            "--players" => players = val().parse().expect("players"),
            "--smooth" => smooth = true,
            "--vulkan" => vulkan = true,
            "--3d" => deep = true,
            "--every" => every = true,
            "--patches" => patched = true,
            "--patch" => wanted.push(val()),
            "--series" => series = val().parse().expect("series"),
            "--width" => width = val().parse().expect("width"),
            "--clicks" => for k in val().split(',') {
                let v: Vec<i32> = k.split(':').map(|n| n.parse().expect("FRAME:X:Y")).collect();
                clicks.push([v[0], v[1], v[2]]);
            },
            "--headless" => headless = Some((val().parse::<u32>().expect("frame count"), val())),
            "--keys" => for k in val().split(',') {
                let (f, name) = k.split_once(':').expect("FRAME:KEY");
                let bit = KEYS[..10].iter().position(|k| k.0 == name).expect("unknown key");
                keys.push((f.parse::<u32>().expect("frame"), 1u16 << bit));
            },
            _ => { eprintln!("{USAGE}"); std::process::exit(2) }
        }
    }
    let mut g = Gba::new(rom, if interp { &[] } else { tables });
    g.set_width(width);
    if patched || !wanted.is_empty() {
        let mut all = patches::all(rom, "");
        for p in &mut all { p.on = patched || wanted.contains(&p.name) }
        if let Some(w) = wanted.iter().find(|w| all.iter().all(|p| p.name != **w)) { eprintln!("unknown patch: {w}"); std::process::exit(2) }
        patches::update(&mut g, &mut all);
    }
    // Headless runs never touch the player's save unless asked to
    let fixed = save.is_some();
    let mut save = save.or_else(|| headless.is_none().then(|| {
        let mut folder = Settings::load().saves;
        if !folder.is_empty() && !Path::new(&folder).is_dir() {
            let text = format!("Dossier des sauvegardes introuvable :\n{folder}\n\nLe jeu utilise celle qui est à côté de lui.");
            eprintln!("{text}");
            let _ = sdl2::messagebox::show_simple_message_box(sdl2::messagebox::MessageBoxFlag::WARNING, "GBASR", &text, None);
            folder.clear();
        }
        find_save(default_save, &folder)
    }));
    if let Some(p) = &save {
        match fs::read(p) {
            Ok(d) => g.load_save(&d),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => { eprintln!("cannot read save {}: {e}", p.display()); std::process::exit(1) }
        }
    }
    if let Some(p) = save.as_ref().filter(|_| headless.is_none()) { if let Err(e) = backup::keep(p, false) { eprintln!("cannot copy {}: {e}", p.display()) } }
    match headless {
        Some((frames, out)) => run_headless(&mut g, frames, &out, &keys, &clicks, smooth, series, vulkan, every, deep),
        None => if let Err(e) = run_window(&mut g, save.as_mut().unwrap(), fixed, &title(default_save), online, players) { eprintln!("{e}"); std::process::exit(1) },
    }
    if let Some(p) = &save { store_save(p, &mut g) }
    // No such folder once the executable is copied elsewhere
    if !interp && !g.misses.is_empty() && Path::new(misses).parent().is_some_and(|d| d.is_dir()) {
        // Added to those of earlier runs, which are compiled by now and would be forgotten otherwise
        let old = fs::read_to_string(misses).unwrap_or_default();
        let new = g.misses.iter().map(|a| format!("{a:08x}"));
        let all: std::collections::BTreeSet<String> = old.lines().map(String::from).chain(new).collect();
        let text: String = all.iter().map(|a| format!("{a}\n")).collect();
        match fs::write(misses, text) {
            Ok(()) => eprintln!("{} ROM addresses were interpreted; run recomp again on this game to compile them", g.misses.len()),
            Err(e) => eprintln!("cannot write {misses}: {e}"),
        }
    }
}

/// What a player would see, halfway between two frames with smoothing.
fn save_picture(g: &Gba, smoother: &mut Smoother, out: &str, gpu: &mut Option<Gpu>, stage: &mut Stage) {
    let started = Instant::now();
    let big = if g.smooth { smoother.picture(4, 0.5, 4) } else { None };
    if big.is_some() { println!("{} picture drawn in {:.1} ms", if smoother.generated { "generated" } else { "in-between" }, started.elapsed().as_secs_f64() * 1e3) }
    let scale = if big.is_some() { 4 } else { 1 };
    let mut ppm = format!("P6 {} {} 255\n", g.width * scale, H * scale).into_bytes();
    for c in big.as_ref().unwrap_or(&g.fb) { ppm.extend([c & 31, c >> 5 & 31, c >> 10 & 31].map(|v| (v << 3 | v >> 2) as u8)) }
    fs::write(out, ppm).expect("screenshot");
    if let Some(gpu) = gpu { if let Err(e) = compare(g, smoother, big.as_deref(), out, gpu, stage) { eprintln!("{e}"); std::process::exit(1) } }
}

/// Draws the same moment with the graphics card, and counts the points that differ from those of the processor.
fn compare(g: &Gba, smoother: &mut Smoother, big: Option<&[u16]>, out: &str, gpu: &mut Gpu, stage: &mut Stage) -> Result<(), String> {
    gpu.set_colors(&screen::colors(false))?;
    let started = Instant::now();
    let filter = std::env::var("FILTER").ok().and_then(|f| f.parse().ok()).unwrap_or(0);
    // 4 points for each GBA pixel, like the processor, in a window that is a bit smaller
    let look = Look { filter, colors: Vec::new(), zoom: 3.6, trail: None, clouds: false, relief: true };
    // The 3D view, in a window of its own size
    if g.deep {
        let started = Instant::now();
        let again = smoother.plan(4, 0.5, 5);
        let model = match &again { Some(Plan::Scene { scene, moves, .. }) => stage.build(scene, moves, 5), _ => None };
        println!("3d: {} words, {:.1} ms", model.as_ref().map_or(0, |m| m.len()), started.elapsed().as_secs_f64() * 1e3);
        if let Some(m) = model {
            let size = (g.width as u32 * 9 / 2, 720);
            let look = Look { filter: 0, colors: screen::colors(false), zoom: 4.5, trail: None, clouds: true, relief: true };
            gpu.set_colors(&look.colors)?;
            let (_, shot) = gpu.read(Source::of(again, Some(m)).unwrap(), g.width, &look, None, size)?;
            println!("3d: card {:.1} ms", gpu.busy);
            let mut ppm = format!("P6 {} {} 255\n", size.0, size.1).into_bytes();
            for p in shot.chunks(4) { ppm.extend_from_slice(&p[..3]) }
            fs::write(format!("{out}.3d.ppm"), ppm).map_err(|e| e.to_string())?;
        }
    }
    let plan = if g.smooth { smoother.plan(4, 0.5, 4) } else { None };
    let drawn = matches!(plan, Some(crate::smooth::Plan::Scene { .. } | crate::smooth::Plan::Between { .. }));
    let info = info_box(&["Vulkan".into()]);
    let size = (g.width as u32 * 18 / 5 + 40, 600);
    let (points, shot) = gpu.read(plan.map_or(Source::Pixels(&g.fb), Source::Plan), g.width, &look, Some(&info), size)?;
    // The glow of the margins is not made in the same way: counted apart
    let (row, margin) = (g.width * 4, (g.width - 240) * 2);
    let (mut wrong, mut around, mut most) = (0, 0, 0);
    for (i, (a, b)) in points.iter().zip(big.filter(|_| drawn).unwrap_or(&[])).enumerate() {
        if a != b { if (margin..margin + 960).contains(&(i % row)) { wrong += 1 } else { around += 1 }
            most = (0..3).map(|k| (a >> (k * 5) & 31).abs_diff(b >> (k * 5) & 31)).fold(most, u16::max); }
    }
    println!("vulkan: {} {wrong} points differ, {around} in the margins, by {most}/31 at most, {:.1} ms", if drawn { "drawn" } else { "shown" }, started.elapsed().as_secs_f64() * 1e3);
    let mut ppm = format!("P6 {} {} 255\n", size.0, size.1).into_bytes();
    ppm.extend(shot.chunks_exact(4).flat_map(|c| &c[..3]));
    fs::write(format!("{out}.vulkan.ppm"), ppm).map_err(|e| e.to_string())
}

fn run_headless(g: &mut Gba, frames: u32, out: &str, keys: &[(u32, u16)], clicks: &[[i32; 3]], smooth: bool, series: u32, vulkan: bool, every: bool, deep: bool) {
    let mut gpu = vulkan.then(|| Gpu::new(None).unwrap_or_else(|e| { eprintln!("{e}"); std::process::exit(1) }));
    let start = Instant::now();
    let (mut samples, mut energy) = (0u64, 0f64);
    let mut smoother = Smoother::default();
    smoother.framegen = !deep;
    let mut stage = Stage::default();
    stage.wait = true;
    let (mut mouse, mut held) = (Mouse::default(), 0);
    for f in 0..frames {
        // Smoothing only needs the last frames
        g.deep = deep;
        g.smooth = smooth && (every || f + series + 16 >= frames);
        g.set_keys(keys.iter().filter(|k| (k.0..k.0 + 6).contains(&f)).fold(held, |a, k| a | k.1));
        g.run_frame();
        if !clicks.is_empty() {
            held = mouse.keys(&g.fb, g.width);
            for c in clicks.iter().filter(|c| c[0] == f as i32) { if c[1] < 0 { mouse.back() } else { mouse.ask(c[1], c[2]) } }
            click(g, &mut mouse);
        }
        if g.smooth { smoother.push(&g.scene, &g.fb, g.width) }
        if every { for (ahead, phase) in [(1, 0.3), (3, 0.0), (4, 0.7)] {
            let plan = smoother.plan(ahead, phase, 9);
            if let (true, Some(Plan::Scene { scene, moves, .. })) = (deep, plan) { stage.build(scene, &moves, 9); }
        } }
        if every && f % 50 == 0 { save_picture(g, &mut smoother, &if deep { format!("{out}.{f}") } else { out.into() }, &mut gpu, &mut stage) }
        if f + series >= frames { save_picture(g, &mut smoother, &format!("{out}.{}", f + 1), &mut gpu, &mut stage) }
        samples += g.apu.out.len() as u64;
        energy += g.apu.out.drain(..).map(|s| (s as f64).powi(2)).sum::<f64>();
    }
    save_picture(g, &mut smoother, out, &mut gpu, &mut stage);
    println!("{frames} frames, {:.0} fps, audio rms {:.0}", frames as f64 / start.elapsed().as_secs_f64(), (energy / samples.max(1) as f64).sqrt());
}

/// Answers the last click in the game, once its picture is there.
fn click(g: &mut Gba, mouse: &mut Mouse) {
    let Some([x, y]) = mouse.due() else { return };
    match g.menu_at(x, y) { Some(true) => mouse.click(x, y), Some(false) => mouse.act(), None => {} }
}

fn run_window(g: &mut Gba, save: &mut PathBuf, fixed: bool, title: &str, online: (Online, Option<String>), players: usize) -> Result<(), String> {
    // The system mixer remembers one volume per program name: share it between all games
    sdl2::hint::set("SDL_APP_NAME", "GBASR");
    let sdl = sdl2::init()?;
    let mut settings = Settings::load();
    settings.has_clock = g.rtc.is_some();
    settings.can_wait = net::can(g.rom);
    (settings.online, settings.players) = (online.0, players);
    if let Some(a) = online.1 { settings.address = a }
    let (mut net, mut lobby) = (None, None);
    let own = place(patches::FILE, "");
    let text = fs::read(&own).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_else(|e| {
        if e.kind() != std::io::ErrorKind::NotFound { eprintln!("cannot read {}: {e}", own.display()) }
        String::new()
    });
    let game = patches::game(g.rom);
    let all = patches::all(g.rom, &text);
    settings.set_patches(game, all);
    let shape = SCREENS[settings.screen].2.max(240) as u32;
    let video = sdl.video()?;
    let spec = AudioSpecDesired { freq: Some(RATE), channels: Some(2), samples: Some(512) };
    let audio = sdl.audio().and_then(|a| a.open_queue::<i16, _>(None, &spec));
    match &audio { Ok(q) => q.resume(), Err(e) => eprintln!("no sound: {e}") }
    let pads = sdl.game_controller().map_err(|e| eprintln!("no gamepad: {e}")).ok();
    let mut open_pads: Vec<GameController> = Vec::new();
    let mut events = sdl.event_pump()?;
    let mut panel: Option<Panel> = None;
    let mut under: Option<(Vec<u16>, usize)> = None; // picture under the panel, and its width
    // One window for each way of drawing: SDL cannot change the kind of a window
    loop {
        let mut window = video.window(title, shape * 4, 640);
        window.position_centered().resizable();
        let output = if settings.vulkan {
            window.vulkan().build().map_err(|e| e.to_string()).and_then(|w| Ok(Output { gpu: Some(Gpu::new(Some(&w))?), window: Some(w), canvas: None }))
        } else {
            window.build().map_err(|e| e.to_string()).and_then(|w| w.into_canvas().build().map_err(|e| e.to_string())).map(|c| Output { gpu: None, window: None, canvas: Some(c) })
        };
        let end = output.and_then(|o| play(g, save, fixed, &video, o, audio.as_ref().ok(), pads.as_ref(), &mut open_pads, &mut events, &mut settings, &mut panel, &mut under, &mut net, &mut lobby));
        match end {
            Ok(true) => return Ok(()),
            Ok(false) => {}
            // The settings file keeps the choice: it may work next time
            Err(e) if settings.vulkan => { eprintln!("{e}; back to SDL2"); settings.vulkan = false }
            Err(e) => return Err(e),
        }
    }
}

/// The window, and what draws in it: the graphics card, or SDL. The card must be released before its window.
struct Output { gpu: Option<Gpu>, window: Option<Window>, canvas: Option<WindowCanvas> }
impl Output {
    fn window(&self) -> &Window { self.window.as_ref().unwrap_or_else(|| self.canvas.as_ref().unwrap().window()) }
    fn window_mut(&mut self) -> &mut Window { match &mut self.window { Some(w) => w, None => self.canvas.as_mut().unwrap().window_mut() } }
    fn size(&self) -> Result<(u32, u32), String> { match &self.canvas { Some(c) => c.output_size(), None => Ok(self.window().vulkan_drawable_size()) } }
}

/// Plays in this window. Returns false when the player wants the other way of drawing.
#[allow(clippy::too_many_arguments)]
fn play(g: &mut Gba, save: &mut PathBuf, fixed: bool, video: &VideoSubsystem, mut output: Output, audio: Option<&AudioQueue<i16>>, pads: Option<&GameControllerSubsystem>,
    open_pads: &mut Vec<GameController>, events: &mut EventPump, settings: &mut Settings, panel: &mut Option<Panel>, under: &mut Option<(Vec<u16>, usize)>, net: &mut Option<(Online, Net)>, lobby: &mut Option<Lobby>) -> Result<bool, String> {
    let creator = output.canvas.as_ref().map(|c| c.texture_creator());
    let frame = Duration::from_nanos(16_742_706); // 59.7275 Hz
    let mut next = Instant::now();
    let mut n = 0u32;
    let mut smoother = Smoother::default();
    let mut stage = Stage::default();
    let mut tex = Textures::default();
    let mut look = Look { filter: 0, colors: screen::colors(settings.gba_colors), zoom: 1.0, trail: None, clouds: false, relief: true };
    let mut gba_colors = settings.gba_colors;
    let mut new_colors = true; // not yet sent to the card
    let mut shown = Instant::now(); // moment on the screen, more regular than the clock
    let mut stats = Stats::new();
    let mut vsync = false;
    let mut saves = settings.saves.clone();
    let mut early = false; // the next frame of the game is already computed
    let (mut mouse, mut mouse_keys) = (Mouse::default(), 0);
    loop {
        let begun = Instant::now();
        for e in events.poll_iter() {
            let press = match e {
                Event::Quit { .. } => return Ok(true),
                // SDL announces the pads already plugged in the same way
                Event::ControllerDeviceAdded { which, .. } => {
                    match pads.map(|p| p.open(which)) {
                        Some(Ok(c)) => open_pads.push(c),
                        Some(Err(e)) => eprintln!("cannot open gamepad: {e}"),
                        None => {}
                    }
                    continue;
                }
                Event::ControllerDeviceRemoved { which, .. } => { open_pads.retain(|c| c.instance_id() != which); continue }
                Event::TextInput { text, .. } if panel.as_ref().is_some_and(|p| p.typing) => { panel.as_mut().unwrap().typed(&text, settings); continue }
                Event::KeyDown { scancode: Some(Scancode::V), keymod, .. } if keymod.intersects(Mod::LCTRLMOD | Mod::RCTRLMOD) && panel.as_ref().is_some_and(|p| p.typing) => {
                    panel.as_mut().unwrap().typed(&video.clipboard().clipboard_text().unwrap_or_default(), settings);
                    continue;
                }
                Event::KeyDown { scancode: Some(k), repeat, .. }
                    if !repeat || matches!(k, Scancode::Up | Scancode::Down | Scancode::Left | Scancode::Right | Scancode::Backspace) => Press::Key(k),
                Event::ControllerButtonDown { button, .. } => Press::Pad(button),
                Event::MouseWheel { y, .. } if y != 0 => match panel {
                    Some(_) => Press::Key(if y > 0 { Scancode::Up } else { Scancode::Down }),
                    None => { if settings.mouse { mouse.wheel(y > 0) } continue }
                },
                Event::MouseButtonDown { mouse_btn: MouseButton::Right, .. } => match panel {
                    Some(_) => Press::Key(Scancode::Escape),
                    None => { if settings.mouse { mouse.back() } continue }
                },
                Event::MouseButtonDown { mouse_btn: MouseButton::Left, x, y, .. } => {
                    // Events count in points of the desktop, that may be larger than those of the picture
                    let ((w, h), seen) = (output.size()?, output.window().size());
                    let at = |v: i32, size: u32, seen: u32, n: usize| ((v as f32 * size as f32 / seen.max(1) as f32 - (size as f32 - n as f32 * look.zoom) / 2.0) / look.zoom).floor() as i32;
                    let (x, y) = (at(x, w, seen.0, g.width), at(y, h, seen.1, H));
                    match panel {
                        Some(p) => match p.click(x - (g.width as i32 - 240) / 2, y, settings) {
                            Action::Quit => return Ok(true),
                            Action::Close => *panel = None,
                            Action::Stay => {}
                        },
                        None if settings.mouse => mouse.ask(x, y),
                        None => {}
                    }
                    continue;
                }
                _ => continue,
            };
            match panel {
                Some(p) => match p.press(press, settings) {
                    Action::Quit => return Ok(true),
                    Action::Close => *panel = None,
                    Action::Stay => {}
                },
                None if matches!(press, Press::Key(Scancode::Escape) | Press::Pad(Button::Guide | Button::LeftStick)) => {
                    (settings.copies, settings.copy) = (backup::list(save), 0);
                    settings.copy_text.clear();
                    *panel = Some(Panel::default());
                    store_save(save, g);
                }
                None => {}
            }
        }

        if let Some(p) = panel {
            p.picked(settings);
            let text = video.text_input();
            if p.typing != text.is_active() { if p.typing { text.start() } else { text.stop() } }
        }
        let title = output.window().title().to_string();
        connect(g, save, settings, net, lobby, &title);
        if let Some(name) = settings.restore.take() {
            match restore(g, save, &name) {
                Ok(()) => { patches::restart(&mut settings.patches); *panel = None }
                Err(e) => settings.copy_text = e,
            }
        }
        // A save given with --save stays where it is
        if settings.saves != saves {
            match if fixed { Ok(()) } else { move_save(save, &settings.saves, g) } {
                Ok(()) => saves = settings.saves.clone(),
                Err(e) => { eprintln!("cannot use {}: {e}", settings.saves); settings.saves = saves.clone(); settings.save() }
            }
        }

        let full = if settings.full { FullscreenType::Desktop } else { FullscreenType::Off };
        if settings.vulkan != output.gpu.is_some() { return Ok(false) }
        if output.window().fullscreen_state() != full { output.window_mut().set_fullscreen(full)? }
        let (w, h) = output.size()?;
        let width = match SCREENS[settings.screen].2 { 0 => (H as u32 * w / h.max(1)) as usize, n => n };
        g.clock = settings.clock;
        let old_width = g.width;
        g.set_width(width);
        early &= g.width == old_width;
        (look.clouds, look.relief) = (settings.clouds, settings.deep);
        patches::update(g, &mut settings.patches);
        (look.filter, look.zoom) = (settings.filter, (h as f32 / H as f32).min(w as f32 / g.width as f32));
        if gba_colors != settings.gba_colors { gba_colors = settings.gba_colors; look.colors = screen::colors(gba_colors); new_colors = true }
        if std::mem::take(&mut new_colors) { if let Some(gpu) = &mut output.gpu { gpu.set_colors(&look.colors)? } }
        g.deep = settings.vulkan && (settings.deep || settings.clouds && settings.clouds_can());
        // The 3D view is drawn from what smoothing remembers
        let ahead = SMOOTHS[settings.smooth].1.max(g.deep as usize);
        g.smooth = ahead > 0;
        if let Some(p) = panel {
            let mut fb = under.get_or_insert_with(|| (g.fb.clone(), old_width)).clone();
            fb.0 = recenter(&fb.0, fb.1, g.width);
            p.draw(settings, &mut fb.0, g.width);
            let plain = Look { filter: 0, colors: look.colors.clone(), zoom: look.zoom, trail: None, clouds: false, relief: true };
            match &mut output {
                Output { gpu: Some(gpu), window: Some(w), .. } => gpu.present(w, Source::Pixels(&fb.0), g.width, &plain, None, false)?,
                o => present(o.canvas.as_mut().unwrap(), creator.as_ref().unwrap(), &mut tex, &fb.0, g.width, 1, &plain, None)?,
            }
            std::thread::sleep(frame);
            // The others are playing: this console goes on too, with no keys
            if g.group.is_none() { next = Instant::now() }
            early = false;
            while next <= Instant::now() {
                g.set_keys(0);
                if !g.ready() { next = Instant::now() + frame / 4; break }
                g.run_frame();
                g.apu.out.clear();
                next += frame;
            }
            continue;
        }
        *under = None;

        let kb = events.keyboard_state();
        let stick = |b: Button, c: &GameController| {
            let (axis, sign) = match b {
                Button::DPadLeft => (Axis::LeftX, -1), Button::DPadRight => (Axis::LeftX, 1),
                Button::DPadUp => (Axis::LeftY, -1), Button::DPadDown => (Axis::LeftY, 1),
                _ => return false,
            };
            c.axis(axis) as i32 * sign > 12_000
        };
        // The stick follows the four directions of the game, wherever the player moved the D-pad
        const STICK: [Option<Button>; KEYS.len()] = [None, None, None, None, Some(Button::DPadRight), Some(Button::DPadLeft),
            Some(Button::DPadUp), Some(Button::DPadDown), None, None, None];
        let held = |i: usize| kb.is_scancode_pressed(settings.keys[i])
            || open_pads.iter().any(|c| c.button(settings.pad[i]) || STICK[i].is_some_and(|b| stick(b, c)));
        let keys = (0..10).fold(0, |a, i| a | (held(i) as u16) << i);
        if keys != 0 { mouse.stop(); mouse_keys = 0 }
        g.set_keys(keys | mouse_keys);
        let turbo = held(10) && !g.linked();
        smoother.framegen = settings.smooth == FRAMEGEN && !turbo && !g.deep;
        // Smoothing: as many pictures as the display can show, and the game follows the clock
        let hz = output.window().display_index().and_then(|d| video.current_display_mode(d)).map_or(60, |m| if m.refresh_rate > 0 { m.refresh_rate as u32 } else { 60 });
        if vsync != (ahead > 0) {
            // SAFETY: the renderer lives as long as the canvas. On failure, the pace comes from the clock.
            let ok = output.canvas.as_ref().is_none_or(|c| unsafe { sdl2::sys::SDL_RenderSetVSync(c.raw(), (ahead > 0) as i32) } == 0);
            vsync = ahead > 0 && ok;
        }
        let refresh = Duration::from_secs(1) / hz;
        look.trail = settings.trail.then(|| screen::kept(if ahead > 0 { refresh } else { frame }.as_secs_f32()));
        if ahead > 0 {
            shown += refresh;
            let now = Instant::now();
            if shown + refresh < now || shown > now + refresh { shown = now }
            else if shown < now { shown += (now - shown) / 16 } else { shown -= (shown - now) / 16 }
            if next + frame * 6 < shown { next = shown }
        }
        let frames = if turbo { 8 } else if ahead == 0 { 1 } else {
            let late = shown.saturating_duration_since(next).as_nanos() / frame.as_nanos();
            if shown >= next { late as u32 + 1 } else { 0 }
        };
        for _ in 0..frames {
            if !early && !g.ready() { next = Instant::now(); break } // the keys of the others are late
            if !std::mem::take(&mut early) { g.run_frame() }
            n += 1;
            if n % 60 == 0 { store_save(save, g) }
            stats.game(&g.fb);
            if settings.mouse { mouse_keys = mouse.keys(&g.fb, g.width); click(g, &mut mouse); g.set_keys(keys | mouse_keys) }
            // Also when going fast, or the frames from before would come back on the screen afterwards
            if ahead > 0 { smoother.push(&g.scene, &g.fb, g.width) }
            // Squared: the ear needs finer steps at low levels
            for v in &mut g.apu.out { *v = (*v as i32 * settings.volume * settings.volume / 10_000) as i16 }
            if let Some(q) = audio {
                // About 100 ms of latency at most; drop sound rather than drift
                if q.size() < RATE as u32 * 4 / 10 { q.queue_audio(&g.apu.out)? }
            }
            g.apu.out.clear();
            next += frame;
        }
        if let Some((_, n)) = net { n.flush(g); }
        // As fine as the window, within what a processor can draw
        let scale = screen::fineness(look.zoom, look.filter);
        let phase = 1.0 - next.saturating_duration_since(shown).as_secs_f32() / frame.as_secs_f32();
        let started = Instant::now();
        // Fast displays leave no time for both in a row: a frame due at the next refresh is computed during the drawing
        let start = !early && ahead > 0 && !turbo && hz > 100 && next <= shown + refresh && g.ready();
        early |= start;
        let phase = if turbo { 1.0 } else { phase.clamp(0.0, 1.0) };
        if let Output { gpu: Some(gpu), window: Some(window), .. } = &mut output {
            // The plan is made while the game computes; the card draws while the next one is made
            let name = if smoother.generated { "Framegen" } else { "Lissage" };
            let info = settings.info.then(|| info_box(stats.text(if ahead == 0 { "" } else { name }, if settings.deep { " 3D" } else { " Vulkan" }, Some(gpu.busy))));
            let deep = g.deep;
            let source = std::thread::scope(|s| {
                if start { s.spawn(|| g.run_frame()); }
                let fine = Gpu::fineness(look.zoom, look.filter);
                let plan = if ahead > 0 { smoother.plan(ahead, phase, fine) } else { None };
                let model = match &plan { Some(Plan::Scene { scene, moves, .. }) if deep => stage.build(scene, moves, fine).filter(|m| look.relief || m.lights()), _ => None };
                stats.draw += started.elapsed();
                Source::of(plan, model)
            });
            gpu.present(window, source.unwrap_or(Source::Pixels(&g.fb)), g.width, &look, info.as_deref(), vsync)?;
        } else {
        let between = std::thread::scope(|s| {
            if start { s.spawn(|| g.run_frame()); }
            let between = if ahead > 0 { smoother.picture(ahead, phase, scale) } else { None };
            stats.draw += started.elapsed();
            between
        });
        let info = settings.info.then(|| stats.text(if ahead == 0 { "" } else if smoother.generated { "Framegen" } else { "Lissage" }, "", None));
        let (canvas, creator) = (output.canvas.as_mut().unwrap(), creator.as_ref().unwrap());
        match &between {
            Some(fb) => present(canvas, creator, &mut tex, fb, g.width, scale, &look, info)?,
            None => present(canvas, creator, &mut tex, &g.fb, g.width, 1, &look, info)?,
        }
        }
        stats.shown += 1;
        if turbo { next = Instant::now(); shown = next; continue }
        let now = Instant::now();
        // With vsync the display sets the pace, but some systems do not wait for a hidden window
        let until = if vsync { begun + refresh / 2 } else if ahead > 0 { shown + refresh } else { next };
        if until > now { std::thread::sleep(until - now) } else if ahead == 0 && now - next > Duration::from_millis(100) { next = now }
    }
}

/// Does what the player asked for in the « Link » tab, and keeps the connection going, even behind the panel.
/// Starts the game again with an older save. The one of now is copied first.
fn restore(g: &mut Gba, save: &Path, name: &str) -> Result<(), String> {
    if g.link.is_some() || g.group.is_some() { return Err("Quitter d'abord la partie à\ndistance.".into()) }
    store_save(save, g);
    if g.save_dirty { return Err("Écriture impossible.".into()) }
    let error = |e: std::io::Error| format!("Copie illisible :\n{e}");
    let data = backup::read(save, name).map_err(error)?;
    backup::keep(save, false).map_err(error)?;
    write_save(save, &data).map_err(error)?;
    crate::pokemon::install(g, Vec::new());
    let mut new = g.again(g.rom, true);
    new.load_save(&data);
    new.set_width(g.width);
    new.misses = std::mem::take(&mut g.misses);
    *g = new;
    Ok(())
}

fn connect(g: &mut Gba, save: &Path, settings: &mut Settings, net: &mut Option<(Online, Net)>, lobby: &mut Option<Lobby>, game: &str) {
    settings.keep_key();
    if settings.online != net.as_ref().map_or(Online::Off, |n| n.0) {
        if net.take().is_some() { g.plug(None); settings.online_text.clear() }
        let new = match settings.online { Online::Off => { meet(settings, net, lobby, game); return } Online::Host => Net::host(net::PORT, g), Online::Join => Ok(Net::join(&settings.address, &settings.server, &settings.known, g)) };
        // A trade writes in both saves: the one from before stays
        store_save(save, g);
        let copy = if save.exists() { fs::copy(save, save.with_extension("avant-link.sav")).map(|_| ()) } else { Ok(()) };
        match new.and_then(|n| copy.map(|_| n).map_err(|e| format!("Copie de la sauvegarde : {e}"))) {
            Ok(n) => *net = Some((settings.online, n)),
            Err(e) => { g.plug(None); (settings.online, settings.online_text) = (Online::Off, e); return }
        }
    }
    if let Some((_, n)) = net {
        n.begin |= std::mem::take(&mut settings.begin) || settings.players > 1 && n.count() == settings.players;
        let on = n.exchange(g);
        settings.online_text.clone_from(&n.status);
        if !on { *net = None; settings.online = Online::Off; g.plug(None) }
    }
    meet(settings, net, lobby, game);
}

/// Keeps the player on the server while they host or want to be seen.
fn meet(settings: &mut Settings, net: &mut Option<(Online, Net)>, lobby: &mut Option<Lobby>, game: &str) {
    let mut host = net.as_mut().filter(|n| n.0 == Online::Host).map(|n| &mut n.1);
    if settings.server.is_empty() || host.is_none() && !settings.seen { *lobby = None; return }
    let state = Lobby::state(settings.seen, host.as_ref().is_some_and(|n| n.open()), host.as_ref().map_or(1, |n| n.count()), &settings.name, game);
    let l = lobby.get_or_insert_with(|| Lobby::new(settings.server.clone(), settings.known.clone(), state.clone()));
    let guests = l.tick(state);
    if let Some(n) = &mut host {
        for s in guests { n.welcome(s) }
        if n.open() { settings.online_text = format!("{}\n{}", l.text(), settings.online_text) }
    }
}

/// Counters shown on the screen, over the last half second.
struct Stats { since: Instant, shown: u32, frames: u32, moves: u32, draw: Duration, last: Vec<u16>, lines: [String; 5] }
impl Stats {
    fn new() -> Stats { Stats { since: Instant::now(), shown: 0, frames: 0, moves: 0, draw: Duration::ZERO, last: Vec::new(), lines: Default::default() } }
    fn game(&mut self, fb: &[u16]) {
        self.frames += 1;
        if self.last != fb { self.moves += 1; self.last.clear(); self.last.extend_from_slice(fb) }
    }
    fn text(&mut self, smooth: &str, how: &str, card: Option<f32>) -> &[String] {
        let t = self.since.elapsed().as_secs_f64();
        if t >= 0.5 {
            let rate = |n: u32| n as f64 / t;
            self.lines = [
                format!("FPS écran {:.0}{how}", rate(self.shown)),
                format!("FPS jeu {:.0} ({:.0}%)", rate(self.frames), rate(self.frames) / 0.597275),
                format!("Animation {:.0}", rate(self.moves)),
                if !smooth.is_empty() { format!("{smooth} {:.1} ms", self.draw.as_secs_f64() * 1e3 / self.shown.max(1) as f64) } else { String::new() },
                card.map_or(String::new(), |ms| format!("Carte {ms:.1} ms")),
            ];
            (self.since, self.shown, self.frames, self.moves, self.draw) = (Instant::now(), 0, 0, 0, Duration::ZERO);
        }
        &self.lines
    }
}

/// The same picture on a wider or narrower screen, until the game draws a new one.
fn recenter(fb: &[u16], old: usize, new: usize) -> Vec<u16> {
    let mut out = vec![0; new * H];
    let n = old.min(new);
    for y in 0..if n > 0 { H } else { 0 } {
        out[y * new + (new - n) / 2..][..n].copy_from_slice(&fb[y * old + (old - n) / 2..][..n]);
    }
    out
}

/// Small box of information, ARGB1555.
fn info_box(lines: &[String]) -> Vec<u16> {
    let mut px = vec![0x8000u16; INFO.0 * INFO.1]; // opaque black
    for (i, l) in lines.iter().enumerate() { print(&mut px, INFO.0, 4, 4 + i * 9, l, 0xFFFF) }
    px
}

/// Textures kept from one picture to the next.
#[derive(Default)]
struct Textures<'a> { picture: Option<Texture<'a>>, sharp: Option<Texture<'a>>, trail: Vec<u32> }

/// How to show pictures: filter, colors, window size of a GBA pixel, and what is kept of the picture before, if any.
/// `clouds`: their shadows. `relief`: the rest of the 3D view.
pub(crate) struct Look { pub filter: usize, pub colors: Vec<u32>, pub zoom: f32, pub trail: Option<f32>, pub clouds: bool, pub relief: bool }

/// `fb` is `width` x 160 GBA pixels, each `scale` points wide and high.
fn present<'a>(canvas: &mut WindowCanvas, creator: &'a TextureCreator<WindowContext>, tex: &mut Textures<'a>, fb: &[u16], width: usize, scale: usize, look: &Look, info: Option<&[String]>) -> Result<(), String> {
    let (mut px, scale) = screen::finish(fb, width, scale, screen::fineness(look.zoom, look.filter), look.filter, &look.colors);
    match look.trail { Some(k) => screen::trail(&mut px, width * scale, &mut tex.trail, k), None => tex.trail.clear() }
    let size = |t: &Option<Texture>| t.as_ref().map(|t| (t.query().width, t.query().height));
    let (w, h) = ((width * scale) as u32, (H * scale) as u32);
    if size(&tex.picture) != Some((w, h)) {
        sdl2::hint::set("SDL_RENDER_SCALE_QUALITY", "0");
        tex.picture = Some(creator.create_texture_streaming(PixelFormatEnum::ARGB8888, w, h).map_err(|e| e.to_string())?);
        canvas.set_logical_size(width as u32, H as u32).map_err(|e| e.to_string())?;
    }
    let picture = tex.picture.as_mut().unwrap();
    picture.with_lock(None, |out, pitch| {
        for (out, row) in out.chunks_mut(pitch).zip(px.chunks(w as usize)) {
            for (o, c) in out.chunks_exact_mut(4).zip(row) { o.copy_from_slice(&c.to_ne_bytes()) }
        }
    })?;
    // Points that do not fill a whole number of screen pixels would make movements shake. They are first enlarged
    // without any filter, past the size of the window, then filtered down: only the very edge of a point is mixed.
    let times = (look.zoom / scale as f32).ceil().max(1.0);
    if scale > 1 && times * scale as f32 != look.zoom {
        let (w, h) = (w * times as u32, h * times as u32);
        if size(&tex.sharp) != Some((w, h)) {
            sdl2::hint::set("SDL_RENDER_SCALE_QUALITY", "1");
            tex.sharp = creator.create_texture_target(PixelFormatEnum::ARGB8888, w, h).ok();
        }
    } else { tex.sharp = None }
    let mut drawn = false;
    if let Some(sharp) = &mut tex.sharp {
        let mut copied = Ok(());
        drawn = canvas.with_texture_canvas(sharp, |c| copied = c.copy(picture, None, None)).is_ok() && copied.is_ok();
    }
    canvas.clear();
    canvas.copy(if drawn { tex.sharp.as_ref().unwrap() } else { picture }, None, None)?;
    if let Some(lines) = info {
        const W: usize = INFO.0;
        const ROWS: usize = INFO.1;
        let px = info_box(lines);
        let mut t = creator.create_texture_streaming(PixelFormatEnum::ARGB1555, W as u32, ROWS as u32).map_err(|e| e.to_string())?;
        let bytes: Vec<u8> = px.iter().flat_map(|c| c.to_ne_bytes()).collect();
        t.update(None, &bytes, W * 2).map_err(|e| e.to_string())?;
        // Half the size of the letters of the game
        canvas.copy(&t, None, Rect::new(2, 2, W as u32 / 2, ROWS as u32 / 2))?;
    }
    canvas.present();
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn window_has_the_name_of_the_game() {
        assert_eq!(super::title("/roms/Legend of Zelda, The - The Minish Cap (Europe) (En,Fr,De,Es,It).sav"), "The Legend of Zelda - The Minish Cap");
        assert_eq!(super::title("Pokemon - Version Rouge Feu (F).sav"), "Pokemon - Version Rouge Feu");
        assert_eq!(super::title("Game v1.2.sav"), "Game v1.2");
    }
    #[test]
    fn an_older_save_comes_back_and_the_last_one_is_copied() {
        let dir = std::env::temp_dir().join(format!("gbasr-restore-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let save = dir.join("Game.sav");
        let mut rom = vec![0; 0x200];
        rom[0x100..0x109].copy_from_slice(b"SRAM_V113");
        let mut g = crate::Gba::new(Box::leak(rom.into_boxed_slice()), &[]);
        std::fs::write(&save, b"first").unwrap();
        crate::backup::keep(&save, false).unwrap();
        let first = crate::backup::list(&save)[0].clone();
        std::thread::sleep(std::time::Duration::from_millis(1100)); // names have seconds
        // Saved in the game, not yet in the file
        g.save[..6].copy_from_slice(b"second");
        g.save_dirty = true;
        g.run_frame();
        super::restore(&mut g, &save, &first).unwrap();
        assert_eq!((&g.save[..5], std::fs::read(&save).unwrap(), g.save_dirty), (&b"first"[..], b"first".to_vec(), false));
        let all = crate::backup::list(&save);
        assert_eq!((all.len(), &crate::backup::read(&save, &all[0]).unwrap()[..6]), (2, &b"second"[..]));
        // One that cannot be read changes nothing
        assert!(super::restore(&mut g, &save, "2020-01-01 00h00m00").is_err());
        assert_eq!(std::fs::read(&save).unwrap(), b"first");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn saves_change_folder_without_losing_any() {
        let dir = std::env::temp_dir().join(format!("gbasr-saves-{}", std::process::id()));
        let (rom, a, b) = (dir.join("rom"), dir.join("a"), dir.join("b"));
        for d in [&rom, &a, &b] { std::fs::create_dir_all(d).unwrap() }
        let old = rom.join("Game v1.2 (Europe).sav");
        std::fs::write(&old, "one").unwrap();
        // First start: a copy, and the original stays
        let mut save = super::find_save(old.to_str().unwrap(), a.to_str().unwrap());
        assert_eq!((save.clone(), std::fs::read(&save).unwrap()), (a.join("Game v1.2 (Europe).sav"), b"one".to_vec()));
        assert!(old.exists());
        // Another save is already in the new folder
        std::fs::write(b.join("Game v1.2 (Europe).sav"), "two").unwrap();
        let mut g = crate::Gba::new(&[0; 0x200], &[]);
        super::move_save(&mut save, b.to_str().unwrap(), &mut g).unwrap();
        let mut all: Vec<_> = std::fs::read_dir(&b).unwrap().map(|f| std::fs::read(f.unwrap().path()).unwrap()).collect();
        all.sort();
        assert_eq!((std::fs::read(&save).unwrap(), all), (b"one".to_vec(), vec![b"one".to_vec(), b"two".to_vec()]));
        assert!(super::move_save(&mut save, dir.join("none").to_str().unwrap(), &mut g).is_err());
        assert_eq!(save, b.join("Game v1.2 (Europe).sav"));
        // Next to the executable by default
        assert_eq!(super::place("x.sav", ""), std::env::current_exe().unwrap().with_file_name("x.sav"));
        std::fs::remove_dir_all(dir).unwrap();
    }
}
