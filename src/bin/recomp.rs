//! Static recompiler: GBA ROM -> Cargo workspace of Rust code linked with the `gbasr` runtime.
use gbasr::cpu::{a_cost, a_flow, a_fmt, a_target, a_fetch, t_cost, t_fetch, t_flow, t_fmt, t_target, Fetch, A, T};
use gbasr::{roms::{self, root, title}, text};
use std::{collections::BTreeSet, fmt::Write, fs, path::{Path, PathBuf}, process::Command};

const BASE: u32 = 0x0800_0000;
const PARTS: usize = 16; // crates compiled in parallel
const TAKEN: &str = "g.charge(TAKEN.0, TAKEN.1.seq, TAKEN.1.jump, 0, 0);";
const MAX_FN: usize = 1500; // instructions per generated function

// Per-halfword flags, one plane for ARM and one for Thumb
const CODE: u8 = 1;
const LEADER: u8 = 2;
const FUNC: u8 = 4;

struct Recomp { rom: Vec<u8>, flags: [Vec<u8>; 2], work: Vec<u32> }

impl Recomp {
    fn h(&self, a: u32) -> u32 { let i = (a - BASE) as usize; u16::from_le_bytes([self.rom[i], self.rom[i + 1]]) as u32 }
    fn w(&self, a: u32) -> u32 { self.h(a) | self.h(a + 2) << 16 }
    fn end(&self) -> u32 { BASE + self.rom.len() as u32 }
    fn has(&self, a: u32, n: u32) -> bool { a >= BASE && a <= self.end() - n }
    fn flag(&mut self, a: u32, thumb: bool) -> &mut u8 { &mut self.flags[thumb as usize][(a - BASE) as usize / 2] }
    fn is(&self, a: u32, thumb: bool, f: u8) -> bool { self.has(a, 4) && self.flags[thumb as usize][(a - BASE) as usize / 2] & f != 0 }

    /// Bit 0 of `a` = Thumb.
    fn add(&mut self, a: u32, f: u8) {
        let (thumb, pc) = (a & 1 != 0, a & !1);
        if !self.has(pc, 4) || (!thumb && pc & 3 != 0) { return }
        let fl = self.flag(pc, thumb);
        let seen = *fl & LEADER != 0;
        *fl |= LEADER | f;
        if !seen { self.work.push(a) }
    }

    fn discover(&mut self) {
        while let Some(a) = self.work.pop() {
            if a & 1 != 0 { self.walk_thumb(a & !1) } else { self.walk_arm(a) }
        }
    }

    fn walk_thumb(&mut self, start: u32) {
        let mut pc = start;
        while self.has(pc, 4) && !self.is(pc, true, CODE) {
            let op = self.h(pc);
            if t_fmt(op) == T::Und { return }
            *self.flag(pc, true) |= CODE;
            match t_fmt(op) {
                T::B => return self.add(t_target(op, pc) | 1, 0),
                T::Bcc => self.add(t_target(op, pc) | 1, 0),
                T::Bl2 if pc > start && t_fmt(self.h(pc - 2)) == T::Bl1 => {
                    let t = bl_target(self.h(pc - 2), op, pc - 2);
                    self.add(t | 1, FUNC);
                    self.gcc_switch(t, pc + 2);
                }
                // A Thumb code address loaded by real code is almost always a function pointer
                T::LdrPc => self.add_literal((pc + 4 & !3) + (op & 255) * 4),
                T::Hi if op == 0x4778 => self.add(pc + 4 & !3, 0), // bx pc: switch to ARM
                _ => {}
            }
            if t_flow(op) {
                let returns = pc > start && self.h(pc - 2) == 0x46FE; // mov lr, pc
                if op & 0xFF87 == 0x4687 { self.jump_table(pc) }
                if matches!(t_fmt(op), T::Hi | T::PushPop | T::LdmStm) && !returns { return }
                self.add(pc + 2 | 1, 0);
            }
            pc += 2;
        }
    }

    fn add_literal(&mut self, lit: u32) {
        if !self.has(lit, 4) { return }
        let a = self.w(lit);
        if a & 1 != 0 && self.has(a & !1, 4) && self.plausible(a & !1) { self.add(a, FUNC) }
    }

