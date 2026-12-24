//! Direct connection between players: the messages of the link cable over TCP. The host gives each guest a number, and
//! hands on what each one sends. Everything that comes from the network is of a fixed size and checked.
use crate::{link::{Link, Message, PLAYERS}, Gba};
use std::{io::{Read, Write}, net::{Shutdown, TcpListener, TcpStream, UdpSocket}, sync::mpsc::{channel, sync_channel, Receiver, Sender, SyncSender}, thread, time::{Duration, Instant}};

pub const PORT: u16 = 47_420;
const HELLO: &[u8; 8] = b"GBASR\0\0\x01"; // the last byte changes with the messages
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
    /// The next message, or None for a sign of life.
    fn read(s: &mut impl Read) -> std::io::Result<Option<Message>> {
        let mut head = [0; 4];
        s.read_exact(&mut head[..1])?;
        if head[0] == PING { return Ok(None) }
        s.read_exact(&mut head[1..])?;
        let (round, from) = (u16::from_le_bytes([head[1], head[2]]), head[3]);
        let mut words = [0u16; 32];
        let n = match head[0] { 1 => 1, 2 => PLAYERS, 3 => 8, 4 => 32, 5 => 0, _ => return Err(std::io::ErrorKind::InvalidData.into()) };
        for w in &mut words[..n] { let mut b = [0; 2]; s.read_exact(&mut b)?; *w = u16::from_le_bytes(b) }
        Ok(Some(match head[0] {
            1 => Message::Word { round, from, word: words[0] },
            2 => Message::Start { round, words: std::array::from_fn(|i| words[i]) },
            3 => Message::Packet { round, from, packet: std::array::from_fn(|i| words[i]) },
            4 => Message::Row { round, row: std::array::from_fn(|p| std::array::from_fn(|i| words[p * 8 + i])) },
            _ => Message::Leave { round, from },
        }))
    }
}

enum Event { Ready(TcpStream, u8, u16), Got(Message), Gone(String) }

struct Peer { key: u32, id: u8, out: SyncSender<Vec<u8>>, stream: TcpStream }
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
    /// What to show to the player.
    pub status: String,
}

/// Only these games have the kind of packets that can wait: Ruby, Sapphire, FireRed, LeafGreen, Emerald, in any language.
pub fn can(rom: &[u8]) -> bool { rom.get(0xAC..0xAF).is_some_and(|c| [b"AXV", b"AXP", b"BPR", b"BPG", b"BPE"].iter().any(|g| *g == c)) }

/// The address of this computer on its own network. Nothing is sent.
fn own_address() -> String {
    UdpSocket::bind("0.0.0.0:0").and_then(|s| { s.connect("192.0.2.1:9")?; s.local_addr() }).map_or("127.0.0.1".into(), |a| a.ip().to_string())
}

fn send(s: &mut TcpStream, b: &[u8]) -> std::io::Result<()> { s.write_all(b) }
fn hello(s: &mut TcpStream) -> std::io::Result<()> {
    let mut b = [0; 8];
    s.read_exact(&mut b)?;
    if &b != HELLO { return Err(std::io::Error::other("Autre version du programme.")) }
    Ok(())
}
fn listen(mut s: TcpStream, key: u32, tell: &Sender<(u32, Event)>) -> std::io::Result<()> {
    loop { if let Some(m) = Message::read(&mut s)? { if tell.send((key, Event::Got(m))).is_err() { return Ok(()) } } }
}

