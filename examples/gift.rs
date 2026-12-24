//! Runs a "Distribution" ROM with a game, for tests: gift SENDER.gba GAME.gba SAVE.sav OUT.sav FRAMES [FRAME:KEY,...]
//! SAVE is never written. A picture of both consoles every FRAMES / 8 frames in OUT.sav.<n>.ppm
fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let rom = |p: &String| -> &'static [u8] { Box::leak(std::fs::read(p).expect(p).into_boxed_slice()) };
    let before = std::fs::read(&a[2]).expect("save");
    let mut g = gbasr::gift::Gift::new(rom(&a[0]), rom(&a[1]), &before);
    let frames: u32 = a[4].parse().expect("frames");
    let keys: Vec<(u32, u16)> = a.get(5).map_or(Vec::new(), |k| k.split(',').map(|k| { let (f, b) = k.split_once(':').unwrap(); (f.parse().unwrap(), b.parse().unwrap()) }).collect());
    let mut got = false;
    for f in 1..=frames {
        let k = keys.iter().filter(|k| (k.0..k.0 + 8).contains(&f)).fold(0, |a, k| a | k.1);
        g.sender.set_keys(k);
        if g.received() { g.player.set_keys(k) }
        g.run_frame();
        if g.saved().is_some() { println!("save finished at frame {f}") }
        if g.received() && !got { got = true; println!("program received at frame {f}") }
        if f % (frames / 8) == 0 {
            let mut ppm = b"P6 480 160 255\n".to_vec();
            for y in 0..160 { for g in [&g.sender, &g.player] { for c in &g.fb[y * 240..y * 240 + 240] { ppm.extend([c & 31, c >> 5 & 31, c >> 10 & 31].map(|v| (v << 3) as u8)) } } }
            std::fs::write(format!("{}.{}.ppm", a[3], f / (frames / 8)), ppm).expect("picture");
        }
    }
    println!("{} bytes of the save changed", g.player.save.iter().zip(&before).filter(|(a, b)| a != b).count());
    std::fs::write(&a[3], &g.player.save).expect("save");
}
