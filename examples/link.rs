//! Two to four consoles on one cable, for tests. Interpreted: the hooks of `pokemon.rs` need compiled code, see `BENCH` in recomp.rs. The players and what they do are in a script: cargo run --release --example link -- SCRIPT [DELAY].
//!   rom N FILE.gba          the ROM of player N
//!   save N FILE.sav         a copy of this save, which is never written
//!   store N FILE.sav        (OUTDIR: that of the pictures) write what player N saved to another file
//!   patch N NAME            turn on a patch of player N
//!   delay N                 frames that a message takes, one way
//!   N KEY KEY*COUNT ...     player N presses keys for 8 frames each, then waits 16; WAIT is 60 frames
//!   sync                    wait until everybody is done
//!   shot FILE.ppm           picture of all the players side by side
use gbasr::{link::{Link, Message}, lobby::{Known, Lobby}, net::Net, Gba};
use std::collections::VecDeque;

const KEYS: [&str; 10] = ["A", "B", "SELECT", "START", "RIGHT", "LEFT", "UP", "DOWN", "R", "L"];

/// `net`: with TCP=1, real connections on this computer instead of `wire`; and with SERVER=ADDRESS too, through this server.
struct Player { rom: &'static [u8], lobby: Option<(String, Lobby)>, patches: Vec<gbasr::patches::Patch>, net: Option<Net>, g: Gba, todo: VecDeque<(u16, u32)>, wire: VecDeque<(u32, Message)>, sent: u32 }

fn frame(all: &mut [Player], now: &mut u32, delay: u32) {
    *now += 1;
    for i in 0..all.len() {
        let p = &mut all[i];
        if let (Some((_, l)), Some(n)) = (&mut p.lobby, &mut p.net) { for s in l.tick(Lobby::state(true, n.open(), n.count(), "Banc", "Essai")) { n.welcome(s) } }
        if let Some(n) = &mut p.net { if !n.exchange(&mut p.g) { println!("{now} {i} {}", n.status); p.net = None } }
        let tcp = p.net.is_some();
        if p.g.link.is_none() { p.g.run_frame(); std::thread::sleep(std::time::Duration::from_millis(1)); continue }
        let link = p.g.link.as_mut().unwrap();
        while p.wire.front().is_some_and(|m| m.0 <= *now) { link.inbox.push_back(p.wire.pop_front().unwrap().1) }
        let key = match p.todo.front_mut() { Some((k, n)) => { *n -= 1; let k = *k; if *n == 0 { p.todo.pop_front(); } k } None => 0 };
        p.g.set_keys(key);
        p.g.run_frame();
        if tcp { continue }
        let out = std::mem::take(&mut p.g.link.as_mut().unwrap().outbox);
        p.sent += out.len() as u32;
        if std::env::var("TRACE").is_ok() { for m in &out { println!("{now} {i} {m:x?}") } }
        for m in out { for (j, q) in all.iter_mut().enumerate() { if j != i && (i == 0 || j == 0) { q.wire.push_back((*now + delay, m)) } } }
    }
}

fn main() {
    let script = std::fs::read_to_string(std::env::args().nth(1).expect("SCRIPT")).expect("script");
    let (mut all, mut now, mut delay): (Vec<Player>, u32, u32) = (Vec::new(), 0, 0);
    if let Some(d) = std::env::args().nth(2) { delay = d.parse().expect("delay") }
    let out = std::env::var("OUT").unwrap_or(".".into());
    for line in script.lines().filter(|l| !l.is_empty() && !l.starts_with('#')) {
        let (word, rest) = line.split_once(' ').unwrap_or((line, ""));
        match word {
            "rom" => {
                let (n, f) = rest.split_once(' ').expect("rom N FILE");
                assert_eq!(n, all.len().to_string());
                let rom: &'static [u8] = Box::leak(std::fs::read(f).expect(f).into_boxed_slice());
                let mut g = Gba::new(rom, &[]);
                let net = std::env::var("TCP").is_ok().then(|| if all.is_empty() { Net::host(47_421, &mut g).unwrap() } else { match &all[0].lobby {
                    Some((server, l)) => {
                        let code = loop { if let Some(c) = l.text().strip_prefix("Code ami : ") { break c.to_string() } std::thread::sleep(std::time::Duration::from_millis(20)) };
                        Net::join(&code, server, &Known::default(), &g)
                    }
                    None => Net::join("127.0.0.1:47421", "", &Known::default(), &g),
                } });
                let lobby = std::env::var("SERVER").ok().filter(|_| all.is_empty()).map(|s| (s.clone(), Lobby::new(s, Known::default(), Lobby::state(true, true, 1, "Banc", "Essai"))));
                if net.is_none() { g.link = Some(Link::new(all.len())) }
                all.push(Player { rom, lobby, patches: Vec::new(), net, g, todo: VecDeque::new(), wire: VecDeque::new(), sent: 0 });
            }
            "save" => {
                let (n, f) = rest.split_once(' ').expect("save N FILE");
                all[n.parse::<usize>().unwrap()].g.load_save(&std::fs::read(f).expect(f));
            }
            "patch" => {
                let (n, name) = rest.split_once(' ').expect("patch N NAME");
                let p = &mut all[n.parse::<usize>().unwrap()];
                p.patches = gbasr::patches::all(p.rom, "").into_iter().map(|mut x| { x.on |= x.name == name || p.patches.iter().any(|y| y.on && y.name == x.name); x }).collect();
                assert!(p.patches.iter().any(|x| x.name == name), "{name}");
                gbasr::patches::update(&mut p.g, &mut p.patches);
            }
            "store" => {
                let (n, f) = rest.split_once(' ').expect("store N FILE");
                std::fs::write(f.replace("OUTDIR", &out), &all[n.parse::<usize>().unwrap()].g.save).expect(f);
            }
            "delay" => if std::env::args().len() < 3 { delay = rest.parse().expect("delay") },
            "sync" => while all.iter().any(|p| !p.todo.is_empty()) { frame(&mut all, &mut now, delay) },
            "shot" => {
                let w = 240 * all.len();
                let mut ppm = format!("P6 {w} 160 255\n").into_bytes();
                for y in 0..160 { for p in &all { for c in &p.g.fb[y * 240..y * 240 + 240] { ppm.extend([c & 31, c >> 5 & 31, c >> 10 & 31].map(|v| (v << 3 | v >> 2) as u8)) } } }
                std::fs::write(format!("{out}/{rest}"), ppm).expect("picture");
                println!("{rest}: frame {now}, messages {:?}", all.iter().map(|p| p.sent).collect::<Vec<_>>());
            }
            n => for w in rest.split_whitespace() {
                let (k, count) = w.split_once('*').map_or((w, 1), |(k, c)| (k, c.parse().expect("count")));
                let todo = &mut all[n.parse::<usize>().expect("player")].todo;
                for _ in 0..count {
                    if k == "WAIT" { todo.push_back((0, 60)); continue }
                    todo.push_back((1 << KEYS.iter().position(|x| *x == k).expect(k), 8));
                    todo.push_back((0, 16));
                }
            },
        }
    }
}
