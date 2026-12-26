//! Torrent files and magnet links.

use super::bencode::{BencodeError, Dict, Value};
use super::names;
use crate::config::{InfoHash, TorrentRecord};
use bytes::Bytes;
use percent_encoding::percent_decode_str;
use sha1::{Digest, Sha1};
use std::fmt;
use std::sync::Arc;

/// Larger pieces do not occur in practice, and each needs a buffer of its size.
const MAX_PIECE_LENGTH: u64 = 512 << 20;

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum MetainfoError {
    #[error("bencode: {0}")]
    Bencode(#[from] BencodeError),
    #[error("not a torrent file")]
    NotTorrent,
    #[error("torrents of version 2 without version 1 data are not supported")]
    VersionTwo,
    #[error("invalid torrent: {0}")]
    Invalid(&'static str),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TorrentFile {
    /// Name of the torrent and the path in it
    pub path: String,
    /// Position in the data of the whole torrent
    pub offset: u64,
    pub length: u64,
}

/// The `info` part of a torrent.
#[derive(PartialEq, Eq)]
pub struct Info {
    pub raw: Bytes,
    pub hash: InfoHash,
    pub name: String,
    pub piece_length: u64,
    pub length: u64,
    /// In the order of their ids, which start at 1
    pub files: Vec<TorrentFile>,
    pub private: bool,
    pieces: Bytes,
}

impl fmt::Debug for Info {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Info({} {:?}, {} files)", self.hash, self.name, self.files.len())
    }
}

impl Info {
    pub fn parse(raw: Bytes) -> Result<Self, MetainfoError> {
        let value = Value::parse(&raw)?;
        let info = value.as_dict().ok_or(MetainfoError::NotTorrent)?;
        let Some(pieces) = info.bytes("pieces") else {
            return Err(if info.get("file tree").is_some() { MetainfoError::VersionTwo } else { MetainfoError::NotTorrent });
        };
        let piece_length = info
            .int("piece length")
            .and_then(|length| u64::try_from(length).ok())
            .filter(|length| (1..=MAX_PIECE_LENGTH).contains(length))
            .ok_or(MetainfoError::Invalid("bad piece length"))?;
        let name = best_text(info, "name").unwrap_or_default();
        let (files, length) = read_files(info, &name)?;
        if pieces.len() % 20 != 0 {
            return Err(MetainfoError::Invalid("pieces has invalid length"));
        }
        if (pieces.len() / 20) as u64 != length.div_ceil(piece_length) {
            return Err(MetainfoError::Invalid("piece count and file lengths are at odds"));
        }
        let (private, pieces) = (info.int("private") == Some(1), raw.slice_ref(pieces));
        let hash = InfoHash(Sha1::digest(&raw).into());
        Ok(Self { hash, name, piece_length, length, files, private, pieces, raw })
    }

    pub fn piece_count(&self) -> u32 {
        (self.pieces.len() / 20) as u32
    }

    pub fn piece_hash(&self, piece: u32) -> &[u8] {
        &self.pieces[piece as usize * 20..][..20]
    }

    /// The last piece is usually shorter than the others.
    pub fn piece_size(&self, piece: u32) -> u32 {
        (self.length - u64::from(piece) * self.piece_length).min(self.piece_length) as u32
    }

    pub fn file(&self, id: usize) -> Option<&TorrentFile> {
        self.files.get(id.checked_sub(1)?)
    }
}

/// The variant with `.utf-8` wins: the other may be in any encoding.
fn best_text(dict: &Dict<'_>, key: &str) -> Option<String> {
    let bytes = dict.bytes(&format!("{key}.utf-8")).filter(|name| !name.is_empty()).or_else(|| dict.bytes(key));
    bytes.map(lossy)
}

/// Text as Go puts it into JSON: every invalid byte becomes a replacement character of its own.
fn lossy(bytes: &[u8]) -> String {
    let mut text = String::with_capacity(bytes.len());
    for chunk in bytes.utf8_chunks() {
        text.push_str(chunk.valid());
        text.extend(chunk.invalid().iter().map(|_| char::REPLACEMENT_CHARACTER));
    }
    text
}

fn read_files(info: &Dict<'_>, name: &str) -> Result<(Vec<TorrentFile>, u64), MetainfoError> {
    let length_of = |dict: &Dict<'_>| {
        dict.int("length").and_then(|length| u64::try_from(length).ok()).ok_or(MetainfoError::Invalid("bad file length"))
    };
    let Some(list) = info.list("files").filter(|list| !list.is_empty()) else {
        let length = length_of(info)?;
        return Ok((vec![TorrentFile { path: name.to_owned(), offset: 0, length }], length));
    };
    let (mut files, mut offset) = (Vec::with_capacity(list.len()), 0_u64);
    for file in list {
        let file = file.as_dict().ok_or(MetainfoError::Invalid("bad file list"))?;
        let path = file.list("path.utf-8").filter(|path| !path.is_empty()).or_else(|| file.list("path"));
        let mut full = name.to_owned();
        for part in path.ok_or(MetainfoError::Invalid("file without a path"))? {
            full.push('/');
            full += &lossy(part.as_bytes().ok_or(MetainfoError::Invalid("bad file path"))?);
        }
        let length = length_of(file)?;
        files.push(TorrentFile { path: full, offset, length });
        let end = offset.checked_add(length).filter(|end| i64::try_from(*end).is_ok());
        offset = end.ok_or(MetainfoError::Invalid("too large"))?;
    }
    files.sort_by(|a, b| names::compare(&a.path, &b.path));
    Ok((files, offset))
}

