//! Connections to peers: plain TCP, uTP, through a proxy, encrypted.

use super::torrent::Torrent;
use mtorrent_utils::split_stream::SplitStream;
use std::cell::RefCell;
use std::io;
use std::net::SocketAddr;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::task::{Context, Poll, ready};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, ReadBuf};
use tokio::net::TcpStream;

pub trait Io: AsyncRead + AsyncWrite + Unpin {}
impl<T: AsyncRead + AsyncWrite + Unpin> Io for T {}

/// A connection of any kind. Bytes that were read to find out what it is can be put back.
pub struct Stream {
    io: RefCell<Box<dyn Io>>,
    /// Bytes to read before those of `io`
    prefix: RefCell<Vec<u8>>,
    /// Where the traffic is counted
    torrent: Option<Arc<Torrent>>,
    pub route: Route,
}

/// How a peer is connected
#[derive(Clone, Copy, Debug, Default)]
pub struct Route {
    /// Our end of the connection
    pub local: Option<SocketAddr>,
    pub is_utp: bool,
}

impl Stream {
    pub fn new(io: impl Io + 'static) -> Self {
        Self { io: RefCell::new(Box::new(io)), prefix: RefCell::default(), torrent: None, route: Route::default() }
    }

    pub fn over(self, route: Route) -> Self {
        Self { route, ..self }
    }

    pub fn tcp(stream: TcpStream) -> Self {
        let _ = stream.set_nodelay(true);
        let route = Route { local: stream.local_addr().ok(), is_utp: false };
        Self::new(stream).over(route)
    }

    /// Reads bytes and leaves them in the stream.
    pub async fn peek<const N: usize>(&mut self) -> io::Result<[u8; N]> {
        let mut bytes = [0; N];
        self.read_exact(&mut bytes).await?;
        self.unread(&bytes);
        Ok(bytes)
    }

    pub fn unread(&mut self, bytes: &[u8]) {
        self.prefix.get_mut().splice(..0, bytes.iter().copied());
    }

    /// Counts the traffic for a torrent from now on.
    pub fn count_for(&mut self, torrent: &Arc<Torrent>) {
        self.torrent = Some(Arc::clone(torrent));
    }

    fn poll_read(&self, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<io::Result<()>> {
        let mut prefix = self.prefix.borrow_mut();
        if prefix.is_empty() {
            let before = buf.filled().len();
            ready!(Pin::new(&mut *self.io.borrow_mut()).poll_read(cx, buf))?;
            if let Some(torrent) = &self.torrent {
                torrent.stats.read.fetch_add((buf.filled().len() - before) as u64, Ordering::Relaxed);
            }
            return Poll::Ready(Ok(()));
        }
        let length = prefix.len().min(buf.remaining());
        buf.put_slice(&prefix[..length]);
        prefix.drain(..length);
        Poll::Ready(Ok(()))
    }
}

/// One direction of a [`Stream`]
pub struct Half<'a>(&'a Stream);

impl AsyncRead for Half<'_> {
    fn poll_read(self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<io::Result<()>> {
        self.0.poll_read(cx, buf)
    }
}

impl AsyncWrite for Half<'_> {
    fn poll_write(self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &[u8]) -> Poll<io::Result<usize>> {
        let written = ready!(Pin::new(&mut *self.0.io.borrow_mut()).poll_write(cx, buf))?;
        if let Some(torrent) = &self.0.torrent {
            torrent.stats.written.fetch_add(written as u64, Ordering::Relaxed);
        }
        Poll::Ready(Ok(written))
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut *self.0.io.borrow_mut()).poll_flush(cx)
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut *self.0.io.borrow_mut()).poll_shutdown(cx)
    }
}

impl AsyncRead for Stream {
    fn poll_read(self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<io::Result<()>> {
        Stream::poll_read(&self, cx, buf)
    }
}

impl AsyncWrite for Stream {
    fn poll_write(self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &[u8]) -> Poll<io::Result<usize>> {
        Pin::new(&mut Half(&self)).poll_write(cx, buf)
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut Half(&self)).poll_flush(cx)
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut Half(&self)).poll_shutdown(cx)
    }
}