    /// GCC `switch`: bl __gnu_thumb1_case_{uqi,sqi,uhi,shi}, followed by a table of halfword offsets.
    fn gcc_switch(&mut self, helper: u32, table: u32) {
        if !self.has(helper, 16) || self.h(helper) != 0xB402 || self.h(helper + 2) != 0x4671 { return }
        let Some(load) = (2..7).map(|i| self.h(helper + 2 * i)).find(|op| t_fmt(*op) == T::LdStr) else { return };
        let (mut p, mut stop) = (table, self.end() - 4);
        while p < stop {
            let byte = self.rom[(p - BASE) as usize];
            let (off, size) = match load >> 9 {
                0x2E => (byte as i32, 1),
                0x2B => (byte as i8 as i32, 1),
                0x2D => (self.h(p) as i32, 2),
                0x2F => (self.h(p) as i16 as i32, 2),
                _ => return,
            };
            let t = table.wrapping_add((off * 2) as u32);
            if t >= table { stop = stop.min(t) }
            self.add(t | 1, 0);
            p += size;
        }
    }

    /// Compiled `switch`: ldr rX, =table; ...; mov pc, rY, with the table right after the code.
    fn jump_table(&mut self, pc: u32) {
        let table = (1..=8).map(|i| pc.wrapping_sub(2 * i)).filter(|&p| self.is(p, true, CODE)).find_map(|p| {
            let op = self.h(p);
            let lit = (p + 4 & !3) + (op & 255) * 4;
            let t = (t_fmt(op) == T::LdrPc && self.has(lit, 4)).then(|| self.w(lit))?;
            (t & 3 == 0 && t > pc && t < pc + 64).then_some(t)
        });
        let Some(mut p) = table else { return };
        let mut stop = self.end() - 4;
        while p < stop {
            let t = self.w(p);
            if t & 1 != 0 || !self.has(t, 4) || t.abs_diff(pc) > 0x10000 { return }
            if t > p { stop = stop.min(t) }
            self.add(t | 1, 0);
            p += 4;
        }
    }

    fn walk_arm(&mut self, start: u32) {
        let mut pc = start;
        while self.has(pc, 4) && !self.is(pc, false, CODE) {
            let op = self.w(pc);
            if op >> 28 == 15 || a_fmt(op) == A::Und { return }
            *self.flag(pc, false) |= CODE;
            if a_fmt(op) == A::B { self.add(a_target(op, pc), if op & 1 << 24 != 0 { FUNC } else { 0 }) }
            if op & 0x0FFF_0000 == 0x059F_0000 { // ldr rX, [pc, #n]
                let lit = pc + 8 + (op & 0xFFF);
                self.add_literal(lit);
                let bx = self.has(pc + 4, 4) && self.w(pc + 4) & 0x0FFF_FFFF == 0x012F_FF10 | op >> 12 & 15;
                if (bx || op >> 12 & 15 == 15) && self.has(lit, 4) { self.add(self.w(lit), FUNC) }
            }
            if a_fmt(op) == A::Bx { // add rX, pc, #n; ...; bx rX
                let load = (1..=4).map(|i| pc.wrapping_sub(4 * i)).take_while(|&p| p >= start && p < pc)
                    .find(|&p| self.w(p) & 0xFFFF_F000 == 0xE28F_0000 | (op & 15) << 12);
                if let Some(p) = load { self.add(p + 8 + (self.w(p) & 255).rotate_right(self.w(p) >> 7 & 30), 0) }
            }
            if op & 0x0FFF_FFF0 == 0x079F_F100 { // ldrcc pc, [pc, rX, lsl #2]: table of addresses
                let mut p = pc + 8;
                while self.has(p, 4) && self.has(self.w(p), 4) && self.w(p) & 3 == 0 && self.w(p).abs_diff(pc) < 0x10000 {
                    self.add(self.w(p), 0);
                    p += 4;
                }
            }
            if op & 0x0FFF_FFF0 == 0x008F_F100 { // addcc pc, pc, rX, lsl #2: table of branches
                let mut p = pc + 8;
                while self.has(p, 4) && self.w(p) >> 24 == 0xEA { self.add(p, 0); p += 4 }
            }
            if a_flow(op) {
                let returns = a_fmt(op) == A::Swi || (a_fmt(op) == A::B && op & 1 << 24 != 0)
                    || (pc > start && self.w(pc - 4) == 0xE1A0_E00F); // mov lr, pc
                if returns || op >> 28 != 14 { self.add(pc + 4, 0) } else { return }
            }
            pc += 4;
        }
    }

