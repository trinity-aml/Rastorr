//! Accepts encrypted connections (Message Stream Encryption).
//!
//! mtorrent has this too, but it must be told the torrent beforehand, while a server with several
//! torrents only learns it from the handshake. It also fails if the peer sends its BitTorrent
//! handshake along with the encryption handshake, which most clients do.

use super::stream::{Encrypted, Rc4, Stream};
use crate::config::InfoHash;
use crypto_bigint::modular::ConstMontyForm;
use crypto_bigint::{Encoding, U768, const_monty_params};
use sha1::{Digest, Sha1};
use std::io;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

const_monty_params!(
    Prime,
    U768,
    "FFFFFFFFFFFFFFFFC90FDAA22168C234C4C6628B80DC1CD129024E088A67CC74020BBEA63B139B22514A08798E3404DDEF9519B3CD3A431B302B0A6DF25F14374FE1356D6D51C245E485B576625E7EC6F44C42E9A63A36210000000000090563"
);

const MAX_PADDING: usize = 512;
const PLAINTEXT: u32 = 1;
const RC4: u32 = 2;

fn sha1(parts: &[&[u8]]) -> [u8; 20] {
    let mut hasher = Sha1::new();
    parts.iter().for_each(|part| hasher.update(part));
    hasher.finalize().into()
}

