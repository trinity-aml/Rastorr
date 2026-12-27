use super::connection::Connection;
use super::protocol::{Header, TypeVer, dbg_header_extensions};
use super::udp;
use bytes::Bytes;
use futures_util::{FutureExt, Stream, StreamExt};
use local_async_utils::prelude::*;
use log::log_enabled;
use mtorrent_utils::split_stream::SplitStream;
use std::cell::RefCell;
use std::collections::HashSet;
use std::hash::{BuildHasher, RandomState};
use std::io;
use std::net::SocketAddr;
use std::pin::Pin;
use std::rc::Rc;
use std::task::{Context, Poll, ready};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::mpsc;
use tokio::task;

/// Opaque data for an inbound connection attempt, returned by [`InboundListener`] and consumed by
/// [`EndpointHandle::add_inbound_connection`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InboundConnectData(Header);

/// Stream of incoming connection attempts (i.e. received SYN packets that don't belong to an
/// existing connection).
pub struct InboundListener(local_bounded::Receiver<(SocketAddr, Bytes)>);

impl InboundListener {
    pub(super) fn new(receiver: local_bounded::Receiver<(SocketAddr, Bytes)>) -> Self {
        Self(receiver)
    }
}

impl Stream for InboundListener {
    type Item = (SocketAddr, InboundConnectData);

    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        let Self(receiver) = self.get_mut();
        loop {
            let inbound = ready!(receiver.poll_next_unpin(cx));
            let Some((source, mut packet)) = inbound else {
                return Poll::Ready(None);
            };
            if let Ok(header) = Header::decode_from(&mut packet) {
                if log_enabled!(log::Level::Trace) {
                    log::trace!(
                        "InboundListener got {:?} from {source}",
                        dbg_header_extensions(&header, &packet)
                    );
                }
                if let TypeVer::Syn = header.type_ver {
                    return Poll::Ready(Some((source, InboundConnectData(header))));
                }
            }
        }
    }
}

type OutboundIds = Rc<RefCell<HashSet<(SocketAddr, u16)>>>;

/// Connection ID that is used by an outbound connection until dropped
struct OutboundId {
    remote_addr: SocketAddr,
    conn_id: u16,
    used: OutboundIds,
}

impl Drop for OutboundId {
    fn drop(&mut self) {
        self.used.borrow_mut().remove(&(self.remote_addr, self.conn_id));
    }
}

/// Handle for creating new uTP connections.
#[derive(Clone)]
pub struct EndpointHandle {
    cmds: mpsc::Sender<udp::Command>,
    hasher_state: Rc<RandomState>,
    outbound_ids: OutboundIds,
}

impl EndpointHandle {
    const PIPE_CAPACITY: usize = crate::pwp::MAX_BLOCK_SIZE;
    const INGRESS_QUEUE: usize = 128;

    pub(super) fn new(cmds: mpsc::Sender<udp::Command>) -> Self {
        Self {
            cmds,
            hasher_state: Rc::new(RandomState::new()),
            outbound_ids: Default::default(),
        }
    }

    /// Choose a random connection ID which is constant for a given addr, so that we don't drop
    /// late packets after reconnect. Further connections with the same peer get other IDs.
    fn new_outbound_id(&self, remote_addr: SocketAddr) -> OutboundId {
        let mut conn_id = self.hasher_state.hash_one(remote_addr) as u16;
        // each connection has two IDs, this one and the next
        while !self.outbound_ids.borrow_mut().insert((remote_addr, conn_id)) {
            conn_id = conn_id.wrapping_add(2);
        }
        OutboundId {
            remote_addr,
            conn_id,
            used: self.outbound_ids.clone(),
        }
    }

    /// Establish a new outbound connection to `remote_addr`. Waits for the uTP handshake to
    /// complete and returns a [`DataStream`] for the new connection.
    ///
    /// The handshake packet is retransmitted until a reply is received, so the caller should
    /// apply a timeout.
    /// # Error
    /// If [`IoDriver`](super::IoDriver) has been shut down or if uTP handshake failed.
    pub async fn add_outbound_connection(&self, remote_addr: SocketAddr) -> io::Result<DataStream> {
        let id = self.new_outbound_id(remote_addr);
        let conn_id = id.conn_id;
        let (left, right) = local_pipe::duplex_pipe(Self::PIPE_CAPACITY);
        let (egress_sender, egress_receiver) = local_bounded::channel(1);
        let (ingress_sender, ingress_receiver) = local_bounded::channel(Self::INGRESS_QUEUE);
        let handle = udp::ConnectionHandle::new(
            conn_id,
            conn_id.wrapping_add(1),
            egress_receiver,
            ingress_sender,
        );
        self.cmds
            .send(udp::Command::AddConnection(remote_addr, handle))
            .await
            .map_err(|_| io::Error::from(io::ErrorKind::BrokenPipe))?;

        let connection = Connection::outbound(
            remote_addr,
            right,
            ingress_receiver,
            egress_sender,
            conn_id,
        )
        .await?;
        log::debug!("Outbound connection to {remote_addr} established");

        let (notifier, receiver) = local_condvar::condvar();
        task::spawn_local(connection.run(receiver).inspect(move |result| {
            let _id = id;
            log::log!(
                exit_log_level(result),
                "Outbound connection to {remote_addr} exited: {result:?}"
            );
        }));
        Ok(DataStream {
            pipe: left,
            _canceller: notifier,
        })
    }