impl Net {
    fn new(listener: Option<TcpListener>, status: String) -> Net {
        let (tell, events) = channel();
        Net { listener, peers: Vec::new(), pending: 0, keys: 0, tell, events, pinged: Instant::now(), status }
    }
    pub fn host(port: u16, g: &mut Gba) -> Result<Net, String> {
        let l = TcpListener::bind(("::", port)).or_else(|_| TcpListener::bind(("0.0.0.0", port))).map_err(|e| format!("Port {port} : {e}"))?;
        l.set_nonblocking(true).map_err(|e| e.to_string())?;
        g.plug(Some(Link::new(0)));
        Ok(Net::new(Some(l), String::new()))
    }
    /// `address`: a name or an IP, with or without `:port`.
    pub fn join(address: &str) -> Net {
        let net = Net::new(None, "Connexion...".into());
        let (tell, address) = (net.tell.clone(), address.trim().to_string());
        thread::spawn(move || {
            let run = || -> std::io::Result<()> {
                use std::net::ToSocketAddrs;
                let all: Vec<_> = address.to_socket_addrs().or_else(|_| (address.trim_matches(['[', ']']), PORT).to_socket_addrs()).map_err(|_| std::io::Error::other("Adresse introuvable."))?.collect();
                let mut last = std::io::Error::other("Adresse introuvable.");
                for a in all {
                    let mut s = match TcpStream::connect_timeout(&a, Duration::from_secs(5)) { Ok(s) => s, Err(e) => { last = e; continue } };
                    s.set_read_timeout(Some(SILENCE))?;
                    send(&mut s, HELLO)?;
                    hello(&mut s)?;
                    let mut b = [0; 3];
                    s.read_exact(&mut b)?;
                    // Given up in the meantime
                    if tell.send((0, Event::Ready(s.try_clone()?, b[0], u16::from_le_bytes([b[1], b[2]])))).is_err() { return Ok(()) }
                    return listen(s, 0, &tell);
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
    fn add(&mut self, key: u32, id: u8, stream: TcpStream) -> std::io::Result<()> {
        stream.set_nodelay(true)?;
        stream.set_write_timeout(Some(SILENCE))?;
        let mut s = stream.try_clone()?;
        let (out, todo) = sync_channel::<Vec<u8>>(4096);
        thread::spawn(move || for b in todo { if send(&mut s, &b).is_err() { let _ = s.shutdown(Shutdown::Both); return } });
        self.peers.push(Peer { key, id, out, stream });
        Ok(())
    }
    fn accept(&mut self) {
        while let Some(Ok((mut s, _))) = self.listener.as_ref().map(|l| l.accept()) {
            if self.pending + self.peers.len() >= 8 { continue }
            self.pending += 1;
            self.keys += 1;
            let (key, tell) = (self.keys, self.tell.clone());
            thread::spawn(move || {
                let mut run = || -> std::io::Result<TcpStream> {
                    s.set_nonblocking(false)?;
                    s.set_read_timeout(Some(SILENCE))?;
                    hello(&mut s)?;
                    s.try_clone()
                };
                match run() {
                    Ok(c) => { let _ = tell.send((key, Event::Ready(c, 0, 0))); let _ = listen(s, key, &tell); let _ = tell.send((key, Event::Gone(String::new()))); }
                    Err(_) => { let _ = tell.send((key, Event::Gone("refused".into()))); }
                }
            });
        }
    }

    /// Hands on what has come and what must leave. False once the connection is over; `status` says why.
    pub fn exchange(&mut self, g: &mut Gba) -> bool {
        let host = self.listener.is_some();
        self.accept();
        while let Ok((key, e)) = self.events.try_recv() {
            match e {
                Event::Ready(s, id, round) if !host => {
                    if id == 0 || id as usize >= PLAYERS { self.status = "La partie est déjà complète.".into(); return false }
                    let mut l = Link::new(id as usize);
                    l.set_round(round);
                    if self.add(key, 0, s).is_err() { return false }
                    g.plug(Some(l));
                    self.status = format!("Connecté, joueur {}", id + 1);
                }
                Event::Ready(mut s, ..) => {
                    self.pending -= 1;
                    let Some(l) = &g.link else { continue };
                    let id = (1..PLAYERS as u8).find(|i| self.peers.iter().all(|p| p.id != *i)).unwrap_or(0);
                    let mut b = HELLO.to_vec();
                    b.push(id);
                    b.extend(l.round().to_le_bytes());
                    for m in l.known() { b.extend(m.write()) }
                    let _ = s.set_write_timeout(Some(SILENCE));
                    if send(&mut s, &b).is_err() || id == 0 { let _ = s.shutdown(Shutdown::Both); continue }
                    let _ = self.add(key, id, s);
                }
                Event::Got(m) => {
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
                    Some(i) => { let p = self.peers.remove(i); if let Some(l) = &mut g.link { l.gone(p.id) } }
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
        }
        if let Some(l) = &self.listener {
            let port = l.local_addr().map_or(PORT, |a| a.port());
            self.status = format!("{} joueur{} connecté{}\nIci : {}:{port}", self.peers.len() + 1, if self.peers.is_empty() { "" } else { "s" }, if self.peers.is_empty() { "" } else { "s" }, own_address());
        }
        true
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
    fn players_meet_and_a_stranger_does_no_harm() {
        for m in [Message::Word { round: 700, from: 2, word: 0xB9A0 }, Message::Start { round: 1, words: [1, 2, 3, 4] }, Message::Packet { round: 2, from: 1, packet: [9; 8] },
            Message::Row { round: 3, row: [[1; 8], [2; 8], [3; 8], [4; 8]] }, Message::Leave { round: 4, from: 3 }] {
            assert_eq!(Message::read(&mut &m.write()[..]).unwrap(), Some(m));
        }
        let rom: &'static [u8] = vec![0; 0x200].leak();
        let mut g = Gba::new(rom, &[]);
        let host = Net::host(0, &mut g).unwrap();
        let port = host.listener.as_ref().unwrap().local_addr().unwrap().port();
        g.link.as_mut().unwrap().set(Some(0xB9A0), 0);
        let mut all = vec![(host, g)];
        let mut stranger = TcpStream::connect(("127.0.0.1", port)).unwrap();
        stranger.write_all(b"GET / HTTP/1.1\r\n\r\n").unwrap();
        for _ in 0..2 { all.push((Net::join(&format!("127.0.0.1:{port}")), Gba::new(rom, &[]))) }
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
