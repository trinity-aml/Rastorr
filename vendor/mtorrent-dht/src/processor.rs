use super::cmds::{Command, CommandSource};
use super::kademlia;
use super::msgs::*;
use super::peers::TokenManager;
use super::queries::{InboundQueries, IncomingQuery, OutboundQueries, QueryClient};
use super::tasks::*;
use super::u160::U160;
use crate::config::Config;
use crate::kademlia::Node;
use crate::peers::PeerTable;
use futures_util::StreamExt;
use local_async_utils::prelude::*;
use mtorrent_utils::fifo_set::BoundedFifoSet;
use mtorrent_utils::task_scope::TaskScope;
use mtorrent_utils::{info_stopwatch, net};
use std::cell::{OnceCell, RefCell};
use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::io;
use std::net::{IpAddr, SocketAddr};
use std::ops::ControlFlow::{self, *};
use std::path::PathBuf;
use std::pin::Pin;
use std::rc::Rc;
use std::sync::atomic::Ordering;
use std::time::Duration;
use tokio::sync::mpsc;
use tokio::sync::mpsc::error::TrySendError;
use tokio::time::Instant;
use tokio::{net::lookup_host, select, time};

type Lookup = Pin<Box<dyn Future<Output = io::Result<Vec<SocketAddr>>>>>;

type RoutingTable = kademlia::RoutingTable<16>;

const MAX_RECENT_NODES: usize = 128 * 1024;

/// Actor that maintains the routing table, responds to incoming queries,
/// keeps track of discovered peers, and handles commands from the user.
pub struct Processor {
    node_table: Rc<RefCell<Box<RoutingTable>>>,
    /// Nodes of the other address family
    sibling_table: OnceCell<Rc<RefCell<Box<RoutingTable>>>>,
    peers: PeerTable,
    token_mgr: TokenManager,
    recent_nodes: BoundedFifoSet<SocketAddr>,
    search_callbacks: HashMap<U160, mpsc::Sender<SocketAddr>>,
    outbound_queries: OutboundQueries,
    task_ctx: Rc<Ctx>,

    peer_sender: local_unbounded::Sender<(SocketAddr, U160)>,
    peer_receiver: local_unbounded::Receiver<(SocketAddr, U160)>,
    node_event_receiver: mpsc::Receiver<NodeEvent>,

    max_concurrent_queries: Option<usize>,
    own_ip: IpAddr,
    config: Config,
    config_dir: PathBuf,
    child_tasks: TaskScope,
    bootstrap_tasks: TaskScope,
    lookup: fn(String) -> Lookup,
}

impl Processor {
    /// Creates a DHT processor, loading persistent state from `config_dir` when available.
    ///
    /// `outbound_queries` connects the processor to the query router. If `max_concurrent_queries`
    /// is set, it limits the number of outbound queries made by each operation, such as
    /// bootstrapping or an individual peer search. A value of `None` disables the limit, while
    /// `Some(0)` disables all outbound queries and makes the DHT node a passive server for inbound
    /// queries.
    ///
    /// `own_ip` is the address at which other nodes see this one, or the unspecified address if it
    /// is not known. It must be of the same family as the address of the socket.
    pub fn new(
        config_dir: PathBuf,
        outbound_queries: OutboundQueries,
        max_concurrent_queries: Option<usize>,
        own_ip: IpAddr,
    ) -> Self {
        let (peer_sender, peer_receiver) = local_unbounded::channel();
        let (node_event_sender, node_event_receiver) = mpsc::channel(1024);

        let mut config = Config::load(&config_dir, own_ip.is_ipv6()).unwrap_or_else(|e| {
            log::info!("Failed to load config ({e}), using defaults");
            Config::default()
        });
        if !own_ip.is_unspecified() && !config.local_id.belongs_to(own_ip) {
            config.local_id = U160::random_for(own_ip);
        }
        _ = outbound_queries.stats().id.set(config.local_id.data);
        let node_ctx = Rc::new(Ctx {
            client: QueryClient::new(outbound_queries.clone(), max_concurrent_queries),
            event_reporter: node_event_sender,
            local_id: config.local_id,
            is_ipv6: own_ip.is_ipv6(),
            sibling: OnceCell::new(),
        });
        let node_table = Rc::new(RefCell::new(RoutingTable::new_boxed(config.local_id)));

        Self {
            peers: PeerTable::new(),
            token_mgr: TokenManager::new(),
            peer_sender,
            peer_receiver,
            config,
            config_dir,
            task_ctx: node_ctx,
            outbound_queries,
            node_event_receiver,
            node_table,
            sibling_table: OnceCell::new(),
            recent_nodes: BoundedFifoSet::new(MAX_RECENT_NODES),
            search_callbacks: HashMap::new(),
            child_tasks: TaskScope::new(),
            bootstrap_tasks: TaskScope::new(),
            lookup: |node| Box::pin(async { Ok(lookup_host(node).await?.collect()) }),
            max_concurrent_queries,
            own_ip,
        }
    }