    /// Function pointers stored in data (callbacks, script tables...): anything that looks like a
    /// function. A false positive only costs compile time, a miss is interpreted.
    fn scan_pointers(&mut self) {
        for i in (BASE..self.end() - 4).step_by(4) {
            let a = self.w(i);
            if a & 1 != 0 && self.has(a & !1, 4) && !self.is(a & !1, true, CODE) && self.plausible(a & !1) { self.add(a, FUNC) }
            // ARM function: push {.., lr}
            if a & 3 == 0 && self.has(a, 4) && self.w(a) & 0xFFFF_4000 == 0xE92D_4000 { self.add(a, FUNC) }
        }
    }
    /// Decodes cleanly up to the first unconditional jump, which must look like a function's end.
    fn plausible(&self, start: u32) -> bool {
        for pc in (start..start + 1024).step_by(2) {
            if !self.has(pc, 4) { return false }
            let (op, next) = (self.h(pc), self.h(pc + 2));
            match t_fmt(op) {
                T::Und | T::Swi | T::Bl2 if t_fmt(op) != T::Bl2 || pc == start || t_fmt(self.h(pc - 2)) != T::Bl1 => return false,
                T::Bl1 if t_fmt(next) != T::Bl2 || !self.has(bl_target(op, next, pc), 4) => return false,
                T::Bcc if !self.has(t_target(op, pc), 4) => return false,
                _ if op == 0 => return false,
                T::B => return self.has(t_target(op, pc), 4) && self.h(start) & 0xFF00 == 0xB500,
                T::Hi | T::PushPop if t_flow(op) => return op == 0x4770 || self.h(start) & 0xFE00 == 0xB400,
                _ => {}
            }
        }
        false
    }

    /// Instructions of one mode, cut into functions.
    fn functions(&self, thumb: bool) -> Vec<Vec<u32>> {
        let mut out: Vec<Vec<u32>> = Vec::new();
        for (i, f) in self.flags[thumb as usize].iter().enumerate() {
            if f & CODE == 0 { continue }
            let cut = f & FUNC != 0 || out.last().is_none_or(|l| l.len() >= MAX_FN && f & LEADER != 0);
            if cut { out.push(Vec::new()) }
            out.last_mut().unwrap().push(BASE + 2 * i as u32);
        }
        out
    }

    fn emit(&self, code: &[u32], thumb: bool, src: &mut String, table: &mut String) {
        let size = if thumb { 2 } else { 4 };
        let tag = thumb as u32;
        let name = format!("{}_{:08x}", if thumb { "t" } else { "a" }, code[0]);
        // The first instruction is always an entry: either a leader or the target of a fall-through
        let entry = |a: u32| a == code[0] || self.is(a, thumb, LEADER);
        let inside: BTreeSet<u32> = code.iter().copied().filter(|&a| entry(a)).collect();
        let goto = |a: u32| if inside.contains(&a) { format!("pc = {a:#x}; continue") } else { format!("g.next = {a:#x}; return") };
        writeln!(src, "fn {name}(g: &mut Gba) {{\n let mut pc = g.next;\n loop {{\n  if g.cyc <= 0 {{ g.next = pc; return }}\n  match pc {{").unwrap();
        let mut i = 0;
        while i < code.len() {
            let start = code[i];
            // A gap can only follow an unconditional jump, so what comes next is a leader
            let mut n = 1;
            while i + n < code.len() && !entry(code[i + n]) && code[i + n] == code[i + n - 1] + size { n += 1 }
            let block = &code[i..i + n];
            i += n;
            writeln!(table, "({:#x}, {name}),", start | tag).unwrap();
            let (mut cost, mut literals, mut f) = (0, 0, Fetch::default());
            for &p in block {
                let (c, x) = if thumb { (t_cost(self.h(p)), t_fetch(self.h(p))) } else { (a_cost(self.w(p)), a_fetch(self.w(p))) };
                cost += c;
                f = Fetch { seq: f.seq + x.seq, jump: f.jump + x.jump, data: f.data + x.data };
                literals += (thumb && t_fmt(self.h(p)) == T::LdrPc) as i32; // folded into constants
            }
            write!(src, "  {start:#x} => {{ g.charge({cost}, {}, {}, {}, {literals});", f.seq, f.jump, f.data).unwrap();
            let mut open = true;
            let mut k = 0;
            while k < block.len() {
                let pc = block[k];
                k += 1;
                open = if thumb { self.emit_thumb(pc, block.get(k).is_some(), &goto, &mut k, src) } else { self.emit_arm(pc, &goto, src) };
            }
            if open { write!(src, " {}", goto(block[block.len() - 1] + size)).unwrap() }
            writeln!(src, " }}").unwrap();
        }
        writeln!(src, "  _ => {{ g.next = pc; return }}\n  }}\n }}\n}}").unwrap();
    }

