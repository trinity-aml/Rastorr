use super::error::Error;
use super::u160::U160;
use derive_more::derive::From;
use mtorrent_utils::{benc, net};
use std::collections::BTreeMap;
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr};
use std::fmt;

/// DHT message.
pub(super) struct Message {
    pub(super) transaction_id: Vec<u8>,
    pub(super) version: Option<String>,
    pub(super) data: MessageData,
}

pub(super) enum MessageData {
    Query(QueryMsg),
    Response(ResponseMsg),
    Error(ErrorMsg),
}

// ------------------------------------------------------------------------------------------------

const KEY_TRANSACTION: &str = "t";
const KEY_VERSION: &str = "v";
const KEY_TYPE: &str = "y";
const KEY_QUERY_ARGS: &str = "a";

const TYPE_QUERY: &str = "q";
const TYPE_RESPONSE: &str = "r";
const TYPE_ERROR: &str = "e";

const QUERY_PING: &str = "ping";
const QUERY_FIND_NODE: &str = "find_node";
const QUERY_GET_PEERS: &str = "get_peers";
const QUERY_ANNOUNCE_PEER: &str = "announce_peer";

impl From<Message> for benc::Element {
    fn from(msg: Message) -> Self {
        let mut root: BTreeMap<benc::Element, benc::Element> =
            [(KEY_TRANSACTION.into(), Self::ByteString(msg.transaction_id))].into();
        if let Some(version) = msg.version {
            root.insert(KEY_VERSION.into(), version.into());
        }
        match msg.data {
            MessageData::Query(query) => {
                root.insert(KEY_TYPE.into(), TYPE_QUERY.into());
                match query {
                    QueryMsg::Ping(ping) => {
                        root.insert(TYPE_QUERY.into(), QUERY_PING.into());
                        root.insert(KEY_QUERY_ARGS.into(), ping.into());
                    }
                    QueryMsg::FindNode(find_node) => {
                        root.insert(TYPE_QUERY.into(), QUERY_FIND_NODE.into());
                        root.insert(KEY_QUERY_ARGS.into(), find_node.into());
                    }
                    QueryMsg::GetPeers(get_peers) => {
                        root.insert(TYPE_QUERY.into(), QUERY_GET_PEERS.into());
                        root.insert(KEY_QUERY_ARGS.into(), get_peers.into());
                    }
                    QueryMsg::AnnouncePeer(announce_peer) => {
                        root.insert(TYPE_QUERY.into(), QUERY_ANNOUNCE_PEER.into());
                        root.insert(KEY_QUERY_ARGS.into(), announce_peer.into());
                    }
                }
            }
            MessageData::Response(response) => {
                root.insert(KEY_TYPE.into(), TYPE_RESPONSE.into());
                root.insert(TYPE_RESPONSE.into(), response.into());
            }
            MessageData::Error(error) => {
                root.insert(KEY_TYPE.into(), TYPE_ERROR.into());
                root.insert(TYPE_ERROR.into(), error.into());
            }
        }
        Self::Dictionary(root)
    }
}

impl TryFrom<benc::Element> for Message {
    type Error = Error;

    fn try_from(root: benc::Element) -> Result<Self, Self::Error> {
        let mut root = to_text_dictionary(root)?;

        let version = root.remove(KEY_VERSION).and_then(|v| match v {
            benc::Element::ByteString(bytes) => Some(String::from_utf8(bytes).ok()?),
            _ => None,
        });

        let transaction_id = root
            .remove(KEY_TRANSACTION)
            .and_then(|v| match v {
                benc::Element::ByteString(bytes) => Some(bytes),
                _ => None,
            })
            .ok_or(Error::ParseError("no transaction id".into()))?;

        let msg_type = root
            .remove(KEY_TYPE)
            .and_then(|v| match v {
                benc::Element::ByteString(bytes) => Some(String::from_utf8(bytes).ok()?),
                _ => None,
            })
            .ok_or(Error::ParseError("no type".into()))?;

        match msg_type.as_ref() {
            TYPE_QUERY => {
                let query_type = root
                    .remove(TYPE_QUERY)
                    .and_then(|v| match v {
                        benc::Element::ByteString(bytes) => Some(String::from_utf8(bytes).ok()?),
                        _ => None,
                    })
                    .ok_or(Error::ParseError("no query type".into()))?;

                let query_args =
                    root.remove(KEY_QUERY_ARGS).ok_or(Error::ParseError("no query args".into()))?;

                let query = match query_type.as_str() {
                    QUERY_PING => QueryMsg::Ping(query_args.try_into()?),
                    QUERY_FIND_NODE => QueryMsg::FindNode(query_args.try_into()?),
                    QUERY_GET_PEERS => QueryMsg::GetPeers(query_args.try_into()?),
                    QUERY_ANNOUNCE_PEER => QueryMsg::AnnouncePeer(query_args.try_into()?),
                    query_type => {
                        if let Ok(args) = FindNodeArgs::try_from(query_args) {
                            // https://www.libtorrent.org/dht_extensions.html
                            QueryMsg::FindNode(args)
                        } else {
                            return Err(Error::ParseError(
                                format!("unknown query type: {query_type}").into(),
                            ));
                        }
                    }
                };

                Ok(Self {
                    transaction_id,
                    version,
                    data: MessageData::Query(query),
                })
            }
            TYPE_RESPONSE => {
                let response_data =
                    root.remove(TYPE_RESPONSE).ok_or(Error::ParseError("no response".into()))?;
                Ok(Self {
                    transaction_id,
                    version,
                    data: MessageData::Response(response_data.try_into()?),
                })
            }
            TYPE_ERROR => {
                let error_data =
                    root.remove(TYPE_ERROR).ok_or(Error::ParseError("no error data".into()))?;
                Ok(Self {
                    transaction_id,
                    version,
                    data: MessageData::Error(error_data.try_into()?),
                })
            }
            msg_type => Err(Error::ParseError(format!("unknown message type: {msg_type}").into())),
        }
    }
}

// ------------------------------------------------------------------------------------------------

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub(super) enum ErrorCode {
    Generic = 201,
    Server = 202,
    Protocol = 203,
    MethodUnknown = 204,
}

