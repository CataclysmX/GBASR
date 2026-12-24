//! Connection to the meeting server (`server/`, which describes the messages): gives this player a friend code, and links to
//! the ones who type it. Without a server, the direct connection of `net.rs` still works.
use gbasr_server::{seal::{self, Way}, LETTERS, MAGIC};
use std::{io::{Error, ErrorKind, Read, Result, Write}, net::{Shutdown, TcpStream, ToSocketAddrs}, sync::{mpsc::{channel, Receiver, Sender}, Arc, Mutex}, thread, time::{Duration, Instant}};

pub const SERVER: &str = "127.0.0.1:47421";

/// Address of the server and its key, remembered from the first time: another one that takes its place is refused.
pub type Known = Arc<Mutex<String>>;
fn check(known: &Known, server: &str, key: &[u8]) -> Result<()> {
    let now = format!("{server} {}", key.iter().map(|b| format!("{b:02x}")).collect::<String>());
    let mut k = known.lock().unwrap();
    if k.split(' ').next() == Some(server) && *k != now { return Err(Error::other("Le serveur a changé de clé\n(voir README).")) }
    *k = now;
    Ok(())
}

/// The friend code in what the player typed, if it is one and not an address.
pub fn code(typed: &str) -> Option<[u8; 6]> {
    let c: Vec<u8> = typed.bytes().filter(|c| *c != b'-').map(|c| c.to_ascii_uppercase()).collect();
    c.try_into().ok().filter(|c: &[u8; 6]| c.iter().all(|c| LETTERS.contains(c)))
}

fn open(server: &str, known: &Known, what: &[u8]) -> Result<Way> {
    let mut last = Error::from(ErrorKind::NotFound);
    for a in server.to_socket_addrs()? {
        match TcpStream::connect_timeout(&a, Duration::from_secs(4)) {
            Ok(mut s) => {
                s.set_read_timeout(Some(Duration::from_secs(20)))?;
                s.set_write_timeout(Some(Duration::from_secs(1)))?;
                s.write_all(MAGIC)?;
                let (mut way, key) = seal::to_server(Way::plain(s)?, MAGIC)?;
                check(known, server, &key)?;
                way.w.write_all(what)?;
                return Ok(way);
            }
            Err(e) => last = e,
        }
    }
    Err(last)
}
fn answer(s: &mut Way) -> Result<u8> { let mut b = [0]; s.r.read_exact(&mut b)?; Ok(b[0]) }

/// A way to the host who has this code.
pub fn join(server: &str, known: &Known, code: [u8; 6]) -> Result<Way> {
    let mut s = open(server, known, &[b"J", &code[..]].concat()).map_err(|e| if e.kind() == ErrorKind::Other { e } else { Error::other("Serveur injoignable.") })?;
    match answer(&mut s)? {
        1 => Ok(s),
        0 => Err(Error::other("Aucune partie avec\nce code.")),
        _ => Err(Error::other("L'hôte ne répond pas.")),
    }
}

#[derive(Default)]
struct Now { state: Vec<u8>, stream: Option<(Box<dyn Write + Send>, TcpStream)>, code: Option<String>, failed: Option<String>, over: bool }

/// Presence of this player on the server, until it is dropped. It connects again by itself, with another code.
pub struct Lobby { now: Arc<Mutex<Now>>, guests: Receiver<Way>, told: Instant }

