//! Meeting point of the players. Each game that is online keeps a connection here and gets a friend code, new each time. Who
//! types the code of a host is linked to it through here: no port to open, and nobody learns the address of anybody.
//! The same port gives the web page that lists the players who want to be seen. No address is ever written or shown.
//!
//! After `MAGIC` everything is encrypted, see `seal.rs`; then one byte says what the connection is for:
//!   P              a player: then `State`s, one at least every 20 s. Receives C + its code, G + a number for each guest, or a dot
//!   J + code       a guest. Receives 1 then the host, or 0 (nobody hosts with this code), or 2 (the host did not answer)
//!   A + number     the host, for the guest of this number. Receives 1, then the guest
pub mod seal;
use seal::Way;
use std::{collections::{hash_map::RandomState, HashMap}, hash::{BuildHasher, Hasher}, io::{Error, ErrorKind, Read, Result, Write},
    net::{IpAddr, Shutdown, TcpListener, TcpStream}, sync::{atomic::{AtomicUsize, Ordering}, mpsc::{sync_channel, RecvTimeoutError, SyncSender}, Arc, Mutex}, thread, time::{Duration, Instant}};

pub const PORT: u16 = 47_421;
/// The last byte changes with the messages.
pub const MAGIC: &[u8; 8] = b"GBASR\0S\x02";
/// Without those that look alike.
pub const LETTERS: &[u8; 31] = b"23456789ABCDEFGHJKLMNPQRSTUVWXYZ".first_chunk().unwrap();
type Code = [u8; 6];

const SILENCE: Duration = Duration::from_secs(20);
// shortcut: two threads for each connection, enough for some hundreds of players; beyond, an async server
const MOST: usize = 1000;
const MOST_EACH: u32 = 32; // from one address: a family, or a shared connection

#[derive(Clone, Default)]
struct State { visible: bool, hosting: bool, players: u8, name: String, game: String }

struct Player { state: State, tell: SyncSender<Vec<u8>> }

#[derive(Default)]
struct Shared {
    players: Mutex<HashMap<Code, Player>>,
    /// Guests whose host has been told.
    waiting: Mutex<HashMap<u64, SyncSender<(Client, Way)>>>,
    /// Private.
    key: Vec<u8>,
    addresses: Mutex<HashMap<IpAddr, u32>>,
    count: AtomicUsize,
}

/// A connection, counted until it is dropped.
struct Client { s: TcpStream, ip: IpAddr, all: Arc<Shared> }
impl Client {
    fn new(s: TcpStream, all: &Arc<Shared>) -> Option<Client> {
        let ip = s.peer_addr().ok()?.ip();
        let mut a = all.addresses.lock().unwrap();
        let n = a.entry(ip).or_insert(0);
        if *n >= MOST_EACH || all.count.load(Ordering::Relaxed) >= MOST { return None }
        *n += 1;
        all.count.fetch_add(1, Ordering::Relaxed);
        Some(Client { s, ip, all: all.clone() })
    }
}
impl Drop for Client {
    fn drop(&mut self) {
        let _ = self.s.shutdown(Shutdown::Both);
        let mut a = self.all.addresses.lock().unwrap();
        if let Some(n) = a.get_mut(&self.ip) { *n -= 1; if *n == 0 { a.remove(&self.ip); } }
        self.all.count.fetch_sub(1, Ordering::Relaxed);
    }
}

/// Nobody can guess it: the keys of `RandomState` come from the system.
fn random() -> u64 { RandomState::new().build_hasher().finish() }

fn get<const N: usize>(s: &mut impl Read) -> Result<[u8; N]> { let mut b = [0; N]; s.read_exact(&mut b)?; Ok(b) }
/// A text of at most `most` letters, on one line.
fn text(s: &mut impl Read, most: usize) -> Result<String> {
    let mut b = vec![0; get::<1>(s)?[0] as usize];
    s.read_exact(&mut b)?;
    Ok(String::from_utf8_lossy(&b).chars().filter(|c| !c.is_control() && !matches!(c, '\u{200B}'..='\u{200F}' | '\u{2028}'..='\u{202E}' | '\u{2066}'..='\u{2069}')).take(most).collect())
}

/// Answers forever.
pub fn serve(l: TcpListener, key: Vec<u8>) {
    let all = Arc::new(Shared { key, ..Shared::default() });
    loop {
        // Too many open files, or a connection that is already gone
        let Ok((s, _)) = l.accept() else { thread::sleep(Duration::from_millis(50)); continue };
        let Some(c) = Client::new(s, &all) else { continue };
        let all = all.clone();
        let _ = thread::Builder::new().stack_size(256 << 10).spawn(move || { let _ = answer(c, &all); });
    }
}

