//! Reads bencode without copying and remembers where each value was, which the info hash needs:
//! it covers the original bytes, whatever their order of keys.

/// Deepest nesting of lists and dictionaries: data from the network must not overflow the stack.
const MAX_DEPTH: usize = 64;

#[derive(Clone, Copy, Debug, thiserror::Error, PartialEq, Eq)]
pub enum BencodeError {
    #[error("unexpected end of data")]
    End,
    #[error("syntax error (offset: {0})")]
    Syntax(usize),
    #[error("nested too deep")]
    TooDeep,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Value<'a> {
    /// Numbers that do not fit are clamped
    Int(i64),
    Bytes(&'a [u8]),
    List(Vec<Value<'a>>),
    Dict(Dict<'a>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Entry<'a> {
    key: &'a [u8],
    value: Value<'a>,
    raw: &'a [u8],
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Dict<'a>(Vec<Entry<'a>>);

impl<'a> Dict<'a> {
    fn entry(&self, key: &str) -> Option<&Entry<'a>> {
        self.0.iter().find(|entry| entry.key == key.as_bytes())
    }

    pub fn get(&self, key: &str) -> Option<&Value<'a>> {
        self.entry(key).map(|entry| &entry.value)
    }

    /// The bytes the value was read from
    pub fn raw(&self, key: &str) -> Option<&'a [u8]> {
        self.entry(key).map(|entry| entry.raw)
    }

    pub fn int(&self, key: &str) -> Option<i64> {
        match self.get(key)? {
            Value::Int(number) => Some(*number),
            _ => None,
        }
    }

    pub fn bytes(&self, key: &str) -> Option<&'a [u8]> {
        self.get(key)?.as_bytes()
    }

    pub fn list(&self, key: &str) -> Option<&[Value<'a>]> {
        self.get(key)?.as_list()
    }
}

impl<'a> Value<'a> {
    /// Reads the first value; what follows it is ignored.
    pub fn parse(data: &'a [u8]) -> Result<Self, BencodeError> {
        Parser { data, pos: 0 }.value(MAX_DEPTH)
    }

    pub fn as_bytes(&self) -> Option<&'a [u8]> {
        match self {
            Self::Bytes(bytes) => Some(bytes),
            _ => None,
        }
    }

    pub fn as_list(&self) -> Option<&[Value<'a>]> {
        match self {
            Self::List(list) => Some(list),
            _ => None,
        }
    }

    pub fn as_dict(&self) -> Option<&Dict<'a>> {
        match self {
            Self::Dict(dict) => Some(dict),
            _ => None,
        }
    }
}

struct Parser<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> Parser<'a> {
    fn peek(&self) -> Result<u8, BencodeError> {
        self.data.get(self.pos).copied().ok_or(BencodeError::End)
    }

    fn value(&mut self, depth: usize) -> Result<Value<'a>, BencodeError> {
        match self.peek()? {
            b'i' => {
                self.pos += 1;
                Ok(Value::Int(self.number(b'e')?))
            }
            b'0'..=b'9' => Ok(Value::Bytes(self.string()?)),
            b'l' => {
                let depth = self.enter(depth)?;
                let mut list = Vec::new();
                while !self.at_end()? {
                    list.push(self.value(depth)?);
                }
                Ok(Value::List(list))
            }
            b'd' => {
                let depth = self.enter(depth)?;
                let mut dict = Vec::new();
                while !self.at_end()? {
                    let key = self.string()?;
                    let start = self.pos;
                    let value = self.value(depth)?;
                    dict.push(Entry { key, value, raw: &self.data[start..self.pos] });
                }
                Ok(Value::Dict(Dict(dict)))
            }
            _ => Err(BencodeError::Syntax(self.pos)),
        }
    }

    fn enter(&mut self, depth: usize) -> Result<usize, BencodeError> {
        self.pos += 1;
        depth.checked_sub(1).ok_or(BencodeError::TooDeep)
    }

    fn at_end(&mut self) -> Result<bool, BencodeError> {
        let is_end = self.peek()? == b'e';
        self.pos += usize::from(is_end);
        Ok(is_end)
    }

    fn number(&mut self, end: u8) -> Result<i64, BencodeError> {
        let is_negative = self.peek()? == b'-';
        let start = self.pos + usize::from(is_negative);
        self.pos = start;
        let mut number = 0_i64;
        loop {
            match self.peek()? {
                digit @ b'0'..=b'9' => number = number.saturating_mul(10).saturating_add(i64::from(digit - b'0')),
                byte if byte == end && self.pos > start => break,
                _ => return Err(BencodeError::Syntax(self.pos)),
            }
            self.pos += 1;
        }
        self.pos += 1;
        Ok(if is_negative { -number } else { number })
    }

    fn string(&mut self) -> Result<&'a [u8], BencodeError> {
        if !self.peek()?.is_ascii_digit() {
            return Err(BencodeError::Syntax(self.pos));
        }
        let length = usize::try_from(self.number(b':')?).map_err(|_| BencodeError::End)?;
        let end = self.pos.checked_add(length).ok_or(BencodeError::End)?;
        let bytes = self.data.get(self.pos..end).ok_or(BencodeError::End)?;
        self.pos = end;
        Ok(bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_values_and_their_bytes() {
        let value = Value::parse(b"d4:infod1:b1:x1:ai-5ee3:lstl2:abi7eee trailing").unwrap();
        let dict = value.as_dict().unwrap();
        assert_eq!(dict.raw("info"), Some(&b"d1:b1:x1:ai-5ee"[..]));
        assert_eq!(dict.get("info").unwrap().as_dict().unwrap().int("a"), Some(-5));
        assert_eq!(dict.list("lst"), Some(&[Value::Bytes(b"ab"), Value::Int(7)][..]));
        assert_eq!((dict.int("info"), dict.bytes("nope")), (None, None));
        assert_eq!(Value::parse(b"i99999999999999999999e"), Ok(Value::Int(i64::MAX)));
    }

    #[test]
    fn rejects_broken_data() {
        use BencodeError::*;
        for (data, error) in [
            ("", End), ("d", End), ("li1e", End), ("5:abc", End), ("99999999999999999999:a", End), ("i1", End),
            ("x", Syntax(0)), ("ie", Syntax(1)), ("i-e", Syntax(2)), ("i1x", Syntax(2)), ("di1ei2ee", Syntax(1)), ("-1:a", Syntax(0)),
        ] {
            assert_eq!(Value::parse(data.as_bytes()), Err(error), "{data}");
        }
        for open in ["l", "d1:a"] {
            assert_eq!(Value::parse(open.repeat(1_000_000).as_bytes()), Err(TooDeep));
        }
    }
}
