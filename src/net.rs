//! Direct connection between players: the messages of the link cable over TCP. The host gives each guest a number, and
//! hands on what each one sends. After the greeting, everything is encrypted (`server/src/seal.rs`). Everything that comes from the network is of a fixed size and checked.
use crate::{group::{Begin, Group, Info}, link::{Link, Message, PLAYERS}, lobby::{self, Known}, Gba};
use gbasr_server::seal::{self, Way};
use std::{collections::BTreeMap, io::{Read, Write}, net::{Shutdown, TcpListener, TcpStream, UdpSocket}, sync::mpsc::{channel, sync_channel, Receiver, Sender, SyncSender}, thread, time::{Duration, Instant}};

pub const PORT: u16 = 47_420;
/// The last byte changes with the messages, the one before says how the players are linked.
fn greeting(group: bool) -> [u8; 8] { [b'G', b'B', b'A', b'S', b'R', 0, group as u8, 3] }
const SILENCE: Duration = Duration::from_secs(10); // nothing for so long: the other one is gone
const PING: u8 = 0;

impl Message {
    fn write(&self) -> Vec<u8> {
        let (kind, round, from, words): (u8, u16, u8, Vec<u16>) = match self {
            Message::Word { round, from, word } => (1, *round, *from, vec![*word]),
            Message::Start { round, words } => (2, *round, 0, words.to_vec()),
            Message::Packet { round, from, packet } => (3, *round, *from, packet.to_vec()),
            Message::Row { round, row } => (4, *round, 0, row.concat()),
            Message::Leave { round, from } => (5, *round, *from, Vec::new()),
        };
        let mut b = vec![kind, round as u8, (round >> 8) as u8, from];
        for w in words { b.extend(w.to_le_bytes()) }
        b
    }
    fn read(kind: u8, s: &mut impl Read) -> std::io::Result<Message> {
        let mut head = [kind, 0, 0, 0];
        s.read_exact(&mut head[1..])?;
        let (round, from) = (u16::from_le_bytes([head[1], head[2]]), head[3]);
        let mut words = [0u16; 32];
        let n = match head[0] { 1 => 1, 2 => PLAYERS, 3 => 8, 4 => 32, 5 => 0, _ => return Err(std::io::ErrorKind::InvalidData.into()) };
        for w in &mut words[..n] { let mut b = [0; 2]; s.read_exact(&mut b)?; *w = u16::from_le_bytes(b) }
        Ok(match head[0] {
            1 => Message::Word { round, from, word: words[0] },
            2 => Message::Start { round, words: std::array::from_fn(|i| words[i]) },
            3 => Message::Packet { round, from, packet: std::array::from_fn(|i| words[i]) },
            4 => Message::Row { round, row: std::array::from_fn(|p| std::array::from_fn(|i| words[p * 8 + i])) },
            _ => Message::Leave { round, from },
        })
    }
}

type Exit = (Box<dyn Write + Send>, TcpStream);
enum Event { Ready(Exit, u8, u16), Got(Packet), Gone(String) }

struct Peer { key: u32, id: u8, info: Option<Info>, trip: u32, out: SyncSender<Vec<u8>>, stream: TcpStream }
impl Drop for Peer { fn drop(&mut self) { let _ = self.stream.shutdown(Shutdown::Both); } }

/// The connections of this player. Dropped, they close.
pub struct Net {
    listener: Option<TcpListener>, // the host only
    peers: Vec<Peer>,
    pending: usize,
    keys: u32,
    tell: Sender<(u32, Event)>,
    events: Receiver<(u32, Event)>,
    pinged: Instant,
    since: Instant,
    /// Every computer runs all the consoles, see `Group`.
    group: bool,
    delay: Option<u8>, // the game has begun
    checks: BTreeMap<u32, u64>,
    /// The host wants to begin.
    pub begin: bool,
    /// What to show to the player.
    pub status: String,
}

