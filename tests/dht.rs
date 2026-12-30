//! DHT nodes that talk over both address families of the local host.

use mtorrent_dht as dht;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;
use tokio::net::UdpSocket;
use tokio::sync::mpsc;
use tokio::task::LocalSet;
use tokio::time::timeout;

const HASH: [u8; 20] = [0x5a; 20];

struct Pair {
    v4: SocketAddr,
    v6: SocketAddr,
    commands_v6: dht::CommandSink,
    stats_v6: Arc<dht::Stats>,
    commands_v4: dht::CommandSink,
    stats_v4: Arc<dht::Stats>,
}

/// Starts two nodes that know each other, as the server does.
async fn start(dir: &Path, bootstrap_v4: Vec<SocketAddr>, bootstrap_v6: Vec<SocketAddr>) -> Pair {
    let mut parts = Vec::new();
    for (ip, bootstrap) in [(IpAddr::from(Ipv4Addr::LOCALHOST), bootstrap_v4), (Ipv6Addr::LOCALHOST.into(), bootstrap_v6)] {
        let socket = UdpSocket::bind((ip, 0)).await.unwrap();
        let addr = socket.local_addr().unwrap();
        let (commands, source) = dht::setup_commands();
        let (outgoing, incoming, io) = dht::setup_udp(socket);
        let (outbound, inbound, router) = dht::setup_queries(outgoing, incoming, None);
        let unknown = if ip.is_ipv4() { Ipv4Addr::UNSPECIFIED.into() } else { Ipv6Addr::UNSPECIFIED.into() };
        let stats = Arc::<dht::Stats>::default();
        let mut node = dht::Processor::new(dir.to_owned(), outbound.counted_in(Arc::clone(&stats)), Some(100), unknown);
        node.set_bootstrap_nodes(bootstrap.iter().map(ToString::to_string).collect());
        tokio::task::spawn_local(io.run());
        tokio::task::spawn_local(router.run());
        parts.push((addr, commands, source, inbound, node, stats));
    }
    let (v6, commands_v6, source_v6, inbound_v6, node_v6, stats_v6) = parts.pop().unwrap();
    let (v4, commands_v4, source_v4, inbound_v4, node_v4, stats_v4) = parts.pop().unwrap();
    node_v4.introduce(&node_v6);
    tokio::task::spawn_local(node_v4.run(inbound_v4, source_v4));
    tokio::task::spawn_local(node_v6.run(inbound_v6, source_v6));
    Pair { v4, v6, commands_v6, stats_v6, commands_v4, stats_v4 }
}

async fn find_peers(commands: &dht::CommandSink, local_peer_port: u16) -> mpsc::Receiver<SocketAddr> {
    let (callback, peers) = mpsc::channel(16);
    commands.send(dht::Command::FindPeers { info_hash: HASH, callback, local_peer_port }).await.unwrap();
    peers
}

/// The last one knows only an IPv4 address, yet finds a peer that is known only over IPv6.
#[tokio::test]
async fn peers_are_found_over_ipv6() {
    let dirs = [(); 3].map(|()| tempfile::tempdir().unwrap());
    let test = async {
        let first = start(dirs[0].path(), vec![], vec![]).await;
        let second = start(dirs[1].path(), vec![], vec![first.v6]).await;
        let mut seen_by_second = find_peers(&second.commands_v6, 7001).await;
        // `first` needs a moment to add the second one; otherwise the third asks again after 30 s
        tokio::time::sleep(Duration::from_millis(500)).await;
        let third = start(dirs[2].path(), vec![first.v4], vec![]).await;
        let mut seen_by_third = find_peers(&third.commands_v6, 7002).await;
        assert_eq!(seen_by_third.recv().await, Some(SocketAddr::from((Ipv6Addr::LOCALHOST, 7001))));
        assert_eq!(seen_by_second.recv().await, Some(SocketAddr::from((Ipv6Addr::LOCALHOST, 7002))));
        // for the page `/stat`; the answer to the announcement may still be on its way
        let stats = &third.stats_v6;
        while stats.announced() == 0 || stats.outstanding() > 0 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(stats.nodes() > 0 && stats.attempted() > stats.announced(), "{stats:?}");
        assert_ne!((stats.id(), second.stats_v6.id()), (second.stats_v6.id(), [0; 20]));
    };
    timeout(Duration::from_secs(60), LocalSet::new().run_until(test)).await.expect("no peers are found");
    // each family has its own file
    let saved = std::fs::read_to_string(dirs[2].path().join(".mtorrent_dht6")).unwrap();
    assert!(saved.contains("[::1]:"), "{saved}");
}

/// Announces peers with these ports to a node, as other clients do.
async fn announce(node: SocketAddr, ports: std::ops::Range<u16>) {
    let socket = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    socket.connect(node).await.unwrap();
    let ask = async |query: Vec<u8>| {
        socket.send(&query).await.unwrap();
        let mut answer = vec![0; 2000];
        // the node asks questions too
        loop {
            let length = socket.recv(&mut answer).await.unwrap();
            if answer[..length].ends_with(b"1:y1:re") {
                return answer[..length].to_vec();
            }
        }
    };
    let start = [b"d1:ad2:id20:abcdefghij0123456789", &b""[..]].concat();
    let answer = ask([&start[..], b"9:info_hash20:", &HASH, b"e1:q9:get_peers1:t2:aa1:y1:qe"].concat()).await;
    let token = answer.windows(9).position(|part| part.starts_with(b"5:token")).map(|at| &answer[at + 7..]).unwrap();
    let colon = token.iter().position(|byte| *byte == b':').unwrap();
    let length: usize = std::str::from_utf8(&token[..colon]).unwrap().parse().unwrap();
    let token = &token[..colon + 1 + length];
    for port in ports {
        let port = format!("4:porti{port}e5:token");
        ask([&start[..], b"9:info_hash20:", &HASH, port.as_bytes(), token, b"e1:q13:announce_peer1:t2:bb1:y1:qe"].concat()).await;
    }
}

/// A node that knows more peers than fit into the answer still asks others for more.
#[tokio::test]
async fn known_peers_do_not_end_the_search() {
    let dirs = [(); 2].map(|()| tempfile::tempdir().unwrap());
    let test = async {
        let first = start(dirs[0].path(), vec![], vec![]).await;
        let second = start(dirs[1].path(), vec![first.v4], vec![]).await;
        announce(first.v4, 6000..6001).await;
        announce(second.v4, 7000..7100).await;
        while second.stats_v4.nodes() == 0 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let mut peers = find_peers(&second.commands_v4, 7500).await;
        let mut count = 0;
        while peers.recv().await != Some(SocketAddr::from((Ipv4Addr::LOCALHOST, 6000))) {
            assert!(!peers.is_closed(), "the search has ended after {count} known peers");
            count += 1;
        }
        assert_eq!(count, 16);
    };
    timeout(Duration::from_secs(20), LocalSet::new().run_until(test)).await.expect("the other peer is not found");
}
