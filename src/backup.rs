//! Dated copies of the save of a game, in the folder `copies` next to it, made without asking.
use std::{fs, io, path::{Path, PathBuf}, time::{Duration, SystemTime}};

/// Between two copies while playing.
const PAUSE: Duration = Duration::from_secs(600);
/// The last ones are all kept, then the last of each day.
const LAST: usize = 10;
const DAYS: usize = 20;

fn folder(save: &Path) -> PathBuf { save.with_file_name("copies").join(save.file_stem().unwrap_or_default()) }

/// Names of the copies, `2026-12-24 12h30m05`, the newest first.
pub fn list(save: &Path) -> Vec<String> {
    let name = |n: &str| n.len() == 19 && n.bytes().zip(*b"0000-00-00 00h00m00").all(|(c, p)| if p == b'0' { c.is_ascii_digit() } else { c == p });
    let mut all: Vec<String> = fs::read_dir(folder(save)).into_iter().flatten().flatten()
        .filter_map(|e| Some(e.file_name().to_str()?.strip_suffix(".sav")?.to_string())).filter(|n| name(n)).collect();
    all.sort_unstable_by(|a, b| b.cmp(a));
    all
}
pub fn read(save: &Path, name: &str) -> io::Result<Vec<u8>> { fs::read(folder(save).join(format!("{name}.sav"))) }

/// Copies the file as it is now, before it changes. `playing`: not if there is a recent copy.
pub fn keep(save: &Path, playing: bool) -> io::Result<()> {
    let recent = |n: &String| fs::metadata(folder(save).join(format!("{n}.sav"))).and_then(|m| m.modified()).is_ok_and(|t| SystemTime::now().duration_since(t).is_ok_and(|d| d < PAUSE));
    let last = list(save).into_iter().next();
    if playing && last.as_ref().is_some_and(recent) { return Ok(()) }
    let data = match fs::read(save) { Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()), d => d? };
    // Nothing saved in the game yet, or nothing new
    if data.iter().all(|b| *b == data[0]) || last.is_some_and(|n| read(save, &n).is_ok_and(|d| d == data)) { return Ok(()) }
    fs::create_dir_all(folder(save))?;
    crate::frontend::write_save(&folder(save).join(format!("{}.sav", crate::cart::stamp())), &data)?;
    let all = list(save);
    for n in old(&all) { fs::remove_file(folder(save).join(format!("{n}.sav")))? }
    Ok(())
}

/// Those to remove, from a list with the newest first.
fn old(all: &[String]) -> Vec<&String> {
    let mut days = Vec::new();
    all.iter().skip(LAST).filter(|n| {
        let seen = days.contains(&&n[..10]);
        if !seen { days.push(&n[..10]) }
        seen || days.len() > DAYS
    }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copies_are_made_only_when_useful_and_come_back() {
        let dir = std::env::temp_dir().join(format!("gbasr-copies-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let save = dir.join("Game v1.2 (Europe).sav");
        keep(&save, false).unwrap(); // no save yet
        fs::write(&save, [0xFF; 64]).unwrap();
        keep(&save, false).unwrap(); // an empty one
        assert!(list(&save).is_empty());
        fs::write(&save, b"one").unwrap();
        keep(&save, true).unwrap();
        keep(&save, false).unwrap(); // the same
        fs::write(&save, b"two").unwrap();
        keep(&save, true).unwrap(); // too soon
        let all = list(&save);
        assert_eq!((all.len(), read(&save, &all[0]).unwrap()), (1, b"one".to_vec()));
        // Another file of the player is not a copy
        fs::write(folder(&save).join("mine.sav"), b"x").unwrap();
        assert_eq!(list(&save), all);
        fs::remove_dir_all(&dir).unwrap();
        let all: Vec<String> = (0..40).rev().flat_map(|d| [20, 10].map(|h| format!("2026-{:02}-{:02} {h}h00m00", 1 + d / 28, 1 + d % 28))).collect();
        let gone = old(&all);
        // 5 days whole, then one for each of 20 days
        assert_eq!(all.len() - gone.len(), 10 + 20);
        assert!(!gone.contains(&&all[0]) && !gone.contains(&&all[10]) && gone.contains(&&all[11]) && gone.contains(&&all[79]));
    }
}