    /// Accept a new inbound connection from `remote_addr`. Waits for the uTP handshake to
    /// complete and returns a [`DataStream`] for the new connection.
    ///
    /// The handshake packet is retransmitted until a reply is received, so the caller should
    /// apply a timeout.
    /// # Error
    /// If [`IoDriver`](super::IoDriver) has been shut down or if uTP handshake failed or if the
    /// connection already exists.
    pub async fn add_inbound_connection(
        &self,
        remote_addr: SocketAddr,
        data: InboundConnectData,
    ) -> io::Result<DataStream> {
        let InboundConnectData(syn) = data;
        let (left, right) = local_pipe::duplex_pipe(Self::PIPE_CAPACITY);
        let (egress_sender, egress_receiver) = local_bounded::channel(1);
        let (ingress_sender, ingress_receiver) = local_bounded::channel(Self::INGRESS_QUEUE);
        let handle = udp::ConnectionHandle::new(
            syn.connection_id.wrapping_add(1),
            syn.connection_id,
            egress_receiver,
            ingress_sender,
        );
        self.cmds
            .send(udp::Command::AddConnection(remote_addr, handle))
            .await
            .map_err(|_| io::Error::from(io::ErrorKind::BrokenPipe))?;

        let connection =
            Connection::inbound(remote_addr, right, ingress_receiver, egress_sender, syn).await?;
        log::debug!("Inbound connection from {remote_addr} established");

        let (notifier, receiver) = local_condvar::condvar();
        task::spawn_local(connection.run(receiver).inspect(move |result| {
            log::log!(
                exit_log_level(result),
                "Inbound connection from {remote_addr} exited: {result:?}"
            );
        }));
        Ok(DataStream {
            pipe: left,
            _canceller: notifier,
        })
    }

    /// Close all connections by sending RESET packets.
    pub async fn reset_connections(&self) {
        let _ = self.cmds.send(udp::Command::ResetConnections).await;
    }
}

/// Readable and writable channel returned by [`EndpointHandle`] after a successful connection.
/// Dropping the stream will close the underlying uTP connection by sending a RESET packet.
#[derive(Debug)]
pub struct DataStream {
    pipe: local_pipe::DuplexEnd,
    _canceller: local_condvar::Sender,
}

impl AsyncRead for DataStream {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        Pin::new(&mut self.get_mut().pipe).poll_read(cx, buf)
    }
}

impl AsyncWrite for DataStream {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.get_mut().pipe).poll_write(cx, buf)
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.get_mut().pipe).poll_flush(cx)
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.get_mut().pipe).poll_shutdown(cx)
    }

    fn poll_write_vectored(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bufs: &[io::IoSlice<'_>],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.get_mut().pipe).poll_write_vectored(cx, bufs)
    }

    fn is_write_vectored(&self) -> bool {
        self.pipe.is_write_vectored()
    }
}

impl SplitStream for DataStream {
    type Ingress<'i> = <local_pipe::DuplexEnd as SplitStream>::Ingress<'i>;

    type Egress<'e> = <local_pipe::DuplexEnd as SplitStream>::Egress<'e>;

    fn split(&mut self) -> (Self::Ingress<'_>, Self::Egress<'_>) {
        self.pipe.split()
    }
}

fn exit_log_level<T>(result: &io::Result<T>) -> log::Level {
    match result {
        Err(e)
            if !matches!(
                e.kind(),
                io::ErrorKind::Interrupted
                    | io::ErrorKind::InvalidData
                    | io::ErrorKind::ConnectionReset
            ) =>
        {
            log::Level::Warn
        }
        _ => log::Level::Debug,
    }
}

#[cfg(feature = "mocks")]
impl InboundConnectData {
    pub fn new_mock() -> Self {
        Self(Header {
            type_ver: TypeVer::Syn,
            extension: 0,
            connection_id: 0x1234,
            timestamp_us: 0x56789abc,
            timestamp_diff_us: 0xdef01234,
            wnd_size: 0x456789ab,
            seq_nr: 0x9abc.into(),
            ack_nr: 0xdef0.into(),
        })
    }
}
