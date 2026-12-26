//! Query parameters the way Go reads them.

use percent_encoding::percent_decode_str;

/// Undoes `url.QueryEscape`; `None` if an escape is broken.
pub fn unescape(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    for (i, _) in text.match_indices('%') {
        if !bytes.get(i + 1..i + 3)?.iter().all(u8::is_ascii_hexdigit) {
            return None;
        }
    }
    Some(percent_decode_str(&text.replace('+', " ")).decode_utf8_lossy().into_owned())
}

/// The parameters of a request. Those with broken escapes or semicolons do not count.
#[derive(Debug, Default)]
pub struct Query(Vec<(String, String)>);

impl Query {
    pub fn new(query: Option<&str>) -> Self {
        let pairs = query.unwrap_or_default().split('&').filter(|pair| !pair.is_empty() && !pair.contains(';'));
        Self(pairs.filter_map(|pair| {
            let (name, value) = pair.split_once('=').unwrap_or((pair, ""));
            Some((unescape(name)?, unescape(value)?))
        }).collect())
    }

    pub fn has(&self, name: &str) -> bool {
        self.0.iter().any(|(other, _)| other == name)
    }

    /// The first value, empty if there is none.
    pub fn get(&self, name: &str) -> &str {
        self.0.iter().find(|(other, _)| other == name).map_or("", |(_, value)| value)
    }

    /// Every value of a parameter that can be repeated.
    pub fn all(&self, name: &str) -> impl Iterator<Item = &str> {
        self.0.iter().filter(move |(other, _)| other == name).map(|(_, value)| &**value)
    }

    /// A value that clients may have escaped twice. What cannot be unescaped again, such as
    /// `100% Pure`, stays as it is.
    pub fn get_unescaped(&self, name: &str) -> String {
        let value = self.get(name);
        unescape(value).unwrap_or_else(|| value.to_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_are_read_as_go_does() {
        let query = Query::new(Some("a=1+2%2B&play&b=%zz&c=x;y&a=3&d=100%25+Pure&e=a%2520b"));
        assert_eq!((query.get("a"), query.get("play"), query.get("b")), ("1 2+", "", ""));
        assert!(query.all("a").eq(["1 2+", "3"]));
        assert!(query.has("play") && !query.has("b") && !query.has("c") && !query.has("x"));
        assert_eq!((query.get_unescaped("d"), query.get_unescaped("e")), ("100% Pure".to_owned(), "a b".to_owned()));
    }
}