/// What travels: the words of the cable for the games that can wait, or what a `Group` needs.
#[derive(Clone, PartialEq, Debug)]
enum Packet { Link(Message), Info(Vec<u8>), Begin(Vec<u8>), Keys(u8, u16), Check(u32, u64), Probe(u32), Bye(u8) }
const OTHER_PROGRAM: u8 = 1;
const NO_GAME: u8 = 2;
const APART: u8 = 3;
impl Packet {
    fn write(&self) -> Vec<u8> {
        let blob = |kind: u8, d: &[u8]| [&[kind][..], &(d.len() as u32).to_le_bytes(), d].concat();
        match self {
            Packet::Link(m) => m.write(),
            Packet::Info(d) => blob(6, d),
            Packet::Begin(d) => blob(7, d),
            Packet::Keys(from, keys) => vec![8, *from, *keys as u8, (keys >> 8) as u8],
            Packet::Check(frame, hash) => [&[9][..], &frame.to_le_bytes(), &hash.to_le_bytes()].concat(),
            Packet::Probe(t) => [&[10][..], &t.to_le_bytes()].concat(),
            Packet::Bye(why) => vec![11, *why],
        }
    }
    /// The next one, or None for a sign of life.
    fn read(s: &mut impl Read) -> std::io::Result<Option<Packet>> {
        fn get<const N: usize>(s: &mut impl Read) -> std::io::Result<[u8; N]> { let mut b = [0; N]; s.read_exact(&mut b)?; Ok(b) }
        let [kind] = get(s)?;
        Ok(Some(match kind {
            PING => return Ok(None),
            6 | 7 => {
                let n = u32::from_le_bytes(get(s)?) as usize;
                if n > if kind == 6 { 0x20100 } else { PLAYERS * 0x20100 } { return Err(std::io::ErrorKind::InvalidData.into()) }
                let mut d = vec![0; n];
                s.read_exact(&mut d)?;
                if kind == 6 { Packet::Info(d) } else { Packet::Begin(d) }
            }
            8 => { let [from, a, b] = get(s)?; Packet::Keys(from, u16::from_le_bytes([a, b])) }
            9 => Packet::Check(u32::from_le_bytes(get(s)?), u64::from_le_bytes(get(s)?)),
            10 => Packet::Probe(u32::from_le_bytes(get(s)?)),
            11 => Packet::Bye(get::<1>(s)?[0]),
            _ => Packet::Link(Message::read(kind, s)?),
        }))
    }
}

/// Only these games have the kind of packets that can wait: Ruby, Sapphire, FireRed, LeafGreen, Emerald, in any language.
pub fn can(rom: &[u8]) -> bool { rom.get(0xAC..0xAF).is_some_and(|c| [b"AXV", b"AXP", b"BPR", b"BPG", b"BPE"].iter().any(|g| *g == c)) }

/// The address of this computer on its own network. Nothing is sent.
fn own_address() -> String {
    UdpSocket::bind("0.0.0.0:0").and_then(|s| { s.connect("192.0.2.1:9")?; s.local_addr() }).map_or("127.0.0.1".into(), |a| a.ip().to_string())
}

fn send(s: &mut impl Write, b: &[u8]) -> std::io::Result<()> { s.write_all(b) }
fn hello(s: &mut impl Read, group: bool) -> std::io::Result<()> {
    let mut b = [0; 8];
    s.read_exact(&mut b)?;
    let mine = greeting(group);
    if b[..6] != mine[..6] || b[7] != mine[7] { return Err(std::io::Error::other("Autre version du programme.")) }
    if b != mine { return Err(std::io::Error::other("L'hôte joue à autre chose.")) }
    Ok(())
}
fn listen(mut s: impl Read, key: u32, tell: &Sender<(u32, Event)>) -> std::io::Result<()> {
    loop { if let Some(m) = Packet::read(&mut s)? { if tell.send((key, Event::Got(m))).is_err() { return Ok(()) } } }
}

