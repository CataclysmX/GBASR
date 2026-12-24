//! Encrypted connections, with the Noise protocol: what goes through can be neither read nor changed on the way.
//! Between a player and the server, the server shows its key, which the player remembers. Between two players, nobody has a key
//! to show: whoever controls the way from the very beginning could sit in the middle, nobody can listen afterwards.
use snow::{Builder, HandshakeState, StatelessTransportState};
use std::{io::{Error, Read, Result, Write}, net::{Shutdown, TcpStream}, sync::Arc};

const SERVER: &str = "Noise_NX_25519_ChaChaPoly_BLAKE2s";
const PLAYERS: &str = "Noise_NN_25519_ChaChaPoly_BLAKE2s";
const TAG: usize = 16;
const MOST: usize = 65_535; // of the protocol

/// Both directions of a connection, encrypted or not, and the socket below, to close it.
pub struct Way { pub r: Box<dyn Read + Send>, pub w: Box<dyn Write + Send>, pub s: TcpStream }
impl Way {
    pub fn plain(s: TcpStream) -> Result<Way> { s.set_nodelay(true)?; Ok(Way { r: Box::new(s.try_clone()?), w: Box::new(s.try_clone()?), s }) }
    pub fn close(&self) { let _ = self.s.shutdown(Shutdown::Both); }
}

fn bad(e: snow::Error) -> Error { Error::other(format!("Chiffrement : {e}")) }
fn builder(pattern: &str) -> Builder<'_> { Builder::new(pattern.parse().expect("pattern")) }

/// A new private key and its public one.
pub fn keys() -> (Vec<u8>, Vec<u8>) { let k = builder(SERVER).generate_keypair().expect("random numbers"); (k.private, k.public) }

/// `hello`: what both sides have already said without encryption. They must have heard the same.
pub fn to_server(way: Way, hello: &[u8]) -> Result<(Way, Vec<u8>)> {
    let (way, key) = shake(way, builder(SERVER).prologue(hello).and_then(|b| b.build_initiator()).map_err(bad)?)?;
    Ok((way, key.ok_or_else(|| Error::other("no key"))?))
}
pub fn to_client(way: Way, hello: &[u8], private: &[u8]) -> Result<Way> {
    Ok(shake(way, builder(SERVER).local_private_key(private).and_then(|b| b.prologue(hello)).and_then(|b| b.build_responder()).map_err(bad)?)?.0)
}
pub fn to_player(way: Way, hello: &[u8], guest: bool) -> Result<Way> {
    let b = builder(PLAYERS).prologue(hello).map_err(bad)?;
    Ok(shake(way, if guest { b.build_initiator() } else { b.build_responder() }.map_err(bad)?)?.0)
}

fn shake(mut way: Way, mut h: HandshakeState) -> Result<(Way, Option<Vec<u8>>)> {
    let mut b = [0; 256];
    while !h.is_handshake_finished() {
        if h.is_my_turn() {
            let n = h.write_message(&[], &mut b).map_err(bad)?;
            way.w.write_all(&[&(n as u16).to_le_bytes()[..], &b[..n]].concat())?;
        } else {
            let m = frame(&mut way.r, b.len())?;
            h.read_message(&m, &mut b).map_err(bad)?;
        }
    }
    let key = h.get_remote_static().map(Vec::from);
    let state = Arc::new(h.into_stateless_transport_mode().map_err(bad)?);
    let r = Box::new(Opener { from: way.r, state: state.clone(), count: 0, left: Vec::new(), at: 0 });
    Ok((Way { r, w: Box::new(Sealer { to: way.w, state, count: 0 }), s: way.s }, key))
}
fn frame(r: &mut impl Read, most: usize) -> Result<Vec<u8>> {
    let mut n = [0; 2];
    r.read_exact(&mut n)?;
    let n = u16::from_le_bytes(n) as usize;
    if n > most { return Err(std::io::ErrorKind::InvalidData.into()) }
    let mut b = vec![0; n];
    r.read_exact(&mut b)?;
    Ok(b)
}

