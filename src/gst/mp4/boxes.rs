//! The boxes an MP4 consists of.

pub type Kind = [u8; 4];

/// The start of a box
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Header {
    pub kind: Kind,
    /// The length of the start itself
    pub len: usize,
    /// With the start; 0 if the box goes on to the end
    pub size: u64,
}

impl Header {
    /// `None` if there is not enough data for it.
    pub fn read(data: &[u8]) -> Option<Self> {
        let kind = *data.get(4..)?.first_chunk()?;
        Some(match be32(data, 0)? {
            1 => Self { kind, len: 16, size: be64(data, 8)? },
            size => Self { kind, len: 8, size: size.into() },
        })
    }
}

/// A box with what is in it
#[derive(Clone, Copy)]
pub struct Atom<'a> {
    pub kind: Kind,
    pub body: &'a [u8],
}

/// The boxes in some data, up to the first that is not complete.
pub fn atoms(mut data: &[u8]) -> impl Iterator<Item = Atom<'_>> {
    std::iter::from_fn(move || {
        let header = Header::read(data)?;
        let size = if header.size == 0 { data.len() } else { usize::try_from(header.size).ok()? };
        let (this, rest) = data.split_at_checked(size)?;
        data = rest;
        Some(Atom { kind: header.kind, body: this.get(header.len..)? })
    })
}

/// The content of the first box of a kind.
pub fn find<'a>(data: &'a [u8], kind: &Kind) -> Option<&'a [u8]> {
    atoms(data).find(|atom| atom.kind == *kind).map(|atom| atom.body)
}

pub fn be16(data: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_be_bytes(*data.get(at..)?.first_chunk()?))
}

pub fn be32(data: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(*data.get(at..)?.first_chunk()?))
}

pub fn be64(data: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_be_bytes(*data.get(at..)?.first_chunk()?))
}

pub fn name(kind: Kind) -> String {
    kind.escape_ascii().to_string()
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// Makes a box.
    pub fn atom(kind: &Kind, parts: &[&[u8]]) -> Vec<u8> {
        let body = parts.concat();
        [&u32::try_from(body.len() + 8).unwrap().to_be_bytes(), kind.as_slice(), &body].concat()
    }

    /// Makes a box that starts with a version and flags.
    pub fn full(kind: &Kind, version_and_flags: u32, values: &[u32]) -> Vec<u8> {
        atom(kind, &[&version_and_flags.to_be_bytes(), &words(values)])
    }

    pub fn words(values: &[u32]) -> Vec<u8> {
        values.iter().flat_map(|value| value.to_be_bytes()).collect()
    }

    #[test]
    fn damaged_boxes_end_the_list() {
        let kinds = |data: &[u8]| atoms(data).map(|atom| (name(atom.kind), atom.body.len())).collect::<Vec<_>>();
        let two = [atom(b"free", &[b"abc"]), atom(b"mdat", &[])].concat();
        assert_eq!(kinds(&two), [("free".to_owned(), 3), ("mdat".to_owned(), 0)]);
        assert_eq!(kinds(&two[..two.len() - 1]), [("free".to_owned(), 3)]);
        assert_eq!(kinds(b"\0\0\0\x07free"), [], "smaller than its start");
        assert_eq!(kinds(b"\0\0\0\0mdatrest"), [("mdat".to_owned(), 4)], "goes on to the end");
        assert_eq!(kinds(b"\0\0\0\x01mdat\0\0\0\0\0\0\0\x11x"), [("mdat".to_owned(), 1)], "a long size");
        assert_eq!(kinds(b"\0\0\0\x01mdat\xff\xff\xff\xff\xff\xff\xff\xffx"), []);
        assert_eq!(find(&two, b"mdat"), Some(&[][..]));
        assert!(find(&two, b"moov").is_none());
    }
}