impl Net {
    fn new(listener: Option<TcpListener>, status: String, group: bool) -> Net {
        let (tell, events) = channel();
        Net { listener, peers: Vec::new(), pending: 0, keys: 0, tell, events, pinged: Instant::now(), since: Instant::now(), group, delay: None, checks: BTreeMap::new(), begin: false, status }
    }
    pub fn host(port: u16, g: &mut Gba) -> Result<Net, String> {
        // shortcut: on Windows « :: » refuses IPv4, so guests need IPv4 there; two listeners if somebody only has IPv6
        let l = TcpListener::bind((if cfg!(windows) { "0.0.0.0" } else { "::" }, port)).or_else(|_| TcpListener::bind(("0.0.0.0", port))).map_err(|e| format!("Port {port} : {e}"))?;
        l.set_nonblocking(true).map_err(|e| e.to_string())?;
        let group = !can(g.rom);
        if !group { g.plug(Some(Link::new(0))) }
        Ok(Net::new(Some(l), String::new(), group))
    }
    /// `address`: a name or an IP, with or without `:port`, or a friend code for this `server`.
    pub fn join(address: &str, server: &str, known: &Known, g: &Gba) -> Net {
        let group = !can(g.rom);
        let net = Net::new(None, "Connexion...".into(), group);
        let (tell, address, server, known) = (net.tell.clone(), address.trim().to_string(), server.to_string(), known.clone());
        thread::spawn(move || {
            let run = || -> std::io::Result<()> {
                use std::net::ToSocketAddrs;
                let talk = |mut s: Way| -> std::io::Result<()> {
                    s.s.set_read_timeout(Some(SILENCE))?;
                    send(&mut s.w, &greeting(group))?;
                    hello(&mut s.r, group)?;
                    let mut s = seal::to_player(s, &greeting(group), true)?;
                    let mut b = [0; 3];
                    s.r.read_exact(&mut b)?;
                    // Given up in the meantime
                    if tell.send((0, Event::Ready((s.w, s.s), b[0], u16::from_le_bytes([b[1], b[2]])))).is_err() { return Ok(()) }
                    listen(s.r, 0, &tell)
                };
                if let Some(c) = lobby::code(&address) { return talk(lobby::join(&server, &known, c)?) }
                let all: Vec<_> = address.to_socket_addrs().or_else(|_| (address.trim_matches(['[', ']']), PORT).to_socket_addrs()).map_err(|_| std::io::Error::other("Adresse introuvable."))?.collect();
                let mut last = std::io::Error::other("Adresse introuvable.");
                for a in all {
                    let s = match TcpStream::connect_timeout(&a, Duration::from_secs(5)) { Ok(s) => s, Err(e) => { last = e; continue } };
                    return talk(Way::plain(s)?);
                }
                Err(last)
            };
            use std::io::ErrorKind as K;
            let why = run().err().map_or(String::new(), |e| match e.kind() {
                K::ConnectionRefused => "Personne n'héberge ici.".into(),
                K::TimedOut | K::WouldBlock | K::HostUnreachable | K::NetworkUnreachable => "Pas de réponse.".into(),
                K::UnexpectedEof | K::ConnectionReset => "Refusé par l'hôte.".into(),
                _ => e.to_string(),
            });
            let _ = tell.send((0, Event::Gone(why)));
        });
        net
    }
    fn add(&mut self, key: u32, id: u8, (mut w, stream): Exit) -> std::io::Result<()> {
        stream.set_write_timeout(Some(SILENCE))?;
        let s = stream.try_clone()?;
        let (out, todo) = sync_channel::<Vec<u8>>(4096);
        thread::spawn(move || for b in todo { if send(&mut w, &b).is_err() { let _ = s.shutdown(Shutdown::Both); return } });
        self.peers.push(Peer { key, id, info: None, trip: u32::MAX, out, stream });
        Ok(())
    }
    fn accept(&mut self) {
        while let Some(Ok((s, _))) = self.listener.as_ref().map(|l| l.accept()) { if s.set_nonblocking(false).is_ok() { if let Ok(w) = Way::plain(s) { self.welcome(w) } } }
    }
    /// Somebody who wants to play here, through the port or the server.
    pub fn welcome(&mut self, mut s: Way) {
        if self.pending + self.peers.len() >= 8 { return }
        self.pending += 1;
        self.keys += 1;
        let (key, tell, group) = (self.keys, self.tell.clone(), self.group);
        thread::spawn(move || {
            let run = || -> std::io::Result<Way> {
                s.s.set_read_timeout(Some(SILENCE))?;
                // Whatever it plays, it gets an answer that says why
                let known = hello(&mut s.r, group);
                let _ = send(&mut s.w, &greeting(group));
                known?;
                seal::to_player(s, &greeting(group), false)
            };
            match run() {
                Ok(c) => { let _ = tell.send((key, Event::Ready((c.w, c.s), 0, 0))); let _ = listen(c.r, key, &tell); let _ = tell.send((key, Event::Gone(String::new()))); }
                Err(_) => { let _ = tell.send((key, Event::Gone("refused".into()))); }
            }
        });
    }