/// What is needed to add a torrent.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Spec {
    pub hash: InfoHash,
    pub info: Option<Arc<Info>>,
    /// The first group is what came with the torrent, the others were added by the settings
    pub trackers: Vec<Vec<String>>,
    pub name: String,
}

impl Spec {
    /// Reads a `.torrent` file.
    pub fn from_torrent(data: &[u8]) -> Result<Self, MetainfoError> {
        let value = Value::parse(data)?;
        let file = value.as_dict().ok_or(MetainfoError::NotTorrent)?;
        let info = Info::parse(Bytes::copy_from_slice(file.raw("info").ok_or(MetainfoError::NotTorrent)?))?;
        let tiers = file.list("announce-list").unwrap_or_default().iter().filter_map(Value::as_list);
        let mut trackers = Vec::new();
        for url in tiers.flatten().filter_map(Value::as_bytes).filter(|url| !url.is_empty()).map(lossy) {
            if !trackers.contains(&url) {
                trackers.push(url);
            }
        }
        if trackers.is_empty() {
            trackers.extend(file.bytes("announce").filter(|url| !url.is_empty()).map(lossy));
        }
        Ok(Self { hash: info.hash, name: info.name.clone(), info: Some(Arc::new(info)), trackers: vec![trackers] })
    }

    /// The specification of a saved torrent. Broken info is dropped: it can be fetched again.
    pub fn from_record(record: &TorrentRecord) -> Self {
        let info = record.info_bytes.as_ref().filter(|bytes| !bytes.is_empty()).and_then(|bytes| {
            match Info::parse(Bytes::copy_from_slice(bytes)) {
                Ok(info) if info.hash == record.info_hash => Some(Arc::new(info)),
                Ok(_) => {
                    tracing::warn!("Saved info of torrent {} does not match its hash", record.info_hash);
                    None
                }
                Err(err) => {
                    tracing::warn!("Saved info of torrent {}: {err}", record.info_hash);
                    None
                }
            }
        });
        let trackers = record.trackers.iter().flatten().map(|tier| tier.clone().unwrap_or_default()).collect();
        Self { hash: record.info_hash, info, trackers, name: record.display_name.clone() }
    }

    /// The trackers in the form they are saved.
    pub fn record_trackers(&self) -> Option<Vec<Option<Vec<String>>>> {
        let tier = |tier: &Vec<String>| (!tier.is_empty()).then(|| tier.clone());
        (!self.trackers.is_empty()).then(|| self.trackers.iter().map(tier).collect())
    }
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
#[error("error parsing infohash {xt:?}: {reason}")]
pub struct MagnetError {
    xt: String,
    reason: String,
}

const XT_PREFIX: &str = "urn:btih:";

/// Reads a magnet link.
pub fn parse_magnet(link: &str) -> Result<Spec, MagnetError> {
    let link = link.split_once('#').map_or(link, |(link, _)| link);
    let query = link.split_once('?').map_or("", |(_, query)| query);
    let values = |wanted: &'static str| {
        query.split('&').filter(|pair| !pair.contains(';')).filter_map(move |pair| {
            let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
            (query_unescape(key)? == wanted).then(|| query_unescape(value))?
        })
    };
    // hybrid torrents have a second hash, which may come first
    let xt = values("xt").find(|xt| xt.starts_with(XT_PREFIX)).or_else(|| values("xt").next()).unwrap_or_default();
    let hash = match xt.strip_prefix(XT_PREFIX) {
        Some(hash) => parse_hash(hash),
        None => Err("bad xt parameter prefix".to_owned()),
    };
    let hash = hash.map_err(|reason| MagnetError { xt: xt.clone(), reason })?;
    let trackers: Vec<_> = values("tr").collect();
    let trackers = if trackers.is_empty() { Vec::new() } else { vec![trackers] };
    Ok(Spec { hash, info: None, trackers, name: values("dn").next().unwrap_or_default() })
}