    /// Makes two nodes, one for IPv4 and one for IPv6, tell each other about nodes of the other
    /// address family. Few well-known nodes have IPv6 addresses, so this is how most are found.
    pub fn introduce(&self, other: &Self) {
        _ = self.task_ctx.sibling.set(other.task_ctx.event_reporter.clone());
        _ = other.task_ctx.sibling.set(self.task_ctx.event_reporter.clone());
        _ = self.sibling_table.set(other.node_table.clone());
        _ = other.sibling_table.set(self.node_table.clone());
    }

    /// Replaces the bootstrap nodes loaded from persistent configuration.
    ///
    /// Each entry may be a socket address or a hostname with a port and is resolved when
    /// [`run`](Self::run) starts.
    pub fn set_bootstrap_nodes(&mut self, nodes: Vec<String>) {
        self.config.nodes = nodes;
    }

    /// Replaces the way in which the addresses of the bootstrap nodes are found.
    pub fn set_lookup(&mut self, lookup: fn(String) -> Lookup) {
        self.lookup = lookup;
    }

    /// Runs the DHT processor until either the inbound-query or command channel closes.
    ///
    /// The processor first bootstraps its routing table while handling inbound queries, then
    /// begins processing commands. Its persistent state is saved when the processor is dropped.
    pub async fn run(mut self, mut queries: InboundQueries, mut commands: CommandSource) {
        const BOOTSTRAP_INTERVAL: Duration = sec!(30);
        let mut next_bootstrap = Instant::now() + BOOTSTRAP_INTERVAL;

        macro_rules! handle_next_event {
            ($queries:expr $(,$commands:expr)?) => {
                select! {
                    biased;
                    $(cmd = $commands.next() => match cmd {
                        Some(cmd) => self.handle_command(cmd),
                        None => Break(()),
                    },)?
                    event = self.node_event_receiver.recv() => match event {
                        Some(event) => Continue(self.handle_node_event(event)),
                        None => Break(()),
                    },
                    query = $queries.0.next() => match query {
                        Some(query) => Continue(self.handle_query(query)),
                        None => Break(()),
                    },
                    peer_target = self.peer_receiver.next() => match peer_target {
                        Some((peer, target)) => Continue(self.peers.add_record(target, peer)),
                        None => unreachable!(),
                    },
                    _ = time::sleep_until(next_bootstrap) => {
                        // the network may have been down until now
                        if self.node_count() == 0 {
                            self.recent_nodes = BoundedFifoSet::new(MAX_RECENT_NODES);
                            self.start_bootstrapping();
                        }
                        next_bootstrap = Instant::now() + BOOTSTRAP_INTERVAL;
                        Continue(())
                    },
                }
            };
        }

        const BOOTSTRAP_TIMEOUT: Duration = sec!(10);
        const BOOTSTRAP_TARGET: usize = 200;
        const BOOTSTRAP_SETTLE_TIME: Duration = sec!(2);

        // ignore commands until we have a certain number of nodes (or the timeout occurs)
        if !self.config.nodes.is_empty() || self.task_ctx.sibling.get().is_some() {
            let _sw = info_stopwatch!("Bootstrapping");
            self.start_bootstrapping();

            let mut end = Instant::now() + BOOTSTRAP_TIMEOUT;
            let mut has_nodes = false;
            while self.node_count() < BOOTSTRAP_TARGET {
                if !has_nodes && self.node_count() > 0 {
                    // a search finds more nodes by itself, so it needn't wait for many
                    has_nodes = true;
                    end = end.min(Instant::now() + BOOTSTRAP_SETTLE_TIME);
                }
                let event = async { handle_next_event!(queries) };
                if !matches!(time::timeout_at(end, event).await, Ok(Continue(()))) {
                    break;
                }
            }
        }

        // now we're ready to handle commands
        while handle_next_event!(queries, commands).is_continue() {}
    }

