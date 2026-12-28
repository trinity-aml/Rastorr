//! Deeply nested bencode from the network must not overflow the stack, which would abort the
//! whole server: <https://github.com/DanglingPointer/mtorrent/issues/61>. mtorrent has a limit since
//! version 0.10.2.

use mtorrent_base::pwp::{self, ExtendedChannels, ExtendedHandshake, ExtendedMessage, Extension, PeerExchangeData};
use mtorrent_dht as dht;
use mtorrent_utils::benc::{Element, ParseError};
use std::net::{Ipv4Addr, SocketAddr};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream, UdpSocket};
use tokio::time::timeout;

/// How many lists and dictionaries mtorrent accepts around another one
const MAX_DEPTH: usize = 64;
/// The stack of a worker thread in mtorrent. The thread for torrents in this server has 4 MB
const WORKER_STACK: usize = 128 * 1024;
/// How much more is needed without optimisation: by the parser, and by the network code
const FACTORS: (usize, usize) = match (cfg!(debug_assertions), cfg!(windows)) {
    (false, _) => (1, 1),
    (true, false) => (1, 4),
    (true, true) => (4, 8),
};
const SMALL_STACK: usize = FACTORS.0 * WORKER_STACK;
const NETWORK_STACK: usize = FACTORS.1 * WORKER_STACK;

fn nested(open: &str, depth: usize) -> Vec<u8> {
    [open.repeat(depth), "le".to_owned(), "e".repeat(depth)].concat().into_bytes()
}

fn on_stack<F: Future<Output = ()>>(size: usize, test: impl FnOnce() -> F + Send + 'static) {
    let run = move || {
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        tokio::task::LocalSet::new().block_on(&runtime, async { timeout(Duration::from_secs(20), test()).await.unwrap() });
    };
    std::thread::Builder::new().stack_size(size).spawn(run).unwrap().join().unwrap();
}

#[test]
fn the_parser_has_a_limit() {
    on_stack(SMALL_STACK, async || {
        for open in ["l", "d1:a"] {
            for depth in [MAX_DEPTH + 1, 1_000, 1_000_000] {
                assert!(matches!(Element::from_bytes(&nested(open, depth)), Err(ParseError::NestingTooDeep)), "{open} {depth}");
            }
            // the deepest accepted data also goes through everything else that is recursive
            let data = nested(open, MAX_DEPTH);
            let element = Element::from_bytes(&data).unwrap();
            assert_eq!(element.encode(), data);
            assert!(element.clone().to_string().len() > MAX_DEPTH);
        }
        assert!(Element::from_bytes(b"d4:infod5:filesld6:lengthi1e4:pathl1:a1:beeeee").is_ok());
    });
}

#[test]
fn a_dht_node_survives_a_nested_packet() {
    on_stack(NETWORK_STACK, async || {
        let socket = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let address = socket.local_addr().unwrap();
        let (_commands, source) = dht::setup_commands();
        let (outgoing, incoming, io) = dht::setup_udp(socket);
        let (outbound, inbound, router) = dht::setup_queries(outgoing, incoming, None);
        let dir = tempfile::tempdir().unwrap();
        let mut node = dht::Processor::new(dir.path().to_owned(), outbound, Some(1), std::net::Ipv4Addr::UNSPECIFIED.into());
        node.set_bootstrap_nodes(Vec::new());
        tokio::task::spawn_local(async move { tokio::join!(io.run(), router.run(), node.run(inbound, source)) });

        let client = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        for open in ["l", "d1:a"] {
            // FreeBSD does not send more than 9216 bytes at once
            client.send_to(&nested(open, 8_000 / (open.len() + 1)), address).await.unwrap();
        }
        let ping = b"d1:ad2:id20:abcdefghij0123456789e1:q4:ping1:t2:aa1:y1:qe";
        client.send_to(ping, address).await.unwrap();
        let mut answer = [0; 500];
        // the node also asks the client about itself, so the answer may not come first
        loop {
            let len = client.recv(&mut answer).await.unwrap();
            if answer[..len].ends_with(b"1:t2:aa1:y1:re") {
                break;
            }
        }
    });
}

/// Sends raw extended messages (id, payload) and returns what the other side makes of them.
async fn receive_extended(messages: Vec<(u8, Vec<u8>)>) -> Vec<ExtendedMessage> {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let address: SocketAddr = listener.local_addr().unwrap();
    let (hash, id) = ([1; 20], [2; 20]);
    tokio::task::spawn_local(async move {
        let mut peer = TcpStream::connect(address).await.unwrap();
        let handshake = [&b"\x13BitTorrent protocol\0\0\0\0\0\x10\0\0"[..], &hash, &[3; 20]].concat();
        peer.write_all(&handshake).await.unwrap();
        peer.read_exact(&mut [0; 68]).await.unwrap();
        for (id, payload) in messages {
            let length = (payload.len() as u32 + 2).to_be_bytes();
            peer.write_all(&[&length[..], &[20, id], &payload].concat()).await.unwrap();
        }
        let _ = peer.read(&mut [0; 100]).await;
    });
    let (stream, remote) = listener.accept().await.unwrap();
    let (_download, _upload, extended) =
        pwp::channels_for_inbound_connection(&id, &hash, true, remote, stream, None).await.unwrap();
    let ExtendedChannels(_sender, mut receiver) = extended.unwrap();
    let mut received = Vec::new();
    while !matches!(received.last(), Some(ExtendedMessage::MetadataRequest { .. })) {
        received.push(receiver.receive_message().await.unwrap());
    }
    received
}

#[test]
fn a_peer_connection_survives_nested_messages() {
    on_stack(NETWORK_STACK, async || {
        let mut messages = Vec::new();
        for id in [0, Extension::PeerExchange.local_id(), Extension::Metadata.local_id()] {
            messages.extend(["l", "d1:a"].map(|open| (id, nested(open, 3_000))));
        }
        messages.push((0, b"d1:pi7ee".to_vec()));
        messages.push((Extension::PeerExchange.local_id(), b"d5:added6:\x01\x02\x03\x04\x00\x05e".to_vec()));
        messages.push((Extension::Metadata.local_id(), b"d8:msg_typei0e5:piecei4ee".to_vec()));
        let peer = SocketAddr::from(([1, 2, 3, 4], 5));
        assert_eq!(
            receive_extended(messages).await,
            [
                ExtendedMessage::Handshake(Box::new(ExtendedHandshake { listen_port: Some(7), ..Default::default() })),
                ExtendedMessage::PeerExchange(Box::new(PeerExchangeData { added: [peer].into(), dropped: [].into() })),
                ExtendedMessage::MetadataRequest { piece: 4 },
            ]
        );
    });
}