/// Decodes an info hash in hex or base32.
pub fn parse_hash(text: &str) -> Result<InfoHash, String> {
    let mut hash = [0; 20];
    match text.len() {
        40 => {
            if let Some(bad) = text.bytes().find(|byte| !byte.is_ascii_hexdigit()) {
                return Err(format!("error decoding xt: encoding/hex: invalid byte: {}", unicode_name(bad)));
            }
            hex::decode_to_slice(text, &mut hash).map_err(|err| err.to_string())?;
        }
        32 => {
            // eight characters of five bits make five bytes
            for (chunk, (characters, bytes)) in text.as_bytes().chunks(8).zip(hash.chunks_mut(5)).enumerate() {
                let mut bits = 0_u64;
                for (i, character) in characters.iter().enumerate() {
                    let value = match character {
                        b'A'..=b'Z' => character - b'A',
                        // Go wants capitals, but such links do exist
                        b'a'..=b'z' => character - b'a',
                        b'2'..=b'7' => character - b'2' + 26,
                        _ => return Err(format!("error decoding xt: illegal base32 data at input byte {}", chunk * 8 + i)),
                    };
                    bits = bits << 5 | u64::from(value);
                }
                bytes.copy_from_slice(&bits.to_be_bytes()[3..]);
            }
        }
        length => return Err(format!("unhandled xt parameter encoding (encoded length {length})")),
    }
    Ok(InfoHash(hash))
}

/// A byte as Go's `%#U` prints it.
fn unicode_name(byte: u8) -> String {
    let character = char::from(byte);
    let is_printable = matches!(byte, 0x20..=0x7e | 0xa1..=0xac | 0xae..);
    if is_printable { format!("U+{byte:04X} '{character}'") } else { format!("U+{byte:04X}") }
}

/// Decodes a part of a query; `None` if an escape is broken.
fn query_unescape(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    for (i, _) in text.match_indices('%') {
        if !bytes.get(i + 1..i + 3)?.iter().all(u8::is_ascii_hexdigit) {
            return None;
        }
    }
    let text = text.replace('+', " ");
    Some(lossy(&percent_decode_str(&text).collect::<Vec<u8>>()))
}

#[cfg(test)]
pub mod tests {
    use super::*;

    pub fn bencode_string(text: impl AsRef<[u8]>) -> Vec<u8> {
        let text = text.as_ref();
        [text.len().to_string().as_bytes(), b":", text].concat()
    }

    /// Builds the info of a torrent with these files and their contents one after another.
    pub fn info(name: &str, piece_length: usize, files: &[(&str, usize)], data: &[u8]) -> Bytes {
        assert_eq!(files.iter().map(|file| file.1).sum::<usize>(), data.len());
        let mut raw = b"d5:filesl".to_vec();
        for (path, length) in files {
            raw.extend(format!("d6:lengthi{length}e4:pathl").bytes());
            raw.extend(path.split('/').flat_map(bencode_string));
            raw.extend(b"ee");
        }
        raw.extend(b"e4:name");
        raw.extend(bencode_string(name));
        raw.extend(format!("12:piece lengthi{piece_length}e6:pieces").bytes());
        raw.extend(bencode_string(data.chunks(piece_length).flat_map(Sha1::digest).collect::<Vec<u8>>()));
        raw.push(b'e');
        raw.into()
    }

    #[test]
    fn reads_a_torrent_file() {
        let raw = info("Show", 4, &[("S01E10.mkv", 5), ("Extra/a.srt", 0), ("S01E2.mkv", 4)], &[7; 9]);
        let file = [b"d8:announce3:udp13:announce-listll5:http15:http2el5:http1ee4:info", &raw[..], b"e"].concat();
        let spec = Spec::from_torrent(&file).unwrap();
        assert_eq!(spec.trackers, [["http1", "http2"]]);
        let info = spec.info.unwrap();
        assert_eq!((info.hash, &*info.name, info.length), (spec.hash, "Show", 9));
        assert_eq!(hex::encode(Sha1::digest(&raw)), info.hash.to_string());
        let files: Vec<_> = info.files.iter().map(|f| (&*f.path, f.offset, f.length)).collect();
        assert_eq!(files, [("Show/Extra/a.srt", 5, 0), ("Show/S01E2.mkv", 5, 4), ("Show/S01E10.mkv", 0, 5)]);
        assert_eq!((info.piece_count(), info.piece_size(1), info.piece_size(2)), (3, 4, 1));
        assert_eq!(info.piece_hash(2), &Sha1::digest([7])[..]);
        assert_eq!(info.file(3).unwrap().path, "Show/S01E10.mkv");
        assert!(info.file(0).is_none() && info.file(4).is_none());

        let single = b"d8:announce3:udp4:infod6:lengthi1e4:name1:x10:name.utf-83:\xffyz12:piece lengthi1e6:pieces20:aaaaaaaaaaaaaaaaaaaaee";
        let spec = Spec::from_torrent(single).unwrap();
        assert_eq!((&*spec.name, spec.trackers), ("\u{fffd}yz", vec![vec!["udp".to_owned()]]));
        assert_eq!(spec.info.unwrap().files[0].path, "\u{fffd}yz");
        // no trackers at all are saved as [null], as Go does
        let plain = Spec::from_torrent(&[b"d4:info", &raw[..], b"e"].concat()).unwrap();
        assert_eq!(plain.record_trackers(), Some(vec![None]));
    }