impl TryFrom<benc::Element> for ErrorCode {
    type Error = Error;

    fn try_from(value: benc::Element) -> Result<Self, Self::Error> {
        match value {
            benc::Element::Integer(code) => match code {
                201 => Ok(Self::Generic),
                202 => Ok(Self::Server),
                203 => Ok(Self::Protocol),
                204 => Ok(Self::MethodUnknown),
                code => Err(Error::ParseError(format!("unknown error code: {code}").into())),
            },
            _ => Err(Error::ParseError("not an integer".into())),
        }
    }
}

#[derive(Debug)]
pub(super) struct ErrorMsg {
    pub(super) error_code: ErrorCode,
    pub(super) error_msg: String,
}

impl From<ErrorMsg> for benc::Element {
    fn from(msg: ErrorMsg) -> Self {
        Self::List(vec![(msg.error_code as i64).into(), msg.error_msg.into()])
    }
}

impl TryFrom<benc::Element> for ErrorMsg {
    type Error = Error;

    fn try_from(value: benc::Element) -> Result<Self, Self::Error> {
        let mut list = match value {
            benc::Element::List(list) => list,
            _ => return Err(Error::ParseError("not a list".into())),
        };
        let error_msg = list
            .pop()
            .and_then(|msg| match msg {
                benc::Element::ByteString(bytes) => String::from_utf8(bytes).ok(),
                _ => None,
            })
            .ok_or(Error::ParseError("no error message".into()))?;
        let error_code = list
            .pop()
            .ok_or(Error::ParseError("no error code".into()))
            .and_then(ErrorCode::try_from)?;
        Ok(Self {
            error_code,
            error_msg,
        })
    }
}

// ------------------------------------------------------------------------------------------------

#[derive(From, Clone)]
pub(super) enum QueryMsg {
    Ping(PingArgs),
    FindNode(FindNodeArgs),
    GetPeers(GetPeersArgs),
    AnnouncePeer(AnnouncePeerArgs),
}

impl fmt::Debug for QueryMsg {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Ping(_) => f.debug_tuple("Ping").finish(),
            Self::FindNode(_) => f.debug_tuple("FindNode").finish(),
            Self::GetPeers(_) => f.debug_tuple("GetPeers").finish(),
            Self::AnnouncePeer(_) => f.debug_tuple("AnnouncePeer").finish(),
        }
    }
}

#[derive(Debug, Clone)]
pub(super) struct PingArgs {
    pub(super) id: U160,
}

impl From<PingArgs> for benc::Element {
    fn from(query: PingArgs) -> Self {
        Self::Dictionary([("id".into(), query.id.into())].into())
    }
}

impl TryFrom<benc::Element> for PingArgs {
    type Error = Error;

    fn try_from(data: benc::Element) -> Result<Self, Error> {
        let mut dict = to_text_dictionary(data)?;
        Ok(Self {
            id: dict.remove("id").ok_or(Error::ParseError("no id".into()))?.try_into()?,
        })
    }
}

/// Address families of the nodes that a query asks for: <https://www.bittorrent.org/beps/bep_0032.html>.
/// With neither, they are those of the family the query was sent over.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct Want {
    pub(super) ipv4: bool,
    pub(super) ipv6: bool,
}

impl Want {
    pub(super) const BOTH: Self = Self {
        ipv4: true,
        ipv6: true,
    };

    /// Whether to answer with nodes of the given family if the query came over `socket_ipv6`.
    pub(super) fn includes(self, is_ipv6: bool, socket_ipv6: bool) -> bool {
        match self {
            Self {
                ipv4: false,
                ipv6: false,
            } => is_ipv6 == socket_ipv6,
            Self { ipv4, ipv6 } => {
                if is_ipv6 {
                    ipv6
                } else {
                    ipv4
                }
            }
        }
    }

    fn insert_into(self, args: &mut BTreeMap<benc::Element, benc::Element>) {
        let families = [(self.ipv4, "n4"), (self.ipv6, "n6")];
        let families: Vec<benc::Element> =
            families.into_iter().filter(|(wanted, _)| *wanted).map(|(_, name)| name.into()).collect();
        if !families.is_empty() {
            args.insert("want".into(), benc::Element::List(families));
        }
    }

    fn remove_from(args: &mut BTreeMap<String, benc::Element>) -> Self {
        let Some(benc::Element::List(families)) = args.remove("want") else {
            return Self::default();
        };
        Self {
            ipv4: families.contains(&"n4".into()),
            ipv6: families.contains(&"n6".into()),
        }
    }
}

#[derive(Debug, Clone)]
pub(super) struct FindNodeArgs {
    pub(super) id: U160,
    pub(super) target: U160,
    pub(super) want: Want,
}

impl From<FindNodeArgs> for benc::Element {
    fn from(query: FindNodeArgs) -> Self {
        let mut args: BTreeMap<benc::Element, benc::Element> =
            [("id".into(), query.id.into()), ("target".into(), query.target.into())].into();
        query.want.insert_into(&mut args);
        Self::Dictionary(args)
    }
}

impl TryFrom<benc::Element> for FindNodeArgs {
    type Error = Error;

    fn try_from(data: benc::Element) -> Result<Self, Error> {
        let mut dict = to_text_dictionary(data)?;
        Ok(Self {
            id: dict.remove("id").ok_or(Error::ParseError("no id".into()))?.try_into()?,
            target: dict
                .remove("target")
                .ok_or(Error::ParseError("no target".into()))?
                .try_into()?,
            want: Want::remove_from(&mut dict),
        })
    }
}

#[derive(Debug, Clone)]
pub(super) struct GetPeersArgs {
    pub(super) id: U160,
    pub(super) info_hash: U160,
    pub(super) want: Want,
}

impl From<GetPeersArgs> for benc::Element {
    fn from(query: GetPeersArgs) -> Self {
        let mut args: BTreeMap<benc::Element, benc::Element> =
            [("id".into(), query.id.into()), ("info_hash".into(), query.info_hash.into())].into();
        query.want.insert_into(&mut args);
        Self::Dictionary(args)
    }
}