    pub fn count(&self) -> usize { self.peers.len() + 1 }
    /// Somebody can still come.
    pub fn open(&self) -> bool { self.listener.is_some() && self.delay.is_none() && self.count() < PLAYERS }
    /// Hands on what has come and what must leave. False once the connection is over; `status` says why.
    pub fn exchange(&mut self, g: &mut Gba) -> bool {
        let host = self.listener.is_some();
        self.accept();
        while let Ok((key, e)) = self.events.try_recv() {
            match e {
                Event::Ready(s, id, round) if !host => {
                    if id == 0 || id as usize >= PLAYERS { self.status = "La partie est déjà complète.".into(); return false }
                    if self.group {
                        if self.add(key, 0, s).is_err() { return false }
                        self.tell_all(&Packet::Info(Info::new(g).write()), 0);
                        self.status = "Connecté.\nL'hôte va lancer la partie.".into();
                        continue;
                    }
                    let mut l = Link::new(id as usize);
                    l.set_round(round);
                    if self.add(key, 0, s).is_err() { return false }
                    g.plug(Some(l));
                    self.status = format!("Connecté, joueur {}", id + 1);
                }
                Event::Ready(mut s, ..) => {
                    self.pending -= 1;
                    let id = (1..PLAYERS as u8).find(|i| self.delay.is_none() && self.peers.iter().all(|p| p.id != *i)).unwrap_or(0);
                    let mut b = vec![id];
                    b.extend(g.link.as_ref().map_or(0, |l| l.round()).to_le_bytes());
                    for m in g.link.iter().flat_map(|l| l.known()) { b.extend(m.write()) }
                    let _ = s.1.set_write_timeout(Some(SILENCE));
                    if send(&mut s.0, &b).is_err() || id == 0 { let _ = s.1.shutdown(Shutdown::Both); continue }
                    let _ = self.add(key, id, s);
                }
                Event::Got(p) => {
                    let m = match p {
                        Packet::Link(m) if !self.group => m,
                        p if self.group => { if self.got(key, p, g) { continue } return false }
                        _ => continue,
                    };
                    let Some(l) = &mut g.link else { continue };
                    if !host { l.inbox.push_back(m); continue }
                    // Whatever it says, a guest only speaks for itself
                    let Some(id) = self.peers.iter().find(|p| p.key == key).map(|p| p.id) else { continue };
                    l.inbox.push_back(match m {
                        Message::Word { round, word, .. } => Message::Word { round, from: id, word },
                        Message::Packet { round, packet, .. } => Message::Packet { round, from: id, packet },
                        Message::Leave { round, .. } => Message::Leave { round, from: id },
                        _ => continue,
                    });
                }
                Event::Gone(why) if !host => {
                    self.status = if why.is_empty() || !self.peers.is_empty() { "Connexion perdue.".into() } else { why };
                    g.plug(None);
                    return false;
                }
                Event::Gone(_) => match self.peers.iter().position(|p| p.key == key) {
                    Some(i) => {
                        let p = self.peers.remove(i);
                        if let Some(l) = &mut g.link { l.gone(p.id) }
                        if let (Some(r), Some(d)) = (&mut g.group, self.delay) { r.leave(p.id, d) }
                        if self.delay.is_some() && self.peers.is_empty() { self.status = "Plus personne : partie finie.".into(); return false }
                    }
                    None => self.pending = self.pending.saturating_sub(1),
                },
            }
        }
        if let Some(l) = &mut g.link {
            for m in l.outbox.drain(..) { for p in &self.peers { if p.out.try_send(m.write()).is_err() { let _ = p.stream.shutdown(Shutdown::Both); } } }
        }
        if self.pinged.elapsed() > Duration::from_secs(2) {
            self.pinged = Instant::now();
            for p in &self.peers { let _ = p.out.try_send(vec![PING]); }
            if self.group && host { self.tell_all(&Packet::Probe(self.since.elapsed().as_millis() as u32), 0) }
        }
        if self.group { if let Err(e) = self.start(g) { self.status = e; return false } }
        if let Some(r) = &self.delay { self.status = format!("Partie en cours\nRetard des touches: {r} images") }
        else if let Some(l) = &self.listener {
            let port = l.local_addr().map_or(PORT, |a| a.port());
            self.status = format!("{} joueur{} connecté{}\nIci : {}:{port}", self.peers.len() + 1, if self.peers.is_empty() { "" } else { "s" }, if self.peers.is_empty() { "" } else { "s" }, own_address());
        }
        true
    }
}