    #[test]
    fn rejects_inconsistent_torrents() {
        let hash = "a".repeat(20);
        let build = |fields: &str| Info::parse(Bytes::from(format!("d{fields}e"))).unwrap_err();
        for (fields, error) in [
            (format!("6:lengthi9e4:name1:x12:piece lengthi4e6:pieces20:{hash}"), "piece count and file lengths are at odds"),
            (format!("6:lengthi9e4:name1:x12:piece lengthi0e6:pieces20:{hash}"), "bad piece length"),
            (format!("6:lengthi9e4:name1:x12:piece lengthi-4e6:pieces20:{hash}"), "bad piece length"),
            (format!("6:lengthi9e4:name1:x12:piece lengthi99999999999e6:pieces20:{hash}"), "bad piece length"),
            (format!("6:lengthi-1e4:name1:x12:piece lengthi4e6:pieces20:{hash}"), "bad file length"),
            ("6:lengthi1e4:name1:x12:piece lengthi4e6:pieces3:abc".to_owned(), "pieces has invalid length"),
            (format!("5:filesld6:lengthi1eee4:name1:x12:piece lengthi4e6:pieces20:{hash}"), "file without a path"),
            (
                format!("5:filesld6:lengthi{0}e4:pathl1:aeed6:lengthi{0}e4:pathl1:beee4:name1:x12:piece lengthi4e6:pieces20:{hash}", i64::MAX),
                "too large",
            ),
        ] {
            assert_eq!(build(&fields), MetainfoError::Invalid(error), "{fields}");
        }
        assert_eq!(build("9:file treede"), MetainfoError::VersionTwo);
        assert_eq!(Spec::from_torrent(b"d1:ai1ee"), Err(MetainfoError::NotTorrent));
        assert_eq!(Spec::from_torrent(b"<html>"), Err(MetainfoError::Bencode(BencodeError::Syntax(0))));
    }

    #[test]
    fn reads_magnet_links() {
        let hash = "18b51b5fb4c93a24861820fefc1d6b274fa849b9";
        let spec = parse_magnet(&format!("magnet:?xt=urn:btih:{hash}&dn=A+b%20%d0%b6&tr=http%3A%2F%2Fa&bad=%zz&tr=udp://b&x=1;y")).unwrap();
        assert_eq!((spec.hash.to_string(), &*spec.name), (hash.to_owned(), "A b ж"));
        assert_eq!(spec.trackers, [["http://a", "udp://b"]]);
        assert_eq!(parse_magnet(&format!("magnet:?xt=urn:btmh:1220aa&xt=urn:btih:{hash}")).unwrap().hash, spec.hash);
        for base32 in ["DC2RWX5UZE5CJBQYED7PYHLLE5H2QSNZ", "dc2rwx5uze5cjbqyed7pyhlle5h2qsnz"] {
            assert_eq!(parse_hash(base32), Ok(spec.hash));
        }
        let error = |link: &str| parse_magnet(link).unwrap_err().to_string();
        assert_eq!(error("magnet:?dn=x"), "error parsing infohash \"\": bad xt parameter prefix");
        assert_eq!(
            error("magnet:?xt=urn:btih:zz"),
            "error parsing infohash \"urn:btih:zz\": unhandled xt parameter encoding (encoded length 2)"
        );
        assert_eq!(parse_hash(&"z".repeat(40)).unwrap_err(), "error decoding xt: encoding/hex: invalid byte: U+007A 'z'");
        assert_eq!(parse_hash(&"1".repeat(32)).unwrap_err(), "error decoding xt: illegal base32 data at input byte 0");
    }
}