fn answer(mut c: Client, all: &Shared) -> Result<()> {
    c.s.set_read_timeout(Some(SILENCE))?;
    c.s.set_write_timeout(Some(SILENCE))?;
    c.s.set_nodelay(true)?;
    let first = get::<8>(&mut c.s)?;
    if &first != MAGIC { return page(c, &first, all) }
    let mut way = seal::to_client(Way::plain(c.s.try_clone()?)?, MAGIC, &all.key)?;
    match get::<1>(&mut way.r)?[0] {
        b'P' => player(way, all),
        b'J' => guest(way, all),
        b'A' => {
            let to = all.waiting.lock().unwrap().remove(&u64::from_le_bytes(get(&mut way.r)?));
            if let Some(to) = to { let _ = to.try_send((c, way)); }
            Ok(())
        }
        _ => Err(ErrorKind::InvalidData.into()),
    }
}

fn player(mut way: Way, all: &Shared) -> Result<()> {
    let (tell, told) = sync_channel::<Vec<u8>>(8);
    let state = read_state(&mut way.r)?;
    let code = {
        let mut players = all.players.lock().unwrap();
        let code = loop {
            let mut r = random();
            let code: Code = std::array::from_fn(|_| { let l = LETTERS[(r % 31) as usize]; r /= 31; l });
            if !players.contains_key(&code) { break code }
        };
        let _ = tell.try_send([b"C", &code[..]].concat());
        players.insert(code, Player { state, tell });
        code
    };
    let (mut out, s) = (way.w, way.s);
    thread::spawn(move || loop {
        let b = match told.recv_timeout(Duration::from_secs(5)) { Ok(b) => b, Err(RecvTimeoutError::Timeout) => b".".to_vec(), Err(_) => return };
        if out.write_all(&b).is_err() { let _ = s.shutdown(Shutdown::Both); return }
    });
    while let Ok(state) = read_state(&mut way.r) {
        if let Some(p) = all.players.lock().unwrap().get_mut(&code) { p.state = state }
        thread::sleep(Duration::from_millis(50)); // no hurry, whatever it sends
    }
    all.players.lock().unwrap().remove(&code);
    Ok(())
}
fn read_state(s: &mut impl Read) -> Result<State> {
    let [flags, players] = get(s)?;
    Ok(State { visible: flags & 1 != 0, hosting: flags & 2 != 0, players: players.clamp(1, 4), name: text(s, 16)?, game: text(s, 80)? })
}

fn guest(mut way: Way, all: &Shared) -> Result<()> {
    let code: Code = get(&mut way.r)?;
    let tell = all.players.lock().unwrap().get(&code).filter(|p| p.state.hosting).map(|p| p.tell.clone());
    let Some(tell) = tell else {
        thread::sleep(Duration::from_secs(1)); // trying them all would take years
        return way.w.write_all(&[0]);
    };
    let (number, (to, host)) = (random(), sync_channel(1));
    all.waiting.lock().unwrap().insert(number, to);
    let _ = tell.try_send([b"G", &number.to_le_bytes()[..]].concat());
    let host = host.recv_timeout(Duration::from_secs(8));
    all.waiting.lock().unwrap().remove(&number);
    let Ok((_counted, mut host)) = host else { return way.w.write_all(&[2]) };
    host.w.write_all(&[1])?;
    way.w.write_all(&[1])?;
    let ends = [way.s.try_clone()?, host.s.try_clone()?];
    let back = thread::spawn(move || relay(way.r, host.w, ends));
    relay(host.r, way.w, [way.s, host.s]);
    let _ = back.join();
    Ok(())
}

/// Hands on what comes until one side is gone. A game says something every 2 s.
fn relay(mut from: impl Read, mut to: impl Write, ends: [TcpStream; 2]) {
    let (since, mut total) = (Instant::now(), 0u64);
    let mut b = [0; 16 << 10];
    while let Ok(n @ 1..) = from.read(&mut b) {
        if to.write_all(&b[..n]).is_err() { break }
        total += n as u64;
        // The saves at the beginning, then a few keys: this is not for sending films
        while total > (8 << 20) + since.elapsed().as_millis() as u64 * 100 { thread::sleep(Duration::from_millis(100)) }
    }
    for s in ends { let _ = s.shutdown(Shutdown::Both); }
}