    /// Contacts the nodes from the configuration without waiting for name lookups.
    fn start_bootstrapping(&mut self) {
        let mut probes = TaskScope::new();
        for node in self.config.nodes.clone() {
            let ctx = self.task_ctx.clone();
            let found = (self.lookup)(node);
            probes.spawn_local(async move {
                let addrs: Vec<_> = found
                    .await?
                    .into_iter()
                    .filter(|addr| ctx.is_reachable(addr) && net::is_allowed_remote_ip(addr.ip()))
                    .collect();
                for addr in addrs {
                    _ = probe_node(addr, ctx.clone()).await;
                }
                Ok::<_, std::io::Error>(())
            });
        }
        self.bootstrap_tasks = probes;
        if let Some(sibling) = self.task_ctx.sibling.get() {
            _ = sibling.try_send(NodeEvent::SiblingIsAlone);
        }
    }

    fn handle_node_event(&mut self, event: NodeEvent) {
        log::trace!("Handling node event: {event:?}");
        match event {
            NodeEvent::Discovered(node) => {
                if self.node_table.borrow().can_insert(&node.id)
                    && self.recent_nodes.insert_or_replace(node.addr)
                {
                    self.child_tasks.spawn_local(probe_node(node.addr, self.task_ctx.clone()));
                }
            }
            NodeEvent::Connected(node) => {
                if self.node_table.borrow_mut().insert_node(&node.id, &node.addr) {
                    self.child_tasks.spawn_local(keep_alive_node(node, self.task_ctx.clone()));
                    self.count_nodes();
                }
            }
            NodeEvent::Disconnected(node) => {
                self.node_table.borrow_mut().remove_node(&node.id);
                self.count_nodes();
            }
            NodeEvent::SiblingIsAlone => {
                // their answers include nodes of the other family
                for node in self.node_table.borrow().iter().take(32) {
                    self.child_tasks.spawn_local(probe_node(node.addr, self.task_ctx.clone()));
                }
            }
        }
    }

    fn node_count(&self) -> usize {
        self.node_table.borrow().iter().count()
    }

    fn count_nodes(&self) {
        self.outbound_queries.stats().nodes.store(self.node_count(), Ordering::Relaxed);
    }

    /// Up to 8 nodes of each wanted address family
    fn closest_nodes(&self, target: &U160, want: Want) -> Vec<(U160, SocketAddr)> {
        let own_ipv6 = self.own_ip.is_ipv6();
        [(Some(&self.node_table), own_ipv6), (self.sibling_table.get(), !own_ipv6)]
            .into_iter()
            .filter(|(_, is_ipv6)| want.includes(*is_ipv6, own_ipv6))
            .filter_map(|(table, _)| table)
            .flat_map(|table| {
                let table = table.borrow();
                let nodes = table.get_closest_nodes(target, 8).map(|node| (node.id, node.addr));
                nodes.take(8).collect::<Vec<_>>()
            })
            .collect()
    }