impl Lobby {
    pub fn new(server: String, known: Known, state: Vec<u8>) -> Lobby {
        let now = Arc::new(Mutex::new(Now { state, ..Now::default() }));
        let (to, guests) = channel();
        let shared = now.clone();
        thread::spawn(move || loop {
            let why = stay(&server, &known, &shared, &to).err().filter(|e| e.kind() == ErrorKind::Other).map_or("Serveur injoignable".into(), |e| e.to_string());
            let over = { let mut n = shared.lock().unwrap(); (n.stream, n.code, n.failed) = (None, None, Some(why)); n.over };
            if over { return }
            thread::sleep(Duration::from_secs(5));
            if shared.lock().unwrap().over { return }
        });
        Lobby { now, guests, told: Instant::now() }
    }
    /// What the others see. Nothing about who does not want to be seen, not even to the server.
    pub fn state(seen: bool, hosting: bool, players: usize, name: &str, game: &str) -> Vec<u8> {
        let mut b = vec![seen as u8 | (hosting as u8) << 1, players as u8];
        for t in [name, game] {
            let t: String = if seen { t.chars().take(80).collect() } else { String::new() };
            let t = &t.as_bytes()[..t.floor_char_boundary(255)];
            b.push(t.len() as u8);
            b.extend(t);
        }
        b
    }
    /// For each picture: tells what has changed, and gives those who typed the code.
    pub fn tick(&mut self, state: Vec<u8>) -> Vec<Way> {
        let mut n = self.now.lock().unwrap();
        if n.state != state || self.told.elapsed() > Duration::from_secs(5) {
            self.told = Instant::now();
            n.state = state;
            let Now { stream, state, .. } = &mut *n;
            if let Some((w, s)) = stream { if w.write_all(state).is_err() { let _ = s.shutdown(Shutdown::Both); } }
        }
        drop(n);
        self.guests.try_iter().collect()
    }
    /// For the player.
    pub fn text(&self) -> String {
        let n = self.now.lock().unwrap();
        match (&n.code, &n.failed) { (Some(c), _) => format!("Code ami : {c}"), (_, Some(why)) => why.lines().next().unwrap_or_default().into(), _ => "Serveur...".into() }
    }
}
impl Drop for Lobby {
    fn drop(&mut self) {
        let mut n = self.now.lock().unwrap();
        n.over = true;
        if let Some((_, s)) = &n.stream { let _ = s.shutdown(Shutdown::Both); }
    }
}

fn stay(server: &str, known: &Known, now: &Mutex<Now>, to: &Sender<Way>) -> Result<()> {
    let mut s = open(server, known, b"P")?;
    {
        let mut n = now.lock().unwrap();
        if n.over { return Ok(()) }
        s.w.write_all(&n.state)?;
        n.stream = Some((std::mem::replace(&mut s.w, Box::new(std::io::sink())), s.s.try_clone()?));
    }
    loop {
        match answer(&mut s)? {
            b'C' => {
                let mut c = [0; 6];
                s.r.read_exact(&mut c)?;
                let mut n = now.lock().unwrap();
                (n.code, n.failed) = (Some(String::from_utf8_lossy(&c).into_owned()), None);
            }
            b'G' => {
                let mut number = [0; 8];
                s.r.read_exact(&mut number)?;
                let (server, known, to) = (server.to_string(), known.clone(), to.clone());
                thread::spawn(move || {
                    let way = || { let mut s = open(&server, &known, &[b"A", &number[..]].concat())?; if answer(&mut s)? != 1 { return Err(ErrorKind::InvalidData.into()) } Ok::<_, Error>(s) };
                    if let Ok(s) = way() { let _ = to.send(s); }
                });
            }
            b'.' => {}
            _ => return Err(ErrorKind::InvalidData.into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_server_that_changes_its_key_is_refused() {
        let known = Known::default();
        assert!(check(&known, "a:1", &[1; 32]).is_ok() && check(&known, "a:1", &[1; 32]).is_ok());
        assert!(check(&known, "a:1", &[2; 32]).is_err() && check(&known, "a:1", &[1; 32]).is_ok());
        assert!(check(&known, "b:1", &[2; 32]).is_ok()); // another one, that the player chose
    }
    #[test]
    fn a_code_is_not_an_address() {
        assert_eq!(code("k7p-4qx"), Some(*b"K7P4QX"));
        for a in ["10.0.0.1", "K7P4Q", "K7P4Q0", "[::1]", "K7P4QXY"] { assert_eq!(code(a), None, "{a}") }
    }
}
