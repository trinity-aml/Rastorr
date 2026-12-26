//! Compact links: `torrs://` and a token with the info hash, title, poster and trackers.
//!
//! The data is compressed with zlib and written as one large number in base 62.

use crate::config::InfoHash;
use flate2::Compression;
use flate2::read::ZlibDecoder;
use flate2::write::ZlibEncoder;
use std::io::{self, Read, Write};

pub const SCHEME: &str = "torrs://";
const ALPHABET: &[u8; 62] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";
/// Digits converted in one step; 62^5 fits into 32 bits
const STEP: usize = 5;
const STEP_BASE: u64 = 62_u64.pow(STEP as u32);
/// Limits for tokens from requests
const MAX_TOKEN: usize = 64 << 10;
const MAX_DATA: u64 = 1 << 20;

const TITLE: u8 = 0;
const POSTER: u8 = 1;
const TRACKER: u8 = 2;
const CATEGORY: u8 = 3;
const SIZE: u8 = 4;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TorrsHash {
    pub hash: InfoHash,
    pub title: String,
    pub poster: String,
    pub category: String,
    pub trackers: Vec<String>,
    pub size: i64,
}

impl TorrsHash {
    pub fn pack(&self) -> String {
        let mut data = self.hash.0.to_vec();
        let add = |data: &mut Vec<u8>, tag: u8, text: &str| {
            let text = text.trim();
            if let (false, Ok(length)) = (text.is_empty(), u16::try_from(text.len())) {
                data.push(tag);
                data.extend(length.to_le_bytes());
                data.extend(text.bytes());
            }
        };
        add(&mut data, TITLE, &self.title);
        add(&mut data, POSTER, &self.poster);
        add(&mut data, CATEGORY, &self.category);
        if self.size != 0 {
            data.push(SIZE);
            data.extend(self.size.to_le_bytes());
        }
        for tracker in &self.trackers {
            add(&mut data, TRACKER, tracker);
        }
        let mut encoder = ZlibEncoder::new(Vec::new(), Compression::best());
        // writing to memory does not fail
        let _ = encoder.write_all(&data);
        encode(&encoder.finish().unwrap_or_default())
    }

    /// Reads a token with or without `torrs://`.
    pub fn unpack(token: &str) -> io::Result<Self> {
        let token = token.strip_prefix(SCHEME).unwrap_or(token).trim();
        let invalid = |message| io::Error::new(io::ErrorKind::InvalidData, message);
        if token.len() > MAX_TOKEN {
            return Err(invalid("token is too long"));
        }
        let packed = decode(token).ok_or_else(|| invalid("token has invalid characters"))?;
        let mut reader = ZlibDecoder::new(&packed[..]).take(MAX_DATA);
        let mut found = Self::default();
        reader.read_exact(&mut found.hash.0)?;
        let mut tag = [0];
        while reader.read(&mut tag)? == 1 {
            if tag[0] == SIZE {
                let mut size = [0; 8];
                reader.read_exact(&mut size)?;
                found.size = i64::from_le_bytes(size);
                continue;
            }
            let mut length = [0; 2];
            reader.read_exact(&mut length)?;
            let mut text = vec![0; u16::from_le_bytes(length).into()];
            reader.read_exact(&mut text)?;
            let text = String::from_utf8_lossy(&text).into_owned();
            match tag[0] {
                TITLE if found.title.is_empty() => found.title = text,
                POSTER if found.poster.is_empty() => found.poster = text,
                CATEGORY if found.category.is_empty() => found.category = text,
                TRACKER => found.trackers.push(text),
                _ => {}
            }
        }
        Ok(found)
    }
}

/// Whether a link consists of nothing but digits and Latin letters.
pub fn is_base62(text: &str) -> bool {
    let text = text.trim();
    !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_alphanumeric())
}

fn encode(bytes: &[u8]) -> String {
    // 32-bit digits, the most significant one first
    let mut number: Vec<u32> = bytes.rchunks(4).rev().map(|c| c.iter().fold(0, |n, byte| n << 8 | u32::from(*byte))).collect();
    let mut text = Vec::with_capacity(bytes.len() * 11 / 8 + STEP);
    let mut start = 0;
    while start < number.len() {
        let mut rest = 0;
        for digit in &mut number[start..] {
            let value = rest << 32 | u64::from(*digit);
            *digit = (value / STEP_BASE) as u32;
            rest = value % STEP_BASE;
        }
        for _ in 0..STEP {
            text.push(ALPHABET[(rest % 62) as usize]);
            rest /= 62;
        }
        start += number[start..].iter().take_while(|digit| **digit == 0).count();
    }
    while text.last() == Some(&b'0') {
        text.pop();
    }
    text.iter().rev().map(|byte| char::from(*byte)).collect()
}

fn decode(text: &str) -> Option<Vec<u8>> {
    // 32-bit digits, the least significant one first
    let mut number: Vec<u32> = Vec::with_capacity(text.len() / STEP + 1);
    for chunk in text.as_bytes().chunks(STEP) {
        let mut carry = 0;
        for byte in chunk {
            carry = carry * 62 + ALPHABET.iter().position(|character| character == byte)? as u64;
        }
        let base = 62_u64.pow(chunk.len() as u32);
        for digit in &mut number {
            let value = u64::from(*digit) * base + carry;
            *digit = value as u32;
            carry = value >> 32;
        }
        if carry > 0 {
            number.push(carry as u32);
        }
    }
    let bytes = number.iter().rev().flat_map(|digit| digit.to_be_bytes());
    Some(bytes.skip_while(|byte| *byte == 0).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_survive_base62() {
        assert_eq!((encode(&[]), encode(&[61]), encode(&[62]), encode(&[1, 0])), (String::new(), "z".into(), "10".into(), "48".into()));
        for length in [1, 3, 4, 5, 20, 301] {
            let bytes: Vec<u8> = (0..length).map(|i| (i * 37 + 1) as u8).collect();
            assert_eq!(decode(&encode(&bytes)).unwrap(), bytes);
        }
        assert_eq!(decode("00"), Some(Vec::new()));
        assert_eq!(decode("a-b"), None);
    }

    #[test]
    fn reads_what_the_go_server_made() {
        let token = "2PMQ9XBPVUMei0l6VilLncbOp45npF23zVG5cXiqSeppBthdVAhmudwElR4WZ23KZoFQ7FyvMTbupHwVLNuc9XyIw18sfgHY";
        let expected = TorrsHash {
            hash: crate::engine::metainfo::parse_hash("18b51b5fb4c93a24861820fefc1d6b274fa849b9").unwrap(),
            title: "Show".to_owned(),
            trackers: vec!["http://127.0.0.1:1/ann".to_owned()],
            size: 1_572_864,
            ..Default::default()
        };
        assert_eq!(TorrsHash::unpack(token).unwrap(), expected);
        assert_eq!(TorrsHash::unpack(&format!("torrs://{}", expected.pack())).unwrap(), expected);
    }

    #[test]
    fn broken_tokens_are_errors() {
        for token in ["", "0", "abc", "не то", &"z".repeat(100), &"z".repeat(MAX_TOKEN + 1)] {
            assert!(TorrsHash::unpack(token).is_err(), "{token}");
        }
        assert!(is_base62(" aZ9 ") && !is_base62("") && !is_base62("a:b"));
    }
}
