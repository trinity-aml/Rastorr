use super::error::Error;
use bitvec::prelude::*;
use derive_more::{Debug, Deref};
use mtorrent_utils::benc;
use std::net::IpAddr;
use std::ops::BitXor;
use std::{fmt, iter, str};

/// 160-bit unsigned integer that supports bitwise XOR and comparisons.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug, Deref)]
#[debug("{self}")]
pub(crate) struct U160(BitArray<[u8; 20], Msb0>);

impl str::FromStr for U160 {
    type Err = String;

    fn from_str(hex_str: &str) -> Result<Self, Self::Err> {
        if hex_str.len() != 40 {
            return Err(format!("input length is {}, expected 40", hex_str.len()));
        }
        let (hex_bytes, _) = hex_str.as_bytes().as_chunks::<2>();
        let mut bin_bytes = [0u8; 20];
        for (src, dest) in iter::zip(hex_bytes, bin_bytes.iter_mut()) {
            let src_str = str::from_utf8(src).map_err(|e| e.to_string())?;
            *dest = u8::from_str_radix(src_str, 16).map_err(|e| e.to_string())?;
        }
        Ok(U160::from(bin_bytes))
    }
}

/// The first 21 bits an ID must have at this address: <https://www.bittorrent.org/beps/bep_0042.html>
fn id_prefix(ip: IpAddr, seed: u8) -> [u8; 3] {
    let mut masked = match ip {
        IpAddr::V4(ip) => (u32::from(ip) & 0x030f_3fff).to_be_bytes().to_vec(),
        IpAddr::V6(ip) => {
            ((u128::from(ip) >> 64) as u64 & 0x0103_070f_1f3f_7fff).to_be_bytes().to_vec()
        }
    };
    masked[0] |= (seed & 7) << 5;
    // CRC-32C
    let crc = !masked.iter().fold(u32::MAX, |crc, byte| {
        (0..8).fold(crc ^ u32::from(*byte), |crc, _| {
            (crc >> 1) ^ if crc & 1 == 1 { 0x82f6_3b78 } else { 0 }
        })
    });
    let [a, b, c, _] = crc.to_be_bytes();
    [a, b, c & 0xf8]
}

impl U160 {
    /// A random ID that proves to belong to the address.
    pub fn random_for(ip: IpAddr) -> Self {
        let mut id: [u8; 20] = rand::random();
        let [a, b, c] = id_prefix(ip, id[19]);
        (id[0], id[1], id[2]) = (a, b, c | (id[2] & 7));
        id.into()
    }

    pub fn belongs_to(&self, ip: IpAddr) -> bool {
        let id = &self.0.data;
        [id[0], id[1], id[2] & 0xf8] == id_prefix(ip, id[19])
    }
}

impl From<[u8; 20]> for U160 {
    fn from(value: [u8; 20]) -> Self {
        Self(value.into())
    }
}

impl fmt::Display for U160 {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for byte in self.0.data {
            write!(f, "{byte:02x?}")?;
        }
        Ok(())
    }
}

impl BitXor<Self> for U160 {
    type Output = Self;

    fn bitxor(self, rhs: Self) -> Self::Output {
        Self(self.0.bitxor(rhs.0))
    }
}

impl From<U160> for benc::Element {
    fn from(value: U160) -> Self {
        benc::Element::ByteString(value.0.data.into())
    }
}

impl TryFrom<benc::Element> for U160 {
    type Error = Error;

    fn try_from(value: benc::Element) -> Result<Self, Self::Error> {
        match value {
            benc::Element::ByteString(bytes) => {
                let bytes: [u8; 20] = bytes.try_into().map_err(|e: Vec<u8>| {
                    Error::ParseError(format!("U160 requires 20 bytes, not {}", e.len()).into())
                })?;
                Ok(bytes.into())
            }
            _ => Err(Error::ParseError("U160 not a byte string".into())),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_compare_u160() {
        let mut lhs = U160::from([0b1000_0000; 20]);
        let mut rhs = U160::from([0b0100_0000; 20]);
        assert!(lhs > rhs);

        rhs.0.data[0] = u8::MAX;
        lhs.0.data[1] = u8::MAX;
        assert!(lhs < rhs);
    }

    #[test]
    fn test_first_nonzero_bit() {
        let val = U160::from([0b0010_0000; 20]).0;
        assert_eq!(Some(2), val.first_one());
    }

    #[test]
    fn test_print_u160() {
        assert_eq!(U160::from([0x0f; 20]).to_string(), "0f0f0f0f0f0f0f0f0f0f0f0f0f0f0f0f0f0f0f0f");

        let val = U160::from([
            142, 101, 242, 100, 245, 200, 23, 254, 214, 71, 95, 47, 168, 169, 30, 129, 13, 66, 49,
            163,
        ]);
        assert_eq!(val.to_string(), "8e65f264f5c817fed6475f2fa8a91e810d4231a3")
    }

    #[test]
    fn test_id_belongs_to_address() {
        // examples from BEP 42
        for (ip, id) in [
            ("124.31.75.21", "5fbfbff10c5d6a4ec8a88e4c6ab4c28b95eee401"),
            ("21.75.31.124", "5a3ce9c14e7a08645677bbd1cfe7d8f956d53256"),
            ("65.23.51.170", "a5d43220bc8f112a3d426c84764f8c2a1150e616"),
            ("84.124.73.14", "1b0321dd1bb1fe518101ceef99462b947a01ff41"),
            ("43.213.53.83", "e56f6cbf5b7c4be0237986d5243b87aa6d51305a"),
        ] {
            let ip: IpAddr = ip.parse().unwrap();
            assert!(id.parse::<U160>().unwrap().belongs_to(ip), "{ip}");
            assert!(U160::random_for(ip).belongs_to(ip));
        }
        let ip: IpAddr = "2001:db8::1".parse().unwrap();
        assert!(U160::random_for(ip).belongs_to(ip));
        assert!(!U160::from([7; 20]).belongs_to(ip));
    }
}