/// The count of the messages is part of the encryption: one that is missing, repeated or moved does not open.
struct Sealer { to: Box<dyn Write + Send>, state: Arc<StatelessTransportState>, count: u64 }
impl Write for Sealer {
    fn write(&mut self, d: &[u8]) -> Result<usize> {
        let d = &d[..d.len().min(MOST - TAG)];
        let mut b = vec![0; 2 + d.len() + TAG];
        let n = self.state.write_message(self.count, d, &mut b[2..]).map_err(bad)?;
        b[..2].copy_from_slice(&(n as u16).to_le_bytes());
        self.count += 1;
        self.to.write_all(&b)?;
        Ok(d.len())
    }
    fn flush(&mut self) -> Result<()> { self.to.flush() }
}
struct Opener { from: Box<dyn Read + Send>, state: Arc<StatelessTransportState>, count: u64, left: Vec<u8>, at: usize }
impl Read for Opener {
    fn read(&mut self, d: &mut [u8]) -> Result<usize> {
        while self.at == self.left.len() {
            let m = frame(&mut self.from, MOST)?;
            self.left.resize(m.len(), 0);
            let n = self.state.read_message(self.count, &m, &mut self.left).map_err(bad)?;
            self.left.truncate(n);
            (self.count, self.at) = (self.count + 1, 0);
        }
        let n = d.len().min(self.left.len() - self.at);
        d[..n].copy_from_slice(&self.left[self.at..][..n]);
        self.at += n;
        Ok(n)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{net::TcpListener, thread};

    fn pair() -> (TcpStream, TcpStream) {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let a = TcpStream::connect(l.local_addr().unwrap()).unwrap();
        (a, l.accept().unwrap().0)
    }
    #[test]
    fn a_long_message_passes_and_a_changed_one_does_not() {
        let (a, b) = pair();
        let t = thread::spawn(move || to_player(Way::plain(b).unwrap(), b"x", false).unwrap());
        let mut a = to_player(Way::plain(a).unwrap(), b"x", true).unwrap();
        let mut b = t.join().unwrap();
        let long: Vec<u8> = (0..200_000u32).map(|i| i as u8).collect();
        let sent = long.clone();
        let t = thread::spawn(move || { a.w.write_all(&sent).unwrap(); a });
        let mut got = vec![0; long.len()];
        b.r.read_exact(&mut got).unwrap();
        assert!(got == long);
        let mut a = t.join().unwrap();
        // Somebody on the way adds something of its own
        a.s.write_all(&[&20u16.to_le_bytes()[..], &[7; 20]].concat()).unwrap();
        a.w.write_all(b"hello").unwrap();
        assert!(b.r.read_exact(&mut [0; 5]).is_err());
    }
    #[test]
    fn what_was_said_before_must_be_the_same_and_nothing_is_readable() {
        let (a, b) = pair();
        let t = thread::spawn(move || to_player(Way::plain(b).unwrap(), b"x", false).is_err());
        assert!(to_player(Way::plain(a).unwrap(), b"y", true).is_err() | t.join().unwrap());

        let (private, public) = keys();
        let ((a, b), (c, d)) = (pair(), pair());
        // In the middle, somebody who listens
        let heard = thread::spawn(move || {
            let (mut b, mut c) = (b, c);
            let (mut b2, mut c2) = (b.try_clone().unwrap(), c.try_clone().unwrap());
            thread::spawn(move || { let _ = std::io::copy(&mut c2, &mut b2); });
            let mut all = Vec::new();
            let mut m = [0; 512];
            while let Ok(n @ 1..) = b.read(&mut m) { all.extend(&m[..n]); c.write_all(&m[..n]).unwrap() }
            all
        });
        let t = thread::spawn(move || { let mut w = to_client(Way::plain(d).unwrap(), b"x", &private).unwrap(); let mut m = [0; 6]; w.r.read_exact(&mut m).unwrap(); m });
        let (mut a, key) = to_server(Way::plain(a).unwrap(), b"x").unwrap();
        assert_eq!(key, public);
        a.w.write_all(b"K7P4QX").unwrap();
        assert_eq!(&t.join().unwrap(), b"K7P4QX");
        a.close();
        assert!(!heard.join().unwrap().windows(4).any(|w| b"K7P4QX".windows(4).any(|x| x == w)));
    }
}