impl TryFrom<benc::Element> for GetPeersArgs {
    type Error = Error;

    fn try_from(data: benc::Element) -> Result<Self, Error> {
        let mut dict = to_text_dictionary(data)?;
        Ok(Self {
            id: dict.remove("id").ok_or(Error::ParseError("no id".into()))?.try_into()?,
            info_hash: dict
                .remove("info_hash")
                .ok_or(Error::ParseError("no info_hash".into()))?
                .try_into()?,
            want: Want::remove_from(&mut dict),
        })
    }
}

#[derive(Debug, Clone)]
pub(super) struct AnnouncePeerArgs {
    pub(super) id: U160,
    pub(super) info_hash: U160,
    pub(super) port: Option<u16>,
    pub(super) token: Vec<u8>,
}

impl From<AnnouncePeerArgs> for benc::Element {
    fn from(query: AnnouncePeerArgs) -> Self {
        let mut args: BTreeMap<benc::Element, benc::Element> = [
            ("id".into(), query.id.into()),
            ("info_hash".into(), query.info_hash.into()),
            ("token".into(), Self::ByteString(query.token)),
            ("port".into(), i64::from(query.port.unwrap_or_default()).into()),
        ]
        .into();
        if query.port.is_none() {
            args.insert("implied_port".into(), 1i64.into());
        }
        Self::Dictionary(args)
    }
}

impl TryFrom<benc::Element> for AnnouncePeerArgs {
    type Error = Error;

    fn try_from(data: benc::Element) -> Result<Self, Error> {
        fn parse_token(token: benc::Element) -> Result<Vec<u8>, Error> {
            match token {
                benc::Element::ByteString(bytes) => Ok(bytes),
                _ => Err(Error::ParseError("token not a byte string".into())),
            }
        }
        fn parse_port(port: benc::Element) -> Result<u16, Error> {
            match port {
                benc::Element::Integer(port) => {
                    port.try_into().map_err(|_| Error::ParseError("port not an integer".into()))
                }
                _ => Err(Error::ParseError("port not an integer".into())),
            }
        }

        let mut dict = to_text_dictionary(data)?;

        Ok(Self {
            id: dict.remove("id").ok_or(Error::ParseError("no id".into()))?.try_into()?,
            info_hash: dict
                .remove("info_hash")
                .ok_or(Error::ParseError("no info_hash".into()))?
                .try_into()?,
            port: if let Some(benc::Element::Integer(1i64)) = dict.remove("implied_port") {
                None
            } else {
                Some(
                    dict.remove("port")
                        .ok_or(Error::ParseError("no port".into()))
                        .and_then(parse_port)?,
                )
            },
            token: dict
                .remove("token")
                .ok_or(Error::ParseError("no token".into()))
                .and_then(parse_token)?,
        })
    }
}

// ------------------------------------------------------------------------------------------------

pub(super) struct ResponseMsg {
    data: BTreeMap<String, benc::Element>,
}

impl From<ResponseMsg> for benc::Element {
    fn from(msg: ResponseMsg) -> Self {
        Self::Dictionary(msg.data.into_iter().map(|(k, v)| (k.into(), v)).collect())
    }
}

impl TryFrom<benc::Element> for ResponseMsg {
    type Error = Error;

    fn try_from(value: benc::Element) -> Result<Self, Self::Error> {
        Ok(Self {
            data: to_text_dictionary(value)?,
        })
    }
}

#[derive(Debug)]
pub(super) struct PingResponse {
    pub(super) id: U160,
}

impl From<PingResponse> for ResponseMsg {
    fn from(response: PingResponse) -> Self {
        Self {
            data: [("id".into(), response.id.into())].into(),
        }
    }
}

impl TryFrom<ResponseMsg> for PingResponse {
    type Error = Error;

    fn try_from(msg: ResponseMsg) -> Result<Self, Self::Error> {
        let mut data = msg.data;
        Ok(Self {
            id: data.remove("id").ok_or(Error::ParseError("no id".into()))?.try_into()?,
        })
    }
}

#[derive(Debug)]
pub(super) struct FindNodeResponse {
    pub(super) id: U160,
    pub(super) nodes: Vec<(U160, SocketAddr)>,
}

impl From<FindNodeResponse> for ResponseMsg {
    fn from(response: FindNodeResponse) -> Self {
        let mut data: BTreeMap<String, benc::Element> = [("id".into(), response.id.into())].into();
        insert_nodes(&mut data, &response.nodes);
        if response.nodes.is_empty() {
            data.insert("nodes".into(), benc::Element::ByteString(Vec::new()));
        }
        Self { data }
    }
}

impl TryFrom<ResponseMsg> for FindNodeResponse {
    type Error = Error;

    fn try_from(mut msg: ResponseMsg) -> Result<Self, Self::Error> {
        Ok(Self {
            id: msg.data.remove("id").ok_or(Error::ParseError("no id".into()))?.try_into()?,
            nodes: remove_nodes(&mut msg.data)?.ok_or(Error::ParseError("no nodes".into()))?,
        })
    }
}

#[derive(Debug)]
pub(super) struct GetPeersResponse {
    pub(super) id: U160,
    pub(super) token: Option<Vec<u8>>,
    pub(super) nodes: Vec<(U160, SocketAddr)>,
    pub(super) peers: Vec<SocketAddr>,
}

impl From<GetPeersResponse> for ResponseMsg {
    fn from(response: GetPeersResponse) -> Self {
        let mut data: BTreeMap<String, benc::Element> = [("id".into(), response.id.into())].into();

        if !response.peers.is_empty() {
            data.insert(
                "values".into(),
                benc::Element::List(response.peers.iter().map(|peer| benc::Element::ByteString(compact(peer))).collect()),
            );
        }

        insert_nodes(&mut data, &response.nodes);

        if let Some(token) = response.token {
            data.insert("token".into(), benc::Element::ByteString(token));
        }

        Self { data }
    }
}

impl TryFrom<ResponseMsg> for GetPeersResponse {
    type Error = Error;

