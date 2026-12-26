//! JSON the way Go's `encoding/json` reads and writes it.
//!
//! Clients and config files were written against the Go server, so the output must match it
//! byte for byte where it can: `&`, `<`, `>`, U+2028 and U+2029 are escaped, and a float
//! without a fraction is written without one (`0`, not `0.0`). On input Go matches field names
//! ignoring case, treats `null` as "not set" and ignores data after the first value.

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use serde_json::ser::{Formatter, PrettyFormatter};
use std::io;

/// Struct field names, as they appear in JSON, including those of nested structs.
pub trait GoFields {
    const FIELDS: &'static [&'static str];
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum DecodeError {
    #[error("EOF")]
    Empty,
    #[error("unexpected EOF")]
    UnexpectedEof,
    #[error("invalid character {0} looking for beginning of value")]
    InvalidCharacter(String),
    #[error("json: cannot unmarshal: {0}")]
    Type(String),
}

/// Serialises like `json.Marshal`.
pub fn to_vec<T: Serialize + ?Sized>(value: &T) -> serde_json::Result<Vec<u8>> {
    let mut out = Vec::with_capacity(128);
    value.serialize(&mut serde_json::Serializer::with_formatter(&mut out, Compact))?;
    Ok(out)
}

/// Serialises like `json.MarshalIndent(v, "", "  ")`.
pub fn to_vec_indent<T: Serialize + ?Sized>(value: &T) -> serde_json::Result<Vec<u8>> {
    let mut out = Vec::with_capacity(128);
    value.serialize(&mut serde_json::Serializer::with_formatter(&mut out, Indented(PrettyFormatter::new())))?;
    Ok(out)
}

/// Decodes the first JSON value in `data` into a struct, like gin's `ShouldBindJSON`.
pub fn decode<T: DeserializeOwned + GoFields>(data: &[u8]) -> Result<T, DecodeError> {
    from_value(decode_value(data)?)
}

/// Turns already parsed JSON into a struct by the same rules as [`decode`].
pub fn from_value<T: DeserializeOwned + GoFields>(mut value: Value) -> Result<T, DecodeError> {
    match value {
        Value::Null => value = Value::Object(serde_json::Map::new()),
        // serde would take it for the fields in their order
        Value::Array(_) => return Err(DecodeError::Type("array into a struct".to_owned())),
        _ => {}
    }
    normalize(&mut value, T::FIELDS);
    serde_json::from_value(value).map_err(|err| DecodeError::Type(err.to_string()))
}

/// Decodes the first JSON value in `data` without interpreting it.
pub fn decode_value(data: &[u8]) -> Result<Value, DecodeError> {
    if data.iter().all(u8::is_ascii_whitespace) {
        return Err(DecodeError::Empty);
    }
    let mut de = serde_json::Deserializer::from_slice(data);
    Value::deserialize(&mut de).map_err(|err| {
        if err.is_eof() {
            return DecodeError::UnexpectedEof;
        }
        DecodeError::InvalidCharacter(quoted_char_at(data, err.line(), err.column()))
    })
}

fn quoted_char_at(data: &[u8], line: usize, column: usize) -> String {
    let text = data.split(|b| *b == b'\n').nth(line.saturating_sub(1)).unwrap_or_default();
    let rest = String::from_utf8_lossy(text.get(column.saturating_sub(1)..).unwrap_or_default());
    format!("{:?}", rest.chars().next().unwrap_or('\n'))
}

/// Renames keys to the declared spelling and drops nulls, so `#[serde(default)]` applies.
fn normalize(value: &mut Value, fields: &[&str]) {
    match value {
        Value::Object(map) => {
            for (key, mut item) in std::mem::take(map) {
                if item.is_null() {
                    continue;
                }
                normalize(&mut item, fields);
                let name = if fields.contains(&key.as_str()) {
                    key
                } else {
                    match fields.iter().find(|field| field.eq_ignore_ascii_case(&key)) {
                        Some(field) => (*field).to_owned(),
                        None => key,
                    }
                };
                map.insert(name, item);
            }
        }
        Value::Array(items) => items.iter_mut().for_each(|item| normalize(item, fields)),
        _ => {}
    }
}

struct Compact;

impl Formatter for Compact {
    fn write_f64<W: ?Sized + io::Write>(&mut self, writer: &mut W, value: f64) -> io::Result<()> {
        writer.write_all(format_f64(value).as_bytes())
    }

    fn write_string_fragment<W: ?Sized + io::Write>(&mut self, writer: &mut W, fragment: &str) -> io::Result<()> {
        write_html_escaped(writer, fragment)
    }
}