    fn handle_query(&mut self, query: IncomingQuery) {
        let node = Node {
            id: *query.node_id(),
            addr: *query.source_addr(),
        };

        let result = match query {
            IncomingQuery::Ping(ping) => ping.respond(PingResponse {
                id: self.task_ctx.local_id,
            }),
            IncomingQuery::FindNode(find_node) => {
                let mut nodes = self.closest_nodes(&find_node.args().target, find_node.args().want);
                if let Some(&exact_match) =
                    nodes.iter().find(|(id, _)| *id == find_node.args().target)
                {
                    nodes.clear();
                    nodes.push(exact_match);
                }
                find_node.respond(FindNodeResponse {
                    id: self.task_ctx.local_id,
                    nodes,
                })
            }
            IncomingQuery::GetPeers(get_peers) => {
                let token = self.token_mgr.generate_token_for(get_peers.source_addr());

                let peer_addrs: Vec<_> = self
                    .peers
                    .get_peers_of(get_peers.args().info_hash, self.own_ip.is_ipv6())
                    .take(if self.own_ip.is_ipv6() { 32 } else { 64 }) // apprx to fit MTU
                    .cloned()
                    .collect();

                let nodes = self.closest_nodes(&get_peers.args().info_hash, get_peers.args().want);

                get_peers.respond(GetPeersResponse {
                    id: self.task_ctx.local_id,
                    token: Some(token),
                    peers: peer_addrs,
                    nodes,
                })
            }
            IncomingQuery::AnnouncePeer(announce_peer) => {
                if !self
                    .token_mgr
                    .validate_token_from(announce_peer.source_addr(), &announce_peer.args().token)
                {
                    announce_peer.respond_error(ErrorMsg {
                        error_code: ErrorCode::Generic,
                        error_msg: "Invalid token".to_owned(),
                    })
                } else {
                    // construct peer address
                    let mut peer_addr = *announce_peer.source_addr();
                    if let Some(port) = announce_peer.args().port
                        && port >= 1024
                    {
                        peer_addr.set_port(port);
                    }
                    // add to peer table
                    self.peers.add_record(announce_peer.args().info_hash, peer_addr);
                    // notify active search if any
                    if let Entry::Occupied(entry) =
                        self.search_callbacks.entry(announce_peer.args().info_hash)
                    {
                        match entry.get().try_send(peer_addr) {
                            Ok(_) => (),
                            Err(TrySendError::Closed(_)) => {
                                entry.remove();
                            }
                            Err(TrySendError::Full(_)) => {
                                log::error!(
                                    "Failed to report announced peer: callback channel full"
                                );
                            }
                        }
                    }
                    // respond to the query
                    announce_peer.respond(AnnouncePeerResponse {
                        id: self.task_ctx.local_id,
                    })
                }
            }
        };
        if let Err(e) = result {
            log::warn!("Failed to respond to query: {e}");
        }

        if self.node_table.borrow().can_insert(&node.id) && self.recent_nodes.insert_or_replace(node.addr) {
            self.child_tasks.spawn_local(probe_node(node.addr, self.task_ctx.clone()));
        }
    }

    fn handle_command(&mut self, cmd: Command) -> ControlFlow<()> {
        log::info!("Processing command: {cmd:?}");
        match cmd {
            Command::AddNode { addr } => {
                if self.task_ctx.is_reachable(&addr) && self.recent_nodes.insert_or_replace(addr) {
                    self.child_tasks.spawn_local(probe_node(addr, self.task_ctx.clone()));
                }
                Continue(())
            }
            Command::FindPeers {
                info_hash,
                callback,
                local_peer_port,
            } => {
                let own_addr = SocketAddr::new(self.own_ip, local_peer_port);
                let result = self
                    .peers
                    .get_peers(info_hash.into())
                    .filter(|addr| **addr != own_addr)
                    .try_for_each(|addr| callback.try_send(*addr));
                // known peers that do not fit are no reason to look for no others
                if !matches!(result, Err(TrySendError::Closed(_))) {
                    let search_data = SearchTaskData {
                        target: info_hash.into(),
                        local_peer_port,
                        ctx: Rc::new(Ctx {
                            client: QueryClient::new(
                                self.outbound_queries.clone(),
                                self.max_concurrent_queries,
                            ),
                            event_reporter: self.task_ctx.event_reporter.clone(),
                            local_id: self.task_ctx.local_id,
                            is_ipv6: self.task_ctx.is_ipv6,
                            sibling: self.task_ctx.sibling.clone(),
                        }),
                        cmd_result_sender: callback.clone(),
                        peer_sender: self.peer_sender.clone(),
                    };
                    let initial_nodes: Vec<Node> = self
                        .node_table
                        .borrow()
                        .get_closest_nodes(&info_hash.into(), RoutingTable::BUCKET_SIZE * 3)
                        .cloned()
                        .collect();
                    if !initial_nodes.is_empty() {
                        self.search_callbacks.insert(search_data.target, callback);
                        self.search_callbacks.retain(|_, cb| !cb.is_closed());
                        self.child_tasks
                            .spawn_local(run_search(search_data, initial_nodes.into_iter()));
                    } else {
                        log::warn!("Search can't proceed - no initial nodes");
                    }
                }
                self.peers.add_record(info_hash.into(), own_addr);
                Continue(())
            }
        }
    }
}

impl Drop for Processor {
    fn drop(&mut self) {
        let connected_nodes: Vec<String> =
            self.node_table.borrow().iter().map(|node| node.addr.to_string()).collect();

        log::info!("Processor shutting down, node_count = {}", connected_nodes.len());

        if !connected_nodes.is_empty() {
            self.config.nodes = connected_nodes;
            self.config.nodes.extend(Config::default().nodes);
        }
        if let Err(e) = self.config.save(&self.config_dir, self.own_ip.is_ipv6()) {
            log::error!("Failed to save config: {e}");
        }
    }
}