    fn try_from(mut msg: ResponseMsg) -> Result<Self, Self::Error> {
        let id: U160 =
            msg.data.remove("id").ok_or(Error::ParseError("no id".into()))?.try_into()?;

        let token = msg.data.remove("token").and_then(|token| match token {
            benc::Element::ByteString(bytes) => Some(bytes),
            _ => None,
        });

        // we parse both 'nodes' AND 'values' because of https://www.libtorrent.org/dht_extensions.html

        let nodes = remove_nodes(&mut msg.data)?.unwrap_or_default();

        let values = match msg.data.remove("values") {
            Some(benc::Element::List(peers)) => peers
                .iter()
                .filter_map(|peer| match peer {
                    benc::Element::ByteString(bytes) => Some(bytes.as_slice()),
                    _ => None,
                })
                .flat_map(parse_peers)
                .collect::<Vec<_>>(),
            Some(_) => return Err(Error::ParseError("values not a list".into())),
            None => Vec::new(),
        };

        Ok(Self {
            id,
            token,
            nodes,
            peers: values,
        })
    }
}

#[derive(Debug)]
pub(super) struct AnnouncePeerResponse {
    pub(super) id: U160,
}

impl From<AnnouncePeerResponse> for ResponseMsg {
    fn from(response: AnnouncePeerResponse) -> Self {
        Self {
            data: [("id".into(), response.id.into())].into(),
        }
    }
}

impl TryFrom<ResponseMsg> for AnnouncePeerResponse {
    type Error = Error;

    fn try_from(value: ResponseMsg) -> Result<Self, Self::Error> {
        let mut data = value.data;
        Ok(Self {
            id: data.remove("id").ok_or(Error::ParseError("no id".into()))?.try_into()?,
        })
    }
}

// ------------------------------------------------------------------------------------------------

const NODES_V4: &str = "nodes";
const NODES_V6: &str = "nodes6";

/// The address and the port as they are on the wire: 6 bytes for IPv4, 18 for IPv6 (BEP 32).
fn compact(addr: &SocketAddr) -> Vec<u8> {
    let mut buffer = match addr {
        SocketAddr::V4(addr) => addr.ip().octets().to_vec(),
        SocketAddr::V6(addr) => addr.ip().octets().to_vec(),
    };
    buffer.extend_from_slice(&addr.port().to_be_bytes());
    buffer
}

/// Peers from one string of `values`. There should be one, but some nodes join IPv4 peers.
fn parse_peers(bytes: &[u8]) -> Vec<SocketAddr> {
    if bytes.len() == 18 {
        net::SocketAddrV6BytesIter(bytes).map(SocketAddr::V6).collect()
    } else {
        net::SocketAddrV4BytesIter(bytes).map(SocketAddr::V4).collect()
    }
}

fn insert_nodes(data: &mut BTreeMap<String, benc::Element>, nodes: &[(U160, SocketAddr)]) {
    for (key, is_ipv6) in [(NODES_V4, false), (NODES_V6, true)] {
        let mut buffer = Vec::new();
        for (id, addr) in nodes.iter().filter(|(_, addr)| addr.is_ipv6() == is_ipv6) {
            buffer.extend_from_slice(id.as_raw_slice());
            buffer.extend_from_slice(&compact(addr));
        }
        if !buffer.is_empty() {
            data.insert(key.into(), benc::Element::ByteString(buffer));
        }
    }
}

/// Nodes of both families, or `None` if there is neither field.
fn remove_nodes(
    data: &mut BTreeMap<String, benc::Element>,
) -> Result<Option<Vec<(U160, SocketAddr)>>, Error> {
    fn parse_v4(chunk: &[u8; 26]) -> (U160, SocketAddr) {
        let Some((id, [a, b, c, d, port @ ..])) = chunk.split_first_chunk::<20>() else {
            unreachable!()
        };
        let port = port.try_into().map_or(0, u16::from_be_bytes);
        (U160::from(*id), SocketAddr::from((Ipv4Addr::new(*a, *b, *c, *d), port)))
    }

    fn parse_v6(chunk: &[u8; 38]) -> (U160, SocketAddr) {
        let Some((id, addr)) = chunk.split_first_chunk::<20>() else { unreachable!() };
        let Some((ip, port)) = addr.split_first_chunk::<16>() else { unreachable!() };
        let port = port.try_into().map_or(0, u16::from_be_bytes);
        (U160::from(*id), SocketAddr::from((Ipv6Addr::from(*ip), port)))
    }

    let mut nodes = None;
    for key in [NODES_V4, NODES_V6] {
        match data.remove(key) {
            Some(benc::Element::ByteString(bytes)) => {
                let nodes = nodes.get_or_insert_with(Vec::new);
                if key == NODES_V4 {
                    nodes.extend(bytes.as_chunks::<26>().0.iter().map(parse_v4));
                } else {
                    nodes.extend(bytes.as_chunks::<38>().0.iter().map(parse_v6));
                }
            }
            Some(_) => return Err(Error::ParseError("nodes not a byte string".into())),
            None => {}
        }
    }
    Ok(nodes)
}