    /// Both emitters return false when the flow never reaches the next instruction.
    fn emit_thumb(&self, pc: u32, more: bool, goto: &dyn Fn(u32) -> String, k: &mut usize, s: &mut String) -> bool {
        let op = self.h(pc);
        match t_fmt(op) {
            T::B => write!(s, " {}", goto(t_target(op, pc))).unwrap(),
            T::Bcc => { write!(s, " if g.cond({}) {{ {TAKEN} {} }}", op >> 8 & 15, goto(t_target(op, pc))).unwrap(); return true }
            T::Bl1 if more && t_fmt(self.h(pc + 2)) == T::Bl2 => {
                *k += 1;
                write!(s, " g.r[14] = {:#x}; g.next = {:#x}; return", pc + 4 | 1, bl_target(op, self.h(pc + 2), pc)).unwrap();
            }
            T::LdrPc if self.has((pc + 4 & !3) + (op & 255) * 4, 4) => {
                write!(s, " g.r[{}] = {:#x};", op >> 8 & 7, self.w((pc + 4 & !3) + (op & 255) * 4)).unwrap();
                return true;
            }
            T::Swi => write!(s, " g.next = {:#x}; t::<{op:#x}>(g, {pc:#x}); return", pc + 2).unwrap(),
            _ => {
                write!(s, " t::<{op:#x}>(g, {pc:#x});").unwrap();
                if !t_flow(op) { return true }
                write!(s, " return").unwrap();
            }
        }
        false
    }
    fn emit_arm(&self, pc: u32, goto: &dyn Fn(u32) -> String, s: &mut String) -> bool {
        let op = self.w(pc);
        let body = if a_fmt(op) == A::B {
            let link = if op & 1 << 24 != 0 { format!("g.r[14] = {:#x}; ", pc + 4) } else { String::new() };
            link + &goto(a_target(op, pc))
        } else {
            let next = if a_fmt(op) == A::Swi { format!("g.next = {:#x}; ", pc + 4) } else { String::new() };
            format!("{next}a::<{op:#x}>(g, {pc:#x});{}", if a_flow(op) { " return" } else { "" })
        };
        if op >> 28 == 14 { write!(s, " {body}").unwrap(); !a_flow(op) } else { write!(s, " if g.cond({}) {{ {}{body} }}", op >> 28, if a_flow(op) { TAKEN } else { "" }).unwrap(); true }
    }
}

fn bl_target(hi: u32, lo: u32, pc: u32) -> u32 {
    let up = ((hi << 21) as i32 >> 9) as u32;
    pc.wrapping_add(4).wrapping_add(up).wrapping_add((lo & 0x7FF) * 2)
}

const WINDOWS: &str = "x86_64-pc-windows-gnu";
const USAGE: &str = "usage: recomp [--run | --texts] [--windows] [GAME] [OUTDIR]
  GAME    a .gba file, or words to look for in the names of roms/ (nothing: choose from the list)
  OUTDIR  default: out/<name of the game>/
  --run   start the game once compiled
  --windows  make a program for Windows (from Linux: needs mingw-w64, cmake and `rustup target add x86_64-pc-windows-gnu`)
  --texts write its texts in OUTDIR/textes.po, to translate them, and do not compile. The next compilation uses them";