struct Indented(PrettyFormatter<'static>);

impl Formatter for Indented {
    fn write_f64<W: ?Sized + io::Write>(&mut self, writer: &mut W, value: f64) -> io::Result<()> {
        writer.write_all(format_f64(value).as_bytes())
    }
    fn write_string_fragment<W: ?Sized + io::Write>(&mut self, writer: &mut W, fragment: &str) -> io::Result<()> {
        write_html_escaped(writer, fragment)
    }
    fn begin_array<W: ?Sized + io::Write>(&mut self, w: &mut W) -> io::Result<()> {
        self.0.begin_array(w)
    }
    fn end_array<W: ?Sized + io::Write>(&mut self, w: &mut W) -> io::Result<()> {
        self.0.end_array(w)
    }
    fn begin_array_value<W: ?Sized + io::Write>(&mut self, w: &mut W, first: bool) -> io::Result<()> {
        self.0.begin_array_value(w, first)
    }
    fn end_array_value<W: ?Sized + io::Write>(&mut self, w: &mut W) -> io::Result<()> {
        self.0.end_array_value(w)
    }
    fn begin_object<W: ?Sized + io::Write>(&mut self, w: &mut W) -> io::Result<()> {
        self.0.begin_object(w)
    }
    fn end_object<W: ?Sized + io::Write>(&mut self, w: &mut W) -> io::Result<()> {
        self.0.end_object(w)
    }
    fn begin_object_key<W: ?Sized + io::Write>(&mut self, w: &mut W, first: bool) -> io::Result<()> {
        self.0.begin_object_key(w, first)
    }
    fn begin_object_value<W: ?Sized + io::Write>(&mut self, w: &mut W) -> io::Result<()> {
        self.0.begin_object_value(w)
    }
    fn end_object_value<W: ?Sized + io::Write>(&mut self, w: &mut W) -> io::Result<()> {
        self.0.end_object_value(w)
    }
}

fn write_html_escaped<W: ?Sized + io::Write>(writer: &mut W, fragment: &str) -> io::Result<()> {
    let mut start = 0;
    for (pos, ch) in fragment.char_indices() {
        let escaped = match ch {
            '<' => "\\u003c",
            '>' => "\\u003e",
            '&' => "\\u0026",
            '\u{2028}' => "\\u2028",
            '\u{2029}' => "\\u2029",
            _ => continue,
        };
        writer.write_all(&fragment.as_bytes()[start..pos])?;
        writer.write_all(escaped.as_bytes())?;
        start = pos + ch.len_utf8();
    }
    writer.write_all(&fragment.as_bytes()[start..])
}

/// Go picks the exponent form below 1e-6 and from 1e21 on.
fn format_f64(value: f64) -> String {
    let abs = value.abs();
    if abs != 0.0 && !(1e-6..1e21).contains(&abs) {
        let text = format!("{value:e}");
        return if text.contains("e-") { text } else { text.replace('e', "e+") };
    }
    format!("{value}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[derive(Debug, Default, Deserialize, PartialEq)]
    #[serde(default)]
    struct Req {
        action: String,
        file_index: i64,
    }
    impl GoFields for Req {
        const FIELDS: &'static [&'static str] = &["action", "file_index"];
    }

    #[test]
    fn writes_like_go() {
        let text = |v: &Value| String::from_utf8(to_vec(v).unwrap()).unwrap();
        assert_eq!(text(&json!("Tom & <Jerry>\u{2028}")), r#""Tom \u0026 \u003cJerry\u003e\u2028""#);
        // values taken from Go's json.Marshal
        for (value, want) in [(0.0, "0"), (12.5, "12.5"), (1e21, "1e+21"), (1e20, "100000000000000000000"), (1e-7, "1e-7"), (0.000001, "0.000001"), (-3.0, "-3")] {
            assert_eq!(text(&json!(value)), want);
        }
        assert_eq!(String::from_utf8(to_vec_indent(&json!({"a": [], "b": {}, "c": [1.0]})).unwrap()).unwrap(),
            "{\n  \"a\": [],\n  \"b\": {},\n  \"c\": [\n    1\n  ]\n}");
    }

    #[test]
    fn reads_like_go() {
        let want = Req { action: "list".into(), file_index: 2 };
        assert_eq!(decode::<Req>(br#"{"Action":"list","FILE_INDEX":2,"x":null}"#).unwrap(), want);
        assert_eq!(decode::<Req>(br#"{"action":"list","file_index":2} trailing"#).unwrap(), want);
        assert_eq!(decode::<Req>(br#"{"action":null}"#).unwrap(), Req::default());
        assert_eq!(decode::<Req>(b"").unwrap_err().to_string(), "EOF");
        assert_eq!(decode::<Req>(b"{").unwrap_err().to_string(), "unexpected EOF");
        assert_eq!(decode::<Req>(b"nope").unwrap_err(), DecodeError::InvalidCharacter("'o'".into()));
        assert!(matches!(decode::<Req>(br#"{"action":1}"#), Err(DecodeError::Type(_))));
    }
}