/// With a `Group`.
impl Net {
    fn tell_all(&self, p: &Packet, except: u32) {
        let b = p.write();
        // The key of the only peer of a guest is 0 too
        for p in self.peers.iter().filter(|p| except == 0 || p.key != except) { if p.out.try_send(b.clone()).is_err() { let _ = p.stream.shutdown(Shutdown::Both); } }
    }
    /// False: the connection is over.
    fn got(&mut self, key: u32, p: Packet, g: &mut Gba) -> bool {
        let host = self.listener.is_some();
        let Some(at) = self.peers.iter().position(|p| p.key == key) else { return true };
        match p {
            Packet::Info(d) if host && self.delay.is_none() => {
                let mine = Info::new(g).engine;
                match Info::from(&d) {
                    Some(i) if i.engine == mine => self.peers[at].info = Some(i),
                    _ => { let _ = self.peers[at].out.try_send(Packet::Bye(OTHER_PROGRAM).write()); }
                }
            }
            Packet::Begin(d) if !host && self.delay.is_none() => {
                let Some((b, me)) = d.split_last().and_then(|(me, d)| Some((Begin::from(d)?, *me))) else { return false };
                if let Err(e) = Group::start(g, me as usize, &b) {
                    self.tell_all(&Packet::Bye(NO_GAME), 0);
                    self.status = e;
                    thread::sleep(Duration::from_millis(100)); // time for the message to leave
                    return false;
                }
                self.delay = Some(b.delay);
            }
            Packet::Keys(from, keys) => {
                let from = if host { self.peers[at].id } else { from };
                let Some(r) = &mut g.group else { return true };
                if !r.receive(from, keys) { let _ = self.peers[at].stream.shutdown(Shutdown::Both); return host }
                if host { self.tell_all(&Packet::Keys(from, keys), key) }
            }
            Packet::Check(frame, hash) if host => return self.check(frame, hash),
            Packet::Probe(t) if host => { let p = &mut self.peers[at]; p.trip = p.trip.min((self.since.elapsed().as_millis() as u32).saturating_sub(t)) }
            Packet::Probe(t) => self.tell_all(&Packet::Probe(t), 0),
            Packet::Bye(why) if !host => {
                self.status = match why { OTHER_PROGRAM => "L'hôte a une autre version\ndu programme.", APART => "Les PC ne sont plus\nd'accord : partie arrêtée.", _ => "Refusé par l'hôte." }.into();
                return false;
            }
            Packet::Bye(NO_GAME) if self.delay.is_some() => {} // it leaves by itself
            _ => {}
        }
        true
    }
    /// The same summary must come from everybody.
    fn check(&mut self, frame: u32, hash: u64) -> bool {
        while self.checks.len() > 30 { self.checks.pop_first(); }
        if *self.checks.entry(frame).or_insert(hash) == hash { return true }
        self.tell_all(&Packet::Bye(APART), 0);
        thread::sleep(Duration::from_millis(100));
        self.status = "Les PC ne sont plus\nd'accord : partie arrêtée.".into();
        false
    }
    /// The host begins when asked to; then everybody sends its keys.
    fn start(&mut self, g: &mut Gba) -> Result<(), String> {
        if self.listener.is_some() && self.delay.is_none() && self.begin && !self.peers.is_empty() && self.peers.iter().all(|p| p.info.is_some() && p.trip != u32::MAX) {
            let mut trips: Vec<u32> = self.peers.iter().map(|p| p.trip).collect();
            trips.sort_unstable();
            // The way between the two farthest players: half of the trip of each, through the host; and a margin
            let way = trips.iter().rev().take(2).sum::<u32>() / 2;
            let delay = (way.div_ceil(17) + 2).min(30) as u8;
            let players = std::iter::once(Info::new(g)).chain(self.peers.iter().map(|p| p.info.clone().unwrap())).collect();
            let b = Begin { delay, clock: g.clock.shown(), players };
            Group::start(g, 0, &b)?;
            for (i, p) in self.peers.iter_mut().enumerate() {
                p.id = i as u8 + 1; // somebody may have left
                let _ = p.out.try_send(Packet::Begin([&b.write()[..], &[p.id]].concat()).write());
            }
            self.delay = Some(delay);
        }
        self.flush(g).then_some(()).ok_or_else(|| self.status.clone())
    }
    /// Sends the keys of the last frames at once. False when the computers no longer agree.
    pub fn flush(&mut self, g: &mut Gba) -> bool {
        let Some(r) = &mut g.group else { return true };
        let (keys, check) = (std::mem::take(&mut r.outbox), r.check.take());
        for (id, k) in keys { self.tell_all(&Packet::Keys(id, k), 0) }
        match check {
            Some((frame, hash)) if self.listener.is_some() => self.check(frame, hash),
            Some((frame, hash)) => { self.tell_all(&Packet::Check(frame, hash), 0); true }
            None => true,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wait(all: &mut [(Net, Gba)], until: impl Fn(&[(Net, Gba)]) -> bool) {
        for _ in 0..500 {
            for (n, g) in all.iter_mut() { n.exchange(g); if let Some(l) = &mut g.link { l.receive() } }
            if until(all) { return }
            thread::sleep(Duration::from_millis(5));
        }
        panic!("nothing after 2.5 s");
    }

    #[test]
    fn a_friend_code_leads_to_the_host_through_the_server() {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let server = l.local_addr().unwrap().to_string();
        thread::spawn(move || gbasr_server::serve(l, seal::keys().0));
        let known = Known::default();
        let mut rom = vec![0; 0x200];
        rom[0xAC..0xB0].copy_from_slice(b"BPRF");
        let rom: &'static [u8] = rom.leak();
        let mut g = Gba::new(rom, &[]);
        let host = Net::host(0, &mut g).unwrap();
        let state = |seen| lobby::Lobby::state(seen, true, 1, "Ari", "Rouge Feu");
        assert_eq!(state(false), [2, 1, 0, 0]);
        let mut lobby = lobby::Lobby::new(server.clone(), known.clone(), state(true));
        let code = (0..1000).find_map(|_| { thread::sleep(Duration::from_millis(10)); lobby.text().strip_prefix("Code ami : ").map(String::from) }).unwrap_or_else(|| panic!("{}", lobby.text()));
        let mut all = vec![(host, g)];
        for code in [&code, "222222"] { all.push((Net::join(code, &server, &known, &all[0].1), Gba::new(rom, &[]))) }
        for _ in 0..2000 {
            for s in lobby.tick(state(true)) { all[0].0.welcome(s) }
            for (n, g) in &mut all { n.exchange(g); }
            if all[1].1.link.is_some() && all[2].0.status.starts_with("Aucune partie") { return }
            thread::sleep(Duration::from_millis(5));
        }
        panic!("{:?}", all.iter().map(|a| &a.0.status).collect::<Vec<_>>());
    }
    #[test]
    fn players_meet_and_a_stranger_does_no_harm() {
        for m in [Message::Word { round: 700, from: 2, word: 0xB9A0 }, Message::Start { round: 1, words: [1, 2, 3, 4] }, Message::Packet { round: 2, from: 1, packet: [9; 8] },
            Message::Row { round: 3, row: [[1; 8], [2; 8], [3; 8], [4; 8]] }, Message::Leave { round: 4, from: 3 }] {
            assert_eq!(Packet::read(&mut &m.write()[..]).unwrap(), Some(Packet::Link(m)));
        }
        let mut rom = vec![0; 0x200];
        rom[0xAC..0xB0].copy_from_slice(b"BPRF");
        let rom: &'static [u8] = rom.leak();
        let mut g = Gba::new(rom, &[]);
        let host = Net::host(0, &mut g).unwrap();
        let port = host.listener.as_ref().unwrap().local_addr().unwrap().port();
        g.link.as_mut().unwrap().set(Some(0xB9A0), 0);
        let mut all = vec![(host, g)];
        let mut stranger = TcpStream::connect(("127.0.0.1", port)).unwrap();
        stranger.write_all(b"GET / HTTP/1.1\r\n\r\n").unwrap();
        for _ in 0..2 { all.push((Net::join(&format!("127.0.0.1:{port}"), "", &Known::default(), &all[0].1), Gba::new(rom, &[]))) }
        // The guests learn what the host already shows, and what the other guest shows
        wait(&mut all, |a| a[0].0.peers.len() == 2 && a[1..].iter().all(|x| x.1.link.as_ref().is_some_and(|l| l.known().len() == 1)));
        assert_eq!(all[0].0.pending, 0);
        all[1].1.link.as_mut().unwrap().set(Some(0xB9A1), 0);
        wait(&mut all, |a| a[2].1.link.as_ref().unwrap().known().len() == 2);
        // One leaves: the others are told
        all.remove(1);
        wait(&mut all, |a| a.iter().all(|x| x.1.link.as_ref().unwrap().known().len() == 1) && a[0].0.peers.len() == 1);
        all.remove(0);
        for _ in 0..500 { let (n, g) = &mut all[0]; if !n.exchange(g) { break } thread::sleep(Duration::from_millis(5)) }
        assert_eq!((all[0].0.status.as_str(), all[0].1.link.is_some()), ("Connexion perdue.", false));
    }
}