impl SplitStream for Stream {
    type Ingress<'i> = Half<'i>;
    type Egress<'e> = Half<'e>;

    fn split(&mut self) -> (Half<'_>, Half<'_>) {
        (Half(self), Half(self))
    }
}

/// The stream cipher of encrypted connections.
#[derive(Clone)]
pub struct Rc4 {
    state: [u8; 256],
    i: u8,
    j: u8,
}

impl Rc4 {
    pub fn new(key: &[u8]) -> Self {
        let mut state = std::array::from_fn(|i| i as u8);
        let mut j = 0_u8;
        for i in 0..256 {
            j = j.wrapping_add(state[i]).wrapping_add(key[i % key.len()]);
            state.swap(i, j.into());
        }
        Self { state, i: 0, j: 0 }
    }

    pub fn apply(&mut self, data: &mut [u8]) {
        for byte in data {
            self.i = self.i.wrapping_add(1);
            let a = self.state[usize::from(self.i)];
            self.j = self.j.wrapping_add(a);
            let b = self.state[usize::from(self.j)];
            self.state[usize::from(self.i)] = b;
            self.state[usize::from(self.j)] = a;
            *byte ^= self.state[usize::from(a.wrapping_add(b))];
        }
    }
}

/// A connection encrypted with RC4.
pub struct Encrypted {
    pub io: Stream,
    pub incoming: Rc4,
    pub outgoing: Rc4,
}

impl AsyncRead for Encrypted {
    fn poll_read(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<io::Result<()>> {
        let start = buf.filled().len();
        ready!(Stream::poll_read(&self.io, cx, buf))?;
        self.incoming.apply(&mut buf.filled_mut()[start..]);
        Poll::Ready(Ok(()))
    }
}

impl AsyncWrite for Encrypted {
    fn poll_write(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &[u8]) -> Poll<io::Result<usize>> {
        let mut data = [0; 4096];
        let data = &mut data[..buf.len().min(4096)];
        data.copy_from_slice(&buf[..data.len()]);
        let mut cipher = self.outgoing.clone();
        cipher.apply(data);
        let written = ready!(Pin::new(&mut self.io).poll_write(cx, data))?;
        if written == data.len() {
            self.outgoing = cipher;
        } else {
            // the cipher moves on by what was really written
            self.outgoing.apply(&mut data[..written]);
        }
        Poll::Ready(Ok(written))
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.io).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.io).poll_shutdown(cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncWriteExt, duplex};

    #[test]
    fn rc4_matches_known_values() {
        for (key, text, expected) in [("Key", "Plaintext", "bbf316e8d940af0ad3"), ("Wiki", "pedia", "1021bf0420")] {
            let mut data = text.as_bytes().to_vec();
            Rc4::new(key.as_bytes()).apply(&mut data);
            assert_eq!(hex::encode(data), expected);
        }
    }

    #[tokio::test]
    async fn peeked_bytes_stay_in_the_stream() {
        let (mut a, b) = duplex(100);
        a.write_all(b"hello world").await.unwrap();
        drop(a);
        let mut b = Stream::new(b);
        assert_eq!(b.peek::<5>().await.unwrap(), *b"hello");
        assert_eq!(b.peek::<7>().await.unwrap(), *b"hello w");
        let mut text = String::new();
        b.split().0.read_to_string(&mut text).await.unwrap();
        assert_eq!(text, "hello world");
    }

    #[tokio::test]
    async fn encryption_survives_partial_writes() {
        // the pipe is smaller than one write
        let (a, b) = duplex(7);
        let (key, other) = (Rc4::new(b"one"), Rc4::new(b"two"));
        let mut a = Encrypted { io: Stream::new(a), incoming: other.clone(), outgoing: key.clone() };
        let mut b = Encrypted { io: Stream::new(b), incoming: key, outgoing: other };
        let sent: Vec<u8> = (0..20_000_u32).map(|i| (i % 251) as u8).collect();
        let write = async {
            a.write_all(&sent).await.unwrap();
            a.flush().await.unwrap();
        };
        let mut received = vec![0; sent.len()];
        tokio::join!(write, async { b.read_exact(&mut received).await.unwrap() });
        assert_eq!(received, sent);
    }
}
