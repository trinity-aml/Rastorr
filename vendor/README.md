# Patched crates

The crates of mtorrent are version 0.10.2 from crates.io (Apache-2.0,
<https://github.com/DanglingPointer/mtorrent>), fuser is version 0.23.0 (MIT,
<https://github.com/cberner/fuser>).

## mtorrent-utils

In `src/net.rs` the addresses of this computer come from `if-addrs`, as `sysinfo` does not compile for
iOS.

In `src/upnp.rs` the end of the server does not wait for the search for a router, which takes 5 s. A port
is opened again after half of the time it is open for, and if that fails, the router is searched again
after 10 s, then after longer and longer pauses of up to 10 minutes: the original gave up, so that the
port stayed closed after a restart of the router.

In `src/fifo_set.rs` a `BoundedFifoSet` takes memory as it grows. The original reserved the whole of it
at once, about 20 MB for every search in the DHT.

## mtorrent-base

In `src/trackers/http.rs` requests to trackers are not bound to an interface on FreeBSD, where
reqwest cannot do it.

In `src/utp` connections are told apart by the address of the peer and the connection ID, as
[BEP 29](https://www.bittorrent.org/beps/bep_0029.html) says. The original knows only the address: a
peer could not have a connection for each of two torrents, and a packet with another ID ended the
one there was. The unit tests run in a copy, as those of `mtorrent-dht` below.

In `src/pwp/channels.rs` messages may have 256 KiB, as in the Go server: the bitfield of a torrent with
more than 135,000 pieces is longer than the 16 KiB of the original, which closed the connection. And a
message that a peer does not take within two minutes ends the connection, which otherwise stayed for
good, with all that belongs to it, even after its channels were dropped.

## mtorrent-dht

The original works only over IPv4. Changes:

- IPv6 ([BEP 32](https://www.bittorrent.org/beps/bep_0032.html)): `nodes6`, peers with IPv6
  addresses and `want`, in queries and in answers. A `Processor` serves one version of IP, that of
  `own_ip`; its state is saved in `.mtorrent_dht6` for IPv6.
- `Processor::introduce` links the IPv4 and the IPv6 node: each passes on the nodes of the other
  version it hears of. Hardly any well-known node answers over IPv6, so most are found this way.
- The ID fits the public address, if that is known ([BEP 42](https://www.bittorrent.org/beps/bep_0042.html)).
- Bootstrapping looks up names without blocking the thread, lets searches start 2 s after the first
  node has answered instead of waiting for 200 nodes or 10 s, and is repeated while no nodes are
  known, e.g. if the server starts before the network is up.
- `Processor::set_lookup` replaces the way in which the names of the first nodes are looked up, as the
  name server of the system may not work.
- `FindPeers` searches also if the peers that are known already fill the channel of the caller. The
  original then sent only these, which may be gone for long. Peers are forgotten after 45 minutes.
- The state is written to another file first, which then takes the place of the old one: a full disk or
  a crash leaves the old one as it was.
- `OutboundQueries::counted_in` counts nodes and queries in a `Stats` that other threads can read, for
  the page `/stat`.

`tests/dht.rs` checks nodes of both versions together. The unit tests of the crate need a copy
outside this project, with `mtorrent-utils` next to it:

    printf '\n[workspace]\n[patch.crates-io]\nmtorrent-utils = { path = "../mtorrent-utils" }\n' >> Cargo.toml
    cargo test

## fuser

`src/interrupt.rs` and `src/session.rs` take `AtomicU64` from `portable-atomic`: the standard library
has none for ARMv5 and 32-bit MIPS. The tests of the crate are left out, and `Cargo.toml` allows
unused code: Cargo hides such warnings only for crates that it downloads.
