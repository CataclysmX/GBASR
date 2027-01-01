//! The games of `roms/`, and where each one goes once compiled: shared by `recomp` and the launcher.
use std::{env::consts::EXE_SUFFIX, fs, path::{Path, PathBuf}, sync::OnceLock};

/// The project: the folder of the program in a release, where it was compiled otherwise.
pub fn root() -> &'static str {
    static ROOT: OnceLock<String> = OnceLock::new();
    ROOT.get_or_init(|| {
        let here = std::env::current_exe().ok().and_then(|e| Some(e.parent()?.to_str()?.to_string()));
        here.filter(|d| Path::new(d).join("src/roms.rs").is_file()).unwrap_or_else(|| env!("CARGO_MANIFEST_DIR").into())
    })
}

fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else { return };
    for p in entries.flatten().map(|e| e.path()) {
        if p.is_dir() { walk(&p, out) } else if p.extension().is_some_and(|e| e.eq_ignore_ascii_case("gba")) { out.push(p) }
    }
}
/// Every ROM of `roms/` and its folders, in alphabetical order.
pub fn list() -> Vec<PathBuf> {
    let mut all = Vec::new();
    walk(&Path::new(root()).join("roms"), &mut all);
    all.sort_by_key(|p| title(p).to_lowercase());
    all
}
pub fn title(p: &Path) -> String { p.file_stem().unwrap_or_default().to_string_lossy().into_owned() }
/// Does the name contain every word of the query?
pub fn matches(title: &str, query: &str) -> bool {
    let title = title.to_lowercase();
    query.to_lowercase().split_whitespace().all(|w| title.contains(w))
}
pub fn folder(title: &str) -> PathBuf { Path::new(root()).join("out").join(title) }
pub fn exe(folder: &Path, title: &str) -> PathBuf { folder.join(format!("{title}{EXE_SUFFIX}")) }