fn cipher(name: &[u8], secret: &[u8], hash: InfoHash) -> Rc4 {
    let mut cipher = Rc4::new(&sha1(&[name, secret, &hash.0]));
    cipher.apply(&mut [0; 1024]);
    cipher
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

/// Does the handshake for a peer that connected to us. `hashes` are the torrents it may ask for.
///
/// With `only_rc4` peers that want nothing but an obfuscated handshake are turned away.
pub async fn accept(mut stream: Stream, hashes: &[InfoHash], only_rc4: bool) -> io::Result<(Stream, InfoHash)> {
    let mut public_key = [0; 96];
    stream.read_exact(&mut public_key).await?;
    let private = U768::from_be_bytes(rand::random::<[u8; 96]>().into());
    let power = |base: U768| ConstMontyForm::<Prime, _>::new(&base).pow(&private).retrieve().to_be_bytes();
    let secret = power(U768::from_be_bytes(public_key.into()));
    let secret: &[u8] = secret.as_ref();

    let mut answer: Vec<u8> = AsRef::<[u8]>::as_ref(&power(U768::from_u8(2))).to_vec();
    answer.extend(padding());
    stream.write_all(&answer).await?;
    stream.flush().await?;

    skip_through(&mut stream, &sha1(&[b"req1", secret])).await?;
    let mut request = [0; 20];
    stream.read_exact(&mut request).await?;
    let mask = sha1(&[b"req3", secret]);
    let is_requested = |hash: &&InfoHash| sha1(&[b"req2", &hash.0]).iter().zip(mask).map(|(a, b)| a ^ b).eq(request);
    let hash = *hashes.iter().find(is_requested).ok_or_else(|| invalid("unknown torrent"))?;

    let mut incoming = cipher(b"keyA", secret, hash);
    let mut outgoing = cipher(b"keyB", secret, hash);
    let mut head = [0; 14];
    stream.read_exact(&mut head).await?;
    incoming.apply(&mut head);
    let [zeros @ .., p0, p1, p2, p3, l0, l1] = head;
    if zeros != [0; 8] {
        return Err(invalid("bad verification constant"));
    }
    let provided = u32::from_be_bytes([p0, p1, p2, p3]);
    let selected = match () {
        () if provided & RC4 != 0 => RC4,
        () if provided & PLAINTEXT != 0 && !only_rc4 => PLAINTEXT,
        () => return Err(invalid("no common encryption method")),
    };
    let padding_length = usize::from(u16::from_be_bytes([l0, l1]));
    if padding_length > MAX_PADDING {
        return Err(invalid("too much padding"));
    }
    // the padding is followed by the length of the data that came with the handshake
    let mut rest = vec![0; padding_length + 2];
    stream.read_exact(&mut rest).await?;
    incoming.apply(&mut rest);
    let mut early_data = vec![0; usize::from(u16::from_be_bytes([rest[padding_length], rest[padding_length + 1]]))];

    let mut answer = vec![0; 8];
    answer.extend(selected.to_be_bytes());
    answer.extend([0, 0]);
    outgoing.apply(&mut answer);
    stream.write_all(&answer).await?;
    stream.flush().await?;

    stream.read_exact(&mut early_data).await?;
    incoming.apply(&mut early_data);
    let route = stream.route;
    let mut stream = match selected {
        RC4 => Stream::new(Encrypted { io: stream, incoming, outgoing }).over(route),
        _ => stream,
    };
    stream.unread(&early_data);
    Ok((stream, hash))
}

fn padding() -> Vec<u8> {
    let length = usize::from(rand::random::<u16>()) % MAX_PADDING;
    (0..length).map(|_| rand::random()).collect()
}

/// Reads up to and including `mark`, which comes after at most `MAX_PADDING` other bytes.
async fn skip_through(stream: &mut Stream, mark: &[u8; 20]) -> io::Result<()> {
    let mut read = vec![0; mark.len()];
    stream.read_exact(&mut read).await?;
    while !read.ends_with(mark) {
        if read.len() == MAX_PADDING + mark.len() {
            return Err(invalid("no common secret"));
        }
        // a mark that ends later may have begun already
        let known = (0..mark.len()).rev().find(|n| read.ends_with(&mark[..*n])).unwrap_or(0);
        let start = read.len();
        read.resize((start + mark.len() - known).min(MAX_PADDING + mark.len()), 0);
        stream.read_exact(&mut read[start..]).await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use mtorrent_base::pe;
    use tokio::io::duplex;

    const HASHES: [InfoHash; 3] = [InfoHash([1; 20]), InfoHash([2; 20]), InfoHash([3; 20])];

    #[tokio::test]
    async fn accepts_peers_with_early_data() {
        for (early_data, round) in [(&b"\x13BitTorrent protocol"[..], 0), (b"", 1), (&[7; 3000], 2)].repeat(5) {
            let (ours, theirs) = duplex(200);
            let connect = async {
                let mut stream = Stream::new(theirs);
                let hash = HASHES[round].0;
                let crypto = pe::outbound_handshake(&mut stream, &hash, early_data).await.unwrap().expect("RC4 is preferred");
                let mut stream = pe::EncryptingWriter::new(stream, crypto.encryptor);
                stream.write_all(b"more").await.unwrap();
                stream.flush().await.unwrap();
                let (stream, _) = stream.into_parts();
                let mut answer = [0; 6];
                pe::DecryptingReader::new(stream, crypto.decryptor).read_exact(&mut answer).await.unwrap();
                assert_eq!(&answer, b"answer");
            };
            let accept = async {
                let (mut stream, hash) = accept(Stream::new(ours), &HASHES, true).await.unwrap();
                assert_eq!(hash, HASHES[round]);
                let mut received = vec![0; early_data.len() + 4];
                stream.read_exact(&mut received).await.unwrap();
                assert_eq!(received, [early_data, b"more"].concat());
                stream.write_all(b"answer").await.unwrap();
                stream.flush().await.unwrap();
            };
            tokio::join!(connect, accept);
        }
    }

    #[tokio::test]
    async fn rejects_unknown_torrents_and_noise() {
        let (ours, theirs) = duplex(10_000);
        let mut theirs = Stream::new(theirs);
        let connect = pe::outbound_handshake(&mut theirs, &[9; 20], &b""[..]);
        let accept_it = async {
            let err = accept(Stream::new(ours), &HASHES, false).await.err().unwrap();
            assert_eq!(err.to_string(), "unknown torrent");
        };
        let (result, ()) = tokio::join!(connect, accept_it);
        assert!(result.is_err());

        let (ours, mut theirs) = duplex(10_000);
        theirs.write_all(&[0x55; 2000]).await.unwrap();
        let err = accept(Stream::new(ours), &HASHES, false).await.err().unwrap();
        assert_eq!(err.to_string(), "no common secret");
    }
}
