//! Plays any ROM with the interpreter alone, without compiling it: for tests. ROM=game.gba, then the usual options.
//! It never reads nor writes a save, unless asked with --save.
fn main() {
    let path = std::env::var("ROM").expect("ROM=game.gba");
    let rom: &'static [u8] = Box::leak(std::fs::read(path).expect("ROM").into_boxed_slice());
    gbasr::frontend::run(rom, &[], "/nonexistent/x.sav", "/nonexistent/misses.txt");
}
