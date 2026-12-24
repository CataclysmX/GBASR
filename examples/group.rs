//! Several computers in one process, each with the consoles of all the players: group ROM[|ROM...] KEYS FRAMES LATENCY OUT
//! KEYS: "PLAYER:FRAME:KEYBITS,..."; a picture of every player each FRAMES / 8. Stops when two computers differ.
use gbasr::{group::{Begin, Group, Info}, Gba};
use std::collections::VecDeque;
fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let roms: Vec<&'static [u8]> = a[0].split('|').map(|p| &*std::fs::read(p).expect(p).leak()).collect();
    let keys: Vec<Vec<u32>> = a[1].split(',').map(|k| k.split(':').map(|n| n.parse().unwrap()).collect()).collect();
    let (frames, late): (u32, usize) = (a[2].parse().unwrap(), a[3].parse().unwrap());
    let mut all: Vec<Gba> = roms.iter().map(|r| Gba::new(r, &[])).collect();
    let b = Begin { delay: late as u8 + 1, clock: 1_700_000_000, players: all.iter().map(Info::new).collect() };
    let b = Begin::from(&b.write()).expect("begin");
    for (i, g) in all.iter_mut().enumerate() { Group::start(g, i, &b).unwrap(); if i > 0 { g.set_width(382) } }
    let mut air: VecDeque<(usize, usize, (u8, u16))> = VecDeque::new(); // time, computer, keys
    let (mut now, mut done, started, mut busy) = (0, vec![0; all.len()], std::time::Instant::now(), 0.0f64);
    let mut checks = std::collections::BTreeMap::new();
    while done.iter().any(|d| *d < frames) {
        while air.front().is_some_and(|m| m.0 <= now) { let (_, to, k) = air.pop_front().unwrap(); assert!(all[to].group.as_mut().unwrap().receive(k.0, k.1)) }
        for i in 0..all.len() {
            if !all[i].ready() || done[i] == frames { continue }
            all[i].set_keys(keys.iter().filter(|k| k[0] as usize == i && (k[1]..k[1] + 6).contains(&done[i])).fold(0, |a, k| a | k[2] as u16));
            let t = std::time::Instant::now();
            all[i].run_frame();
            busy += t.elapsed().as_secs_f64();
            done[i] += 1;
            let g = all[i].group.as_mut().unwrap();
            if let Some((f, h)) = g.check.take() { if *checks.entry(f).or_insert(h) != h { println!("DIFFERENT at frame {f}"); std::process::exit(1) } }
            for k in g.outbox.drain(..) { for to in (0..roms.len()).filter(|t| *t != i) { air.push_back((now + late, to, k)) } }
            if done[i] % (frames / 8) == 0 {
                let w = all[i].fb.len() / 160;
                let mut ppm = format!("P6 {w} 160 255\n").into_bytes();
                for c in &all[i].fb { ppm.extend([c & 31, c >> 5 & 31, c >> 10 & 31].map(|v| (v << 3) as u8)) }
                std::fs::write(format!("{}.{}.{i}.ppm", a[4], done[i] / (frames / 8)), ppm).unwrap();
            }
        }
        now += 1;
    }
    println!("{} identical checks, {:.2} ms per frame and computer, {:.0} s", checks.len(), busy * 1e3 / frames as f64 / all.len() as f64, started.elapsed().as_secs_f64());
}