fn to_text_dictionary(data: benc::Element) -> Result<BTreeMap<String, benc::Element>, Error> {
    match data {
        benc::Element::Dictionary(d) => Ok(benc::convert_dictionary(d)),
        _ => Err(Error::ParseError("not a dictionary".into())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::Ipv4Addr;

    #[test]
    fn test_encode_error() {
        let msg = Message {
            transaction_id: Vec::from(b"aa"),
            version: None,
            data: MessageData::Error(ErrorMsg {
                error_code: ErrorCode::Generic,
                error_msg: "A Generic Error Ocurred".to_owned(),
            }),
        };
        let bencoded = benc::Element::from(msg);
        assert_eq!(bencoded.encode(), b"d1:eli201e23:A Generic Error Ocurrede1:t2:aa1:y1:ee");
    }

    #[test]
    fn test_decode_error() {
        let bencoded =
            benc::Element::from_bytes(b"d1:eli201e23:A Generic Error Ocurrede1:t2:aa1:y1:ee")
                .unwrap();
        let msg = Message::try_from(bencoded).unwrap();
        assert_eq!(msg.transaction_id, Vec::from(b"aa"));
        assert_eq!(msg.version, None);
        if let MessageData::Error(error) = msg.data {
            assert_eq!(error.error_code, ErrorCode::Generic);
            assert_eq!(error.error_msg, "A Generic Error Ocurred");
        } else {
            panic!("unexpected message type");
        }
    }

    #[test]
    fn test_encode_ping_query() {
        let msg = Message {
            transaction_id: Vec::from(b"aa"),
            version: None,
            data: MessageData::Query(QueryMsg::Ping(PingArgs {
                id: U160::from(*b"abcdefghij0123456789"),
            })),
        };
        let bencoded = benc::Element::from(msg);
        assert_eq!(bencoded.encode(), b"d1:ad2:id20:abcdefghij0123456789e1:q4:ping1:t2:aa1:y1:qe");
    }

    #[test]
    fn test_decode_ping_query() {
        let bencoded =
            benc::Element::from_bytes(b"d1:ad2:id20:abcdefghij0123456789e1:q4:ping1:t2:aa1:y1:qe")
                .unwrap();
        let msg = Message::try_from(bencoded).unwrap();
        assert_eq!(msg.transaction_id, Vec::from(b"aa"));
        assert_eq!(msg.version, None);
        if let MessageData::Query(QueryMsg::Ping(ping)) = msg.data {
            assert_eq!(ping.id, U160::from(*b"abcdefghij0123456789"));
        } else {
            panic!("unexpected message type");
        }
    }

    #[test]
    fn test_encode_ping_response() {
        let msg = Message {
            transaction_id: Vec::from(b"aa"),
            version: None,
            data: MessageData::Response(
                PingResponse {
                    id: U160::from(*b"mnopqrstuvwxyz123456"),
                }
                .into(),
            ),
        };
        let bencoded = benc::Element::from(msg);
        assert_eq!(bencoded.encode(), b"d1:rd2:id20:mnopqrstuvwxyz123456e1:t2:aa1:y1:re");
    }

    #[test]
    fn test_decode_ping_response() {
        let bencoded =
            benc::Element::from_bytes(b"d1:rd2:id20:mnopqrstuvwxyz123456e1:t2:aa1:y1:re").unwrap();
        let msg = Message::try_from(bencoded).unwrap();
        assert_eq!(msg.transaction_id, Vec::from(b"aa"));
        assert_eq!(msg.version, None);
        if let MessageData::Response(msg) = msg.data {
            let ping_response = PingResponse::try_from(msg).unwrap();
            assert_eq!(ping_response.id, U160::from(*b"mnopqrstuvwxyz123456"));
        } else {
            panic!("unexpected message type");
        }
    }

    #[test]
    fn test_encode_find_node_query() {
        let msg = Message {
            transaction_id: Vec::from(b"aa"),
            version: None,
            data: MessageData::Query(QueryMsg::FindNode(FindNodeArgs {
                id: U160::from(*b"abcdefghij0123456789"),
                target: U160::from(*b"mnopqrstuvwxyz123456"),
                want: Want::default(),
            })),
        };
        let bencoded = benc::Element::from(msg);
        assert_eq!(
            bencoded.encode(),
            b"d1:ad2:id20:abcdefghij01234567896:target20:mnopqrstuvwxyz123456e1:q9:find_node1:t2:aa1:y1:qe"
        );
    }

    #[test]
    fn test_decode_find_node_query() {
        let bencoded = benc::Element::from_bytes(
            b"d1:ad2:id20:abcdefghij01234567896:target20:mnopqrstuvwxyz123456e1:q9:find_node1:t2:aa1:y1:qe",
        )
        .unwrap();
        let msg = Message::try_from(bencoded).unwrap();
        assert_eq!(msg.transaction_id, Vec::from(b"aa"));
        assert_eq!(msg.version, None);
        if let MessageData::Query(QueryMsg::FindNode(find_node)) = msg.data {
            assert_eq!(find_node.id, U160::from(*b"abcdefghij0123456789"));
            assert_eq!(find_node.target, U160::from(*b"mnopqrstuvwxyz123456"));
        } else {
            panic!("unexpected message type");
        }
    }

    #[test]
    fn test_encode_find_node_response() {
        let msg = Message {
            transaction_id: Vec::from(b"aa"),
            version: None,
            data: MessageData::Response(
                FindNodeResponse {
                    id: U160::from(*b"0123456789abcdefghij"),
                    nodes: [(
                        U160::from(*b"mnopqrstuvwxyz123456"),
                        SocketAddr::from((Ipv4Addr::LOCALHOST, 6666)),
                    )]
                    .into(),
                }
                .into(),
            ),
        };
        let bencoded = benc::Element::from(msg);
        assert_eq!(
            bencoded.encode(),
            b"d1:rd2:id20:0123456789abcdefghij5:nodes26:mnopqrstuvwxyz123456\x7F\x00\x00\x01\x1A\x0Ae1:t2:aa1:y1:re"
        );
    }

    #[test]
    fn test_decode_find_node_response() {
        let bencoded = benc::Element::from_bytes(
            b"d1:rd2:id20:0123456789abcdefghij5:nodes26:mnopqrstuvwxyz123456\x7F\x00\x00\x01\x1A\x0Ae1:t2:aa1:y1:re",
        )
        .unwrap();
        let msg = Message::try_from(bencoded).unwrap();
        assert_eq!(msg.transaction_id, Vec::from(b"aa"));
        assert_eq!(msg.version, None);
        if let MessageData::Response(msg) = msg.data {
            let find_node_response = FindNodeResponse::try_from(msg).unwrap();
            assert_eq!(find_node_response.id, U160::from(*b"0123456789abcdefghij"));
            assert_eq!(
                find_node_response.nodes,
                vec![(
                    U160::from(*b"mnopqrstuvwxyz123456"),
                    SocketAddr::from((Ipv4Addr::LOCALHOST, 6666))
                )]
            );
        } else {
            panic!("unexpected message type");
        }
    }

    #[test]
    fn test_encode_get_peers_query() {
        let msg = Message {
            transaction_id: Vec::from(b"aa"),
            version: None,
            data: MessageData::Query(QueryMsg::GetPeers(GetPeersArgs {
                id: U160::from(*b"abcdefghij0123456789"),
                info_hash: U160::from(*b"mnopqrstuvwxyz123456"),
                want: Want::default(),
            })),
        };
        let bencoded = benc::Element::from(msg);
        assert_eq!(
            bencoded.encode(),
            b"d1:ad2:id20:abcdefghij01234567899:info_hash20:mnopqrstuvwxyz123456e1:q9:get_peers1:t2:aa1:y1:qe"
        );
    }

    #[test]
    fn test_decode_get_peers_query() {
        let bencoded = benc::Element::from_bytes(
            b"d1:ad2:id20:abcdefghij01234567899:info_hash20:mnopqrstuvwxyz123456e1:q9:get_peers1:t2:aa1:y1:qe",
        )
        .unwrap();
        let msg = Message::try_from(bencoded).unwrap();
        assert_eq!(msg.transaction_id, Vec::from(b"aa"));
        assert_eq!(msg.version, None);
        if let MessageData::Query(QueryMsg::GetPeers(get_peers)) = msg.data {
            assert_eq!(get_peers.id, U160::from(*b"abcdefghij0123456789"));
            assert_eq!(get_peers.info_hash, U160::from(*b"mnopqrstuvwxyz123456"));
        } else {
            panic!("unexpected message type");
        }
    }

    #[test]
    fn test_encode_get_peers_response() {
        // only peers
        let msg = Message {
            transaction_id: Vec::from(b"aa"),
            version: None,
            data: MessageData::Response(
                GetPeersResponse {
                    id: U160::from(*b"abcdefghij0123456789"),
                    token: Some(Vec::from(b"aoeusnth")),
                    peers: [
                        SocketAddr::from((Ipv4Addr::LOCALHOST, 6666)),
                        SocketAddr::from((Ipv4Addr::LOCALHOST, 7777)),
                    ]
                    .into(),
                    nodes: Vec::new(),
                }
                .into(),
            ),
        };
        let bencoded = benc::Element::from(msg);
        assert_eq!(
            bencoded.encode(),
            b"d1:rd2:id20:abcdefghij01234567895:token8:aoeusnth6:valuesl6:\x7F\x00\x00\x01\x1A\x0A6:\x7F\x00\x00\x01\x1E\x61ee1:t2:aa1:y1:re"
        );

        // only nodes
        let msg = Message {
            transaction_id: Vec::from(b"aa"),
            version: None,
            data: MessageData::Response(
                GetPeersResponse {
                    id: U160::from(*b"abcdefghij0123456789"),
                    token: None,
                    nodes: [
                        (
                            U160::from(*b"abcdefghij0123456789"),
                            SocketAddr::from((Ipv4Addr::LOCALHOST, 6666)),
                        ),
                        (
                            U160::from(*b"mnopqrstuvwxyz123456"),
                            SocketAddr::from((Ipv4Addr::LOCALHOST, 7777)),
                        ),
                    ]
                    .into(),
                    peers: Vec::new(),
                }
                .into(),
            ),
        };
        let bencoded = benc::Element::from(msg);
        assert_eq!(
            bencoded.encode(),
            b"d1:rd2:id20:abcdefghij01234567895:nodes52:abcdefghij0123456789\x7F\x00\x00\x01\x1A\x0Amnopqrstuvwxyz123456\x7F\x00\x00\x01\x1E\x61e1:t2:aa1:y1:re"
        );

        // both nodes and peers
        let msg = Message {
            transaction_id: Vec::from(b"aa"),
            version: None,
            data: MessageData::Response(
                GetPeersResponse {
                    id: U160::from(*b"abcdefghij0123456789"),
                    token: None,
                    nodes: [
                        (
                            U160::from(*b"abcdefghij0123456789"),
                            SocketAddr::from((Ipv4Addr::LOCALHOST, 6666)),
                        ),
                        (
                            U160::from(*b"mnopqrstuvwxyz123456"),
                            SocketAddr::from((Ipv4Addr::LOCALHOST, 7777)),
                        ),
                    ]
                    .into(),
                    peers: [
                        SocketAddr::from((Ipv4Addr::LOCALHOST, 6666)),
                        SocketAddr::from((Ipv4Addr::LOCALHOST, 7777)),
                    ]
                    .into(),
                }
                .into(),
            ),
        };
        let bencoded = benc::Element::from(msg);
        assert_eq!(
            bencoded.encode(),
            b"d1:rd2:id20:abcdefghij01234567895:nodes52:abcdefghij0123456789\x7F\x00\x00\x01\x1A\x0Amnopqrstuvwxyz123456\x7F\x00\x00\x01\x1E\x616:valuesl6:\x7F\x00\x00\x01\x1A\x0A6:\x7F\x00\x00\x01\x1E\x61ee1:t2:aa1:y1:re"
        );
    }

    #[test]
    fn test_decode_get_peers_response() {
        let bencoded = benc::Element::from_bytes(b"d1:rd2:id20:abcdefghij01234567895:token8:aoeusnth6:valuesl6:\x7F\x00\x00\x01\x1A\x0A6:\x7F\x00\x00\x01\x1E\x61ee1:t2:aa1:y1:re").unwrap();
        let msg = Message::try_from(bencoded).unwrap();
        assert_eq!(msg.transaction_id, Vec::from(b"aa"));
        assert_eq!(msg.version, None);
        if let MessageData::Response(msg) = msg.data {
            let get_peers_response = GetPeersResponse::try_from(msg).unwrap();
            assert_eq!(get_peers_response.id, U160::from(*b"abcdefghij0123456789"));
            assert_eq!(get_peers_response.token, Some(Vec::from(b"aoeusnth")));
            assert_eq!(
                get_peers_response.peers,
                vec![
                    SocketAddr::from((Ipv4Addr::LOCALHOST, 6666)),
                    SocketAddr::from((Ipv4Addr::LOCALHOST, 7777))
                ]
            );
            assert_eq!(get_peers_response.nodes, Vec::new());
        } else {
            panic!("unexpected message type");
        }

        let bencoded = benc::Element::from_bytes(b"d1:rd2:id20:abcdefghij01234567895:token8:aoeusnth6:valuesl12:\x7F\x00\x00\x01\x1A\x0A\x7F\x00\x00\x01\x1E\x61ee1:t2:aa1:y1:re").unwrap();
        let msg = Message::try_from(bencoded).unwrap();
        assert_eq!(msg.transaction_id, Vec::from(b"aa"));
        assert_eq!(msg.version, None);
        if let MessageData::Response(msg) = msg.data {
            let get_peers_response = GetPeersResponse::try_from(msg).unwrap();
            assert_eq!(get_peers_response.id, U160::from(*b"abcdefghij0123456789"));
            assert_eq!(get_peers_response.token, Some(Vec::from(b"aoeusnth")));
            assert_eq!(
                get_peers_response.peers,
                vec![
                    SocketAddr::from((Ipv4Addr::LOCALHOST, 6666)),
                    SocketAddr::from((Ipv4Addr::LOCALHOST, 7777))
                ]
            );
            assert_eq!(get_peers_response.nodes, Vec::new());
        } else {
            panic!("unexpected message type");
        }

        let bencoded = benc::Element::from_bytes(b"d1:rd2:id20:abcdefghij01234567895:nodes52:abcdefghij0123456789\x7F\x00\x00\x01\x1A\x0Amnopqrstuvwxyz123456\x7F\x00\x00\x01\x1E\x61e1:t2:aa1:y1:re").unwrap();
        let msg = Message::try_from(bencoded).unwrap();
        assert_eq!(msg.transaction_id, Vec::from(b"aa"));
        assert_eq!(msg.version, None);
        if let MessageData::Response(msg) = msg.data {
            let get_peers_response = GetPeersResponse::try_from(msg).unwrap();
            assert_eq!(get_peers_response.id, U160::from(*b"abcdefghij0123456789"));
            assert_eq!(get_peers_response.token, None);
            assert_eq!(
                get_peers_response.nodes,
                vec![
                    (
                        U160::from(*b"abcdefghij0123456789"),
                        SocketAddr::from((Ipv4Addr::LOCALHOST, 6666))
                    ),
                    (
                        U160::from(*b"mnopqrstuvwxyz123456"),
                        SocketAddr::from((Ipv4Addr::LOCALHOST, 7777))
                    ),
                ]
            );
            assert_eq!(get_peers_response.peers, Vec::new());
        } else {
            panic!("unexpected message type");
        }

        let bencoded = benc::Element::from_bytes(b"d1:rd2:id20:abcdefghij01234567895:nodes52:abcdefghij0123456789\x7F\x00\x00\x01\x1A\x0Amnopqrstuvwxyz123456\x7F\x00\x00\x01\x1E\x616:valuesl6:\x7F\x00\x00\x01\x1A\x0A6:\x7F\x00\x00\x01\x1E\x61ee1:t2:aa1:y1:re").unwrap();
        let msg = Message::try_from(bencoded).unwrap();
        assert_eq!(msg.transaction_id, Vec::from(b"aa"));
        assert_eq!(msg.version, None);
        if let MessageData::Response(msg) = msg.data {
            let get_peers_response = GetPeersResponse::try_from(msg).unwrap();
            assert_eq!(get_peers_response.id, U160::from(*b"abcdefghij0123456789"));
            assert_eq!(get_peers_response.token, None);
            assert_eq!(
                get_peers_response.nodes,
                vec![
                    (
                        U160::from(*b"abcdefghij0123456789"),
                        SocketAddr::from((Ipv4Addr::LOCALHOST, 6666))
                    ),
                    (
                        U160::from(*b"mnopqrstuvwxyz123456"),
                        SocketAddr::from((Ipv4Addr::LOCALHOST, 7777))
                    ),
                ]
            );
            assert_eq!(
                get_peers_response.peers,
                vec![
                    SocketAddr::from((Ipv4Addr::LOCALHOST, 6666)),
                    SocketAddr::from((Ipv4Addr::LOCALHOST, 7777))
                ]
            );
        } else {
            panic!("unexpected message type");
        }
    }

    #[test]
    fn test_encode_announce_peer_query() {
        let msg = Message {
            transaction_id: Vec::from(b"aa"),
            version: None,
            data: MessageData::Query(QueryMsg::AnnouncePeer(AnnouncePeerArgs {
                id: U160::from(*b"abcdefghij0123456789"),
                info_hash: U160::from(*b"mnopqrstuvwxyz123456"),
                port: Some(6881),
                token: Vec::from(b"aoeusnth"),
            })),
        };
        let bencoded = benc::Element::from(msg);
        assert_eq!(
            bencoded.encode(),
            b"d1:ad2:id20:abcdefghij01234567899:info_hash20:mnopqrstuvwxyz1234564:porti6881e5:token8:aoeusnthe1:q13:announce_peer1:t2:aa1:y1:qe"
        );

        let msg = Message {
            transaction_id: Vec::from(b"aa"),
            version: None,
            data: MessageData::Query(QueryMsg::AnnouncePeer(AnnouncePeerArgs {
                id: U160::from(*b"abcdefghij0123456789"),
                info_hash: U160::from(*b"mnopqrstuvwxyz123456"),
                port: None,
                token: Vec::from(b"aoeusnth"),
            })),
        };
        let bencoded = benc::Element::from(msg);
        assert_eq!(
            bencoded.encode(),
            b"d1:ad2:id20:abcdefghij012345678912:implied_porti1e9:info_hash20:mnopqrstuvwxyz1234564:porti0e5:token8:aoeusnthe1:q13:announce_peer1:t2:aa1:y1:qe"
        );
    }

    #[test]
    fn test_decode_announce_peer_query() {
        let bencoded = benc::Element::from_bytes(
            b"d1:ad2:id20:abcdefghij01234567899:info_hash20:mnopqrstuvwxyz1234564:porti6881e5:token8:aoeusnthe1:q13:announce_peer1:t2:aa1:y1:qe",
        )
        .unwrap();
        let msg = Message::try_from(bencoded).unwrap();
        assert_eq!(msg.transaction_id, Vec::from(b"aa"));
        assert_eq!(msg.version, None);
        if let MessageData::Query(QueryMsg::AnnouncePeer(announce_peer)) = msg.data {
            assert_eq!(announce_peer.id, U160::from(*b"abcdefghij0123456789"));
            assert_eq!(announce_peer.info_hash, U160::from(*b"mnopqrstuvwxyz123456"));
            assert_eq!(announce_peer.port, Some(6881));
            assert_eq!(announce_peer.token, Vec::from(b"aoeusnth"));
        } else {
            panic!("unexpected message type");
        }

        let bencoded = benc::Element::from_bytes(
            b"d1:ad2:id20:abcdefghij012345678912:implied_porti1e9:info_hash20:mnopqrstuvwxyz1234564:porti0e5:token8:aoeusnthe1:q13:announce_peer1:t2:aa1:y1:qe",
        )
        .unwrap();
        let msg = Message::try_from(bencoded).unwrap();
        assert_eq!(msg.transaction_id, Vec::from(b"aa"));
        assert_eq!(msg.version, None);
        if let MessageData::Query(QueryMsg::AnnouncePeer(announce_peer)) = msg.data {
            assert_eq!(announce_peer.id, U160::from(*b"abcdefghij0123456789"));
            assert_eq!(announce_peer.info_hash, U160::from(*b"mnopqrstuvwxyz123456"));
            assert_eq!(announce_peer.port, None);
            assert_eq!(announce_peer.token, Vec::from(b"aoeusnth"));
        } else {
            panic!("unexpected message type");
        }
    }

    #[test]
    fn test_encode_announce_peer_response() {
        let msg = Message {
            transaction_id: Vec::from(b"aa"),
            version: None,
            data: MessageData::Response(
                AnnouncePeerResponse {
                    id: U160::from(*b"mnopqrstuvwxyz123456"),
                }
                .into(),
            ),
        };
        let bencoded = benc::Element::from(msg);
        assert_eq!(bencoded.encode(), b"d1:rd2:id20:mnopqrstuvwxyz123456e1:t2:aa1:y1:re");
    }

    #[test]
    fn test_decode_announce_peer_response() {
        let bencoded =
            benc::Element::from_bytes(b"d1:rd2:id20:mnopqrstuvwxyz123456e1:t2:aa1:y1:re").unwrap();
        let msg = Message::try_from(bencoded).unwrap();
        assert_eq!(msg.transaction_id, Vec::from(b"aa"));
        assert_eq!(msg.version, None);
        if let MessageData::Response(msg) = msg.data {
            let announce_peer_response = AnnouncePeerResponse::try_from(msg).unwrap();
            assert_eq!(announce_peer_response.id, U160::from(*b"mnopqrstuvwxyz123456"));
        } else {
            panic!("unexpected message type");
        }
    }

    #[test]
    fn test_find_node_query_for_both_families() {
        let msg = Message {
            transaction_id: Vec::from(b"aa"),
            version: None,
            data: MessageData::Query(QueryMsg::FindNode(FindNodeArgs {
                id: U160::from(*b"abcdefghij0123456789"),
                target: U160::from(*b"mnopqrstuvwxyz123456"),
                want: Want::BOTH,
            })),
        };
        let bencoded = benc::Element::from(msg).encode();
        assert_eq!(
            bencoded,
            b"d1:ad2:id20:abcdefghij01234567896:target20:mnopqrstuvwxyz1234564:wantl2:n42:n6ee1:q9:find_node1:t2:aa1:y1:qe"
        );
        let msg = Message::try_from(benc::Element::from_bytes(&bencoded).unwrap()).unwrap();
        let MessageData::Query(QueryMsg::FindNode(query)) = msg.data else { panic!() };
        assert_eq!(query.want, Want::BOTH);

        let only_ipv6 = Want {
            ipv4: false,
            ipv6: true,
        };
        for (want, over_ipv4, over_ipv6) in [
            (Want::default(), [true, false], [false, true]),
            (Want::BOTH, [true, true], [true, true]),
            (only_ipv6, [false, true], [false, true]),
        ] {
            assert_eq!([false, true].map(|is_ipv6| want.includes(is_ipv6, false)), over_ipv4);
            assert_eq!([false, true].map(|is_ipv6| want.includes(is_ipv6, true)), over_ipv6);
        }
    }

    #[test]
    fn test_ipv6_nodes_and_peers() {
        let v4 = SocketAddr::from((Ipv4Addr::LOCALHOST, 6666));
        let v6 = SocketAddr::from((Ipv6Addr::LOCALHOST, 6666));
        let (id, id4, id6) = (U160::from([b'i'; 20]), U160::from([b'4'; 20]), U160::from([b'6'; 20]));
        let compact_v6 = b"\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\x01\x1A\x0A";

        let encoded = benc::Element::from(ResponseMsg::from(GetPeersResponse {
            id,
            token: None,
            nodes: vec![(id6, v6), (id4, v4)],
            peers: vec![v6, v4],
        }))
        .encode();
        let expected = [
            b"d2:id20:iiiiiiiiiiiiiiiiiiii5:nodes26:44444444444444444444\x7F\0\0\x01\x1A\x0A".as_slice(),
            b"6:nodes638:66666666666666666666".as_slice(),
            compact_v6.as_slice(),
            b"6:valuesl18:".as_slice(),
            compact_v6.as_slice(),
            b"6:\x7F\0\0\x01\x1A\x0Aee".as_slice(),
        ]
        .concat();
        assert_eq!(encoded, expected);

        let data = to_text_dictionary(benc::Element::from_bytes(&encoded).unwrap()).unwrap();
        let response = GetPeersResponse::try_from(ResponseMsg { data }).unwrap();
        assert_eq!(response.nodes, vec![(id4, v4), (id6, v6)]);
        assert_eq!(response.peers, vec![v6, v4]);

        // a node that has only IPv6 does not send the old field
        let data = to_text_dictionary(ResponseMsg::from(FindNodeResponse { id, nodes: vec![(id6, v6)] }).into());
        let data = data.unwrap();
        assert!(!data.contains_key(NODES_V4));
        let response = FindNodeResponse::try_from(ResponseMsg { data }).unwrap();
        assert_eq!(response.nodes, vec![(id6, v6)]);
    }
}
