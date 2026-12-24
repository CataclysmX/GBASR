use std::{fs, io::Write, net::TcpListener, path::PathBuf};

/// The key of this server, made the first time. Players remember it: without it, they refuse to come back.
fn key() -> std::io::Result<Vec<u8>> {
    let home = |v: &str| std::env::var_os(v).filter(|d| !d.is_empty()).map(PathBuf::from);
    let dir = home("XDG_DATA_HOME").or_else(|| home("APPDATA")).or_else(|| home("HOME").map(|h| h.join(".local/share"))).unwrap_or_default().join("gbasr-server");
    let path = dir.join("key");
    match fs::read(&path) {
        Ok(k) if k.len() == 32 => return Ok(k),
        Ok(_) => return Err(std::io::Error::other(format!("{} : clé abîmée", path.display()))),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    fs::create_dir_all(&dir)?;
    let (private, _) = gbasr_server::seal::keys();
    let mut o = fs::OpenOptions::new();
    o.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
    o.open(&path)?.write_all(&private)?;
    Ok(private)
}

fn main() {
    // Only this computer unless told otherwise
    let at = std::env::args().nth(1).unwrap_or(format!("127.0.0.1:{}", gbasr_server::PORT));
    let fail = |e: std::io::Error| -> ! { eprintln!("{at} : {e}"); std::process::exit(1) };
    let l = TcpListener::bind(&at).unwrap_or_else(|e| fail(e));
    let key = key().unwrap_or_else(|e| fail(e));
    println!("Page des joueurs : http://{at}/");
    gbasr_server::serve(l, key)
}
