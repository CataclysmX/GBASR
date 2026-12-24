//! The games of `roms/`, and where each one goes once compiled: shared by `recomp` and the launcher.
use std::{env::consts::EXE_SUFFIX, fs, path::{Path, PathBuf}};

pub const ROOT: &str = env!("CARGO_MANIFEST_DIR");

fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else { return };
    for p in entries.flatten().map(|e| e.path()) {
        if p.is_dir() { walk(&p, out) } else if p.extension().is_some_and(|e| e.eq_ignore_ascii_case("gba")) { out.push(p) }
    }
}
/// Every ROM of `roms/` and its folders, in alphabetical order.
pub fn list() -> Vec<PathBuf> {
    let mut all = Vec::new();
    walk(&Path::new(ROOT).join("roms"), &mut all);
    all.sort_by_key(|p| title(p).to_lowercase());
    all
}
pub fn title(p: &Path) -> String { p.file_stem().unwrap_or_default().to_string_lossy().into_owned() }
/// Does the name contain every word of the query?
pub fn matches(title: &str, query: &str) -> bool {
    let title = title.to_lowercase();
    query.to_lowercase().split_whitespace().all(|w| title.contains(w))
}
pub fn folder(title: &str) -> PathBuf { Path::new(ROOT).join("out").join(title) }
pub fn exe(folder: &Path, title: &str) -> PathBuf { folder.join(format!("{title}{EXE_SUFFIX}")) }