fn quoted(s: &str) -> String {
    let mut o = String::from('"');
    for c in s.chars() { match c { '"' | '\\' => o.extend(['\\', c]), c if (c as u32) < 32 => {} c => o.push(c) } }
    o + "\""
}
fn list(all: &Shared) -> String {
    let players = all.players.lock().unwrap();
    let mut seen: Vec<_> = players.iter().filter(|(_, p)| p.state.visible).collect();
    seen.sort_by_key(|(code, p)| (!p.state.hosting, p.state.name.to_lowercase(), **code));
    let one = |(code, p): &(&Code, &Player)| format!("{{\"name\":{},\"game\":{},\"hosting\":{},\"players\":{},\"code\":{}}}", quoted(&p.state.name), quoted(&p.state.game),
        p.state.hosting, p.state.players, if p.state.hosting { quoted(&String::from_utf8_lossy(&code[..])) } else { "null".into() });
    format!("[{}]", seen.iter().map(one).collect::<Vec<_>>().join(","))
}
fn page(mut c: Client, first: &[u8], all: &Shared) -> Result<()> {
    let (mut head, since) = (first.to_vec(), Instant::now());
    let mut b = [0; 1024];
    while !head.windows(4).any(|w| w == b"\r\n\r\n") {
        let n = c.s.read(&mut b)?;
        if n == 0 || head.len() > 16 << 10 || since.elapsed() > SILENCE { return Err(Error::from(ErrorKind::InvalidData)) }
        head.extend(&b[..n]);
    }
    let line = head.split(|b| *b == b'\r').next().unwrap_or(&[]);
    let mut words = line.split(|b| *b == b' ');
    let (status, kind, body) = match (words.next(), words.next().map(|w| w.split(|b| *b == b'?').next().unwrap())) {
        (Some(b"GET"), Some(b"/")) => ("200 OK", "text/html", include_str!("page.html").to_string()),
        (Some(b"GET"), Some(b"/players.json")) => ("200 OK", "application/json", list(all)),
        _ => ("404 Not Found", "text/plain", "404".into()),
    };
    write!(c.s, "HTTP/1.1 {status}\r\nContent-Type: {kind}; charset=utf-8\r\nContent-Length: {}\r\nCache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nReferrer-Policy: no-referrer\r\nContent-Security-Policy: default-src 'none'; style-src 'unsafe-inline'; script-src 'unsafe-inline'; connect-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'\r\nConnection: close\r\n\r\n{body}", body.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state(flags: u8, name: &str) -> Vec<u8> { [&[flags, 1, name.len() as u8][..], name.as_bytes(), &[4], b"Kart"].concat() }

    #[test]
    fn a_guest_finds_its_host_and_only_who_wants_is_listed() {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let at = l.local_addr().unwrap();
        let (private, public) = seal::keys();
        thread::spawn(move || serve(l, private));
        let open = |b: &[u8]| { let mut s = TcpStream::connect(at).unwrap(); s.set_read_timeout(Some(Duration::from_secs(12))).unwrap(); s.write_all(MAGIC).unwrap(); let (mut w, key) = seal::to_server(Way::plain(s).unwrap(), MAGIC).unwrap(); assert_eq!(key, public); w.w.write_all(b).unwrap(); w };
        let read = |path: &str| { let mut s = TcpStream::connect(at).unwrap(); write!(s, "GET {path} HTTP/1.1\r\nHost: x\r\n\r\n").unwrap(); let mut t = String::new(); s.read_to_string(&mut t).unwrap(); t };
        let mut host = open(&[b"P", &state(2, "Hidden")[..]].concat());
        let [c, code @ ..]: [u8; 7] = get(&mut host.r).unwrap();
        assert!(c == b'C' && code.iter().all(|c| LETTERS.contains(c)));
        let mut seen = open(&[b"P", &state(1, "<b>\"\n")[..]].concat());
        let _: [u8; 7] = get(&mut seen.r).unwrap();
        let all = read("/players.json");
        assert!(all.ends_with(r#"[{"name":"<b>\"","game":"Kart","hosting":false,"players":1,"code":null}]"#), "{all}");
        assert!(read("/").starts_with("HTTP/1.1 200") && read("/../etc/passwd").starts_with("HTTP/1.1 404"));
        // A code of nobody, and one of somebody who does not host
        assert_eq!(get::<1>(&mut open(b"J??????").r).unwrap(), [0]);

        let mut guest = open(&[b"J", &code[..]].concat());
        let [g, number @ ..]: [u8; 9] = get(&mut host.r).unwrap();
        assert_eq!(g, b'G');
        let mut way = open(&[b"A", &number[..]].concat());
        assert_eq!((get::<1>(&mut way.r).unwrap(), get::<1>(&mut guest.r).unwrap()), ([1], [1]));
        guest.w.write_all(b"hello").unwrap();
        way.w.write_all(b"yes").unwrap();
        assert_eq!((&get::<5>(&mut way.r).unwrap(), &get::<3>(&mut guest.r).unwrap()), (b"hello", b"yes"));
        // The same number does not work twice
        assert!(get::<1>(&mut open(&[b"A", &number[..]].concat()).r).is_err());
        guest.close();
        assert!(get::<1>(&mut way.r).is_err());
        // Shown once it wants to; gone once it leaves
        host.w.write_all(&state(3, "Shown")).unwrap();
        let until = |ok: &dyn Fn(&str) -> bool| (0..50).any(|_| { thread::sleep(Duration::from_millis(50)); ok(&read("/players.json")) });
        assert!(until(&|t| t.contains("Shown") && t.contains(std::str::from_utf8(&code).unwrap())));
        host.close();
        assert!(until(&|t| !t.contains("Shown")));
    }
}