/// Narrows the list of ROMs down to one, asking the player as long as several remain.
fn choose(mut query: String) -> PathBuf {
    let all = roms::list();
    let mut shown: Vec<&PathBuf> = Vec::new();
    loop {
        if let Some(p) = query.parse::<usize>().ok().and_then(|n| shown.get(n.wrapping_sub(1))) { return p.to_path_buf() }
        shown = all.iter().filter(|p| roms::matches(&title(p), &query)).collect();
        if let ([p], false) = (&shown[..], query.trim().is_empty()) { return p.to_path_buf() }
        for (i, p) in shown.iter().enumerate().take(40) { println!("{:4}  {}", i + 1, title(p)) }
        if shown.len() > 40 { println!("      ... et {} autres", shown.len() - 40) }
        println!("{} jeux. Numéro, ou mots à chercher :", shown.len());
        query.clear();
        if std::io::stdin().read_line(&mut query).expect("read answer") == 0 { std::process::exit(2) }
        query = query.trim().to_string();
    }
}

fn main() {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let start = args.iter().position(|a| a == "--run").map(|i| args.remove(i)).is_some();
    let windows = args.iter().position(|a| a == "--windows").map(|i| args.remove(i)).is_some() && !cfg!(windows);
    let texts = args.iter().position(|a| a == "--texts").map(|i| args.remove(i)).is_some();
    if args.len() > 2 || args.iter().any(|a| a.starts_with('-')) { eprintln!("{USAGE}"); std::process::exit(2) }
    let game = args.first().cloned().unwrap_or_default();
    let rom_path = if Path::new(&game).is_file() { PathBuf::from(game) } else { choose(game) };
    let rom_path = fs::canonicalize(&rom_path).unwrap_or_else(|e| panic!("{}: {e}", rom_path.display()));
    let name = title(&rom_path);
    let out = args.get(1).map_or_else(|| roms::folder(&name), PathBuf::from);
    println!("{name}");
    let mut rom = fs::read(&rom_path).expect("read ROM");
    assert!((0xC0..=0x200_0000).contains(&rom.len()), "not a GBA ROM");
    if texts {
        match text::export(&rom, &out, &name) {
            Ok(0) => println!("aucun texte trouvé : ce jeu les compresse ou a son propre alphabet (voir README)"),
            Ok(n) => println!("{n} textes : {}", out.join(text::FILE).display()),
            Err(e) => { eprintln!("{e}"); std::process::exit(1) }
        }
        return;
    }
    if !roms::has_rust() { eprintln!("{}", roms::NO_RUST.join("\n")); std::process::exit(1) }
    rom.resize(rom.len().next_multiple_of(4), 0);
    let (done, problems) = text::import(&mut rom, &out).unwrap_or_else(|e| { eprintln!("{e}"); std::process::exit(1) });
    if done > 0 || !problems.is_empty() { println!("{done} textes traduits, {} refusés", problems.len()) }
    let list = out.join(text::PROBLEMS);
    if problems.is_empty() { let _ = fs::remove_file(list); } else { fs::write(list, problems.join("\n") + "\n").expect("write problems") }
    let n = rom.len() / 2;
    let mut r = Recomp { rom, flags: [vec![0; n], vec![0; n]], work: Vec::new() };
    r.add(BASE, FUNC);
    // Addresses that earlier runs of the game had to interpret
    for l in fs::read_to_string(out.join("misses.txt")).unwrap_or_default().lines() {
        if let Ok(a) = u32::from_str_radix(l, 16) { r.add(a, 0) }
    }
    r.discover();
    r.scan_pointers();
    r.discover();

    let funcs: Vec<(bool, Vec<u32>)> = [false, true].into_iter().flat_map(|t| r.functions(t).into_iter().map(move |f| (t, f))).collect();
    let total: usize = funcs.iter().map(|f| f.1.len()).sum();
    println!("{} functions, {total} instructions", funcs.len());

    // Everything that is only needed to compile, in a folder of its own: it is deleted at the end
    let build = out.join("build-tmp");
    fs::create_dir_all(&build).expect("create output directory");
    let out = fs::canonicalize(&out).expect("output directory");
    // All games share the compiled engine and libraries. Cargo cannot tell the parts of two games apart, except by their
    // date: one game at a time, and every file written again.
    let shared = Path::new(root()).join("target/games");
    fs::create_dir_all(&shared).expect("create output directory");
    let lock = fs::File::create(shared.join("lock")).expect("create lock");
    lock.lock().expect("wait for the other compilation");
    let write = |p: &str, s: &[u8]| {
        let p = build.join(p);
        fs::create_dir_all(p.parent().unwrap()).expect("create output directory");
        fs::write(&p, s).expect("write output");
    };
    let dep = format!("gbasr = {{ path = {:?} }}\n", root());
    let (mut it, mut done) = (funcs.iter().peekable(), 0);
    for p in 0..PARTS {
        let (mut src, mut table) = (String::new(), String::new());
        while done < total * (p + 1) / PARTS {
            let Some((thumb, f)) = it.next() else { break };
            r.emit(f, *thumb, &mut src, &mut table);
            done += f.len();
        }
        let src = format!("#![allow(warnings)]\nuse gbasr::{{a, cpu::TAKEN, t, Entry, Gba}};\npub static TABLE: &[Entry] = &[\n{table}];\n{src}");
        write(&format!("part{p}/src/lib.rs"), src.as_bytes());
        write(&format!("part{p}/Cargo.toml"), format!("[package]\nname = \"part{p}\"\nversion = \"0.1.0\"\nedition = \"2021\"\n[dependencies]\n{dep}").as_bytes());
    }
    let parts = |f: &dyn Fn(usize) -> String| (0..PARTS).map(f).collect::<String>();
    write("Cargo.toml", format!(
        "[package]\nname = \"game\"\nversion = \"0.1.0\"\nedition = \"2021\"\n[workspace]\n[dependencies]\n{dep}{}\n[profile.release]\npanic = \"abort\"\n{}",
        parts(&|p| format!("part{p} = {{ path = \"part{p}\" }}\n")),
        // Optimising the parts takes most of the time, and spares only 5 to 15 % of the processor in the game: the engine counts more
        parts(&|p| format!("[profile.release.package.part{p}]\nopt-level = 0\n"))).as_bytes());
    // The same libraries as the engine
    write("Cargo.lock", &fs::read(Path::new(root()).join("Cargo.lock")).unwrap_or_default());
    let save = rom_path.with_extension("sav");
    write("src/main.rs", format!(
        "#![cfg_attr(windows, windows_subsystem = \"windows\")]\nfn main() {{\n    gbasr::frontend::run(include_bytes!(\"../rom.gba\"), &[{}], {:?}, {:?});\n}}\n",
        parts(&|p| format!("part{p}::TABLE, ")), save.to_str().expect("UTF-8 path"), out.join("misses.txt").to_str().expect("UTF-8 path")).as_bytes());
    // For tests, `BENCH=examples/link.rs`: this program with the compiled game (every player must have the same)
    if let Some(f) = std::env::var_os("BENCH") {
        let tables = format!("Gba::new(rom, &[{}])", parts(&|p| format!("part{p}::TABLE, ")));
        write("src/main.rs", fs::read_to_string(f).expect("bench").replace("Gba::new(rom, &[])", &tables).as_bytes());
    }
    write("rom.gba", &r.rom);
    let ok = |c: &mut Command| c.status().unwrap_or_else(|e| panic!("{c:?}: {e}")).success();
    if !ok(Command::new("cargo").args(["build", "--release", "--quiet", "--manifest-path"]).arg(std::path::absolute(build.join("Cargo.toml")).expect("path")).arg("--target-dir").arg(&shared)
        .args(if windows { &["--target", WINDOWS][..] } else { &[] })
        .current_dir(root())) { // for .cargo/config.toml
        std::process::exit(1) }
    let (exe, made) = if windows { (out.join(format!("{name}.exe")), shared.join(WINDOWS).join("release/game.exe")) } else { (roms::exe(&out, &name), roms::exe(&shared.join("release"), "game")) };
    // Copied, then renamed: the old one may be running
    let new = build.join("game");
    fs::copy(made, &new).and_then(|_| fs::rename(&new, &exe)).expect("name the executable");
    drop(lock);
    if let Err(e) = fs::remove_dir_all(&build) { eprintln!("cannot delete {}: {e}", build.display()) }
    println!("{}", exe.display());
    if start && !ok(&mut Command::new(fs::canonicalize(exe).expect("executable path"))) { std::process::exit(1) }
}
