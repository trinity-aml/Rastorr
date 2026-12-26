//! Locks. Nothing can be written, but some clients only show a file after they have locked it.

use std::collections::BTreeMap;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, UNIX_EPOCH};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Lock {
    /// A clean path
    pub root: String,
    /// Only the resource itself is locked, not what is in it
    pub is_shallow: bool,
    /// Without end if `None`
    pub duration: Option<Duration>,
    /// XML that the client has sent
    pub owner: String,
}

impl Lock {
    fn covers(&self, path: &str) -> bool {
        self.root == path || (!self.is_shallow && is_inside(path, &self.root))
    }
}

fn is_inside(path: &str, folder: &str) -> bool {
    folder == "/" || path.strip_prefix(folder).is_some_and(|rest| rest.starts_with('/'))
}

pub struct Locks(Mutex<Table>);

struct Table {
    last_token: u64,
    locks: BTreeMap<String, (Lock, Option<Instant>)>,
}

impl Default for Locks {
    fn default() -> Self {
        // the tokens of a server that ran before must not fit
        let last_token = UNIX_EPOCH.elapsed().map_or(0, |time| time.as_secs());
        Self(Mutex::new(Table { last_token, locks: BTreeMap::new() }))
    }
}

impl Locks {
    fn table(&self) -> MutexGuard<'_, Table> {
        let mut table = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let now = Instant::now();
        table.locks.retain(|_, (_, end)| end.is_none_or(|end| end > now));
        table
    }

    /// Returns the token of the new lock, or `None` if another one is in the way.
    pub fn create(&self, lock: Lock) -> Option<String> {
        let mut table = self.table();
        if !table.is_free(&lock.root, lock.is_shallow) {
            return None;
        }
        table.last_token += 1;
        let (token, end) = (table.last_token.to_string(), lock.duration.map(|duration| Instant::now() + duration));
        table.locks.insert(token.clone(), (lock, end));
        Some(token)
    }

    pub fn refresh(&self, token: &str, duration: Option<Duration>) -> Option<Lock> {
        let mut table = self.table();
        let (lock, end) = table.locks.get_mut(token)?;
        lock.duration = duration;
        *end = duration.map(|duration| Instant::now() + duration);
        Some(lock.clone())
    }

    /// Returns whether there was such a lock.
    pub fn remove(&self, token: &str) -> bool {
        self.table().locks.remove(token).is_some()
    }

    /// Whether a client without a token may change the resource.
    pub fn is_free(&self, path: &str) -> bool {
        self.table().is_free(path, true)
    }

    /// Whether one of the tokens is for the resource.
    pub fn is_held(&self, path: &str, tokens: &[String]) -> bool {
        let table = self.table();
        tokens.iter().filter_map(|token| table.locks.get(token)).any(|(lock, _)| lock.covers(path))
    }
}

impl Table {
    fn is_free(&self, path: &str, is_shallow: bool) -> bool {
        !self.locks.values().any(|(lock, _)| lock.covers(path) || (!is_shallow && is_inside(&lock.root, path)))
    }
}

/// A list from the header `If`: the tokens a client has for a resource.
#[derive(Debug, PartialEq, Eq)]
pub struct Tokens {
    /// The URL, if it is not that of the request
    pub resource: Option<String>,
    /// Empty ones stand for conditions of another kind
    pub tokens: Vec<String>,
}

#[derive(Debug, PartialEq, Eq)]
enum Token<'a> {
    End,
    Open,
    Close,
    Not,
    /// `<text>`
    Angle(&'a str),
    /// `[text]`
    Square(&'a str),
    Word(&'a str),
}

fn next_token<'a>(text: &mut &'a str) -> Option<Token<'a>> {
    let start = text.trim_start_matches([' ', '\t']);
    let Some(first) = start.chars().next() else {
        *text = start;
        return Some(Token::End);
    };
    let enclosed = |end: char| start[1..].split_once(end);
    let (token, rest) = match first {
        '(' => (Token::Open, &start[1..]),
        ')' => (Token::Close, &start[1..]),
        '<' => enclosed('>').map(|(inner, rest)| (Token::Angle(inner), rest))?,
        '[' => enclosed(']').map(|(inner, rest)| (Token::Square(inner), rest))?,
        '>' | ']' => return None,
        _ => {
            let end = start.find([' ', '\t', '(', ')', '<', '>', '[', ']']).unwrap_or(start.len());
            let word = &start[..end];
            (if word == "Not" { Token::Not } else { Token::Word(word) }, &start[end..])
        }
    };
    *text = rest;
    Some(token)
}

/// Reads the header `If`; `None` if it is wrong.
pub fn parse_if(header: &str) -> Option<Vec<Tokens>> {
    let mut text = header.trim();
    let is_tagged = text.starts_with('<');
    let (mut lists, mut resource) = (Vec::new(), None);
    let mut has_list = true;
    loop {
        match next_token(&mut text)? {
            Token::Angle(url) if is_tagged && has_list => (resource, has_list) = (Some(url.to_owned()), false),
            Token::Open => {
                lists.push(Tokens { resource: resource.clone(), tokens: parse_list(&mut text)? });
                has_list = true;
            }
            _ => return None,
        }
        if text.is_empty() && has_list {
            return Some(lists);
        }
    }
}

fn parse_list(text: &mut &str) -> Option<Vec<String>> {
    let mut tokens = Vec::new();
    loop {
        let mut token = next_token(text)?;
        if token == Token::Not {
            token = next_token(text)?;
        } else if token == Token::Close {
            return (!tokens.is_empty()).then_some(tokens);
        }
        match token {
            Token::Angle(token) | Token::Word(token) => tokens.push(token.to_owned()),
            Token::Square(_) => tokens.push(String::new()),
            _ => return None,
        }
    }
}

/// Reads the header `Timeout`; `None` if it is wrong.
pub fn parse_timeout(header: &str) -> Option<Option<Duration>> {
    let first = header.split(',').next().unwrap_or_default().trim();
    if header.is_empty() || first == "Infinite" {
        return Some(None);
    }
    let seconds = first.strip_prefix("Second-").filter(|text| text.starts_with(|char: char| char.is_ascii_digit()))?;
    seconds.parse::<u32>().ok().map(|seconds| Some(Duration::from_secs(seconds.into())))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lock(root: &str, is_shallow: bool) -> Lock {
        Lock { root: root.to_owned(), is_shallow, duration: None, owner: String::new() }
    }

    #[test]
    fn locks_exclude_each_other() {
        let locks = Locks::default();
        let deep = locks.create(lock("/a/b", false)).unwrap();
        for (path, is_shallow, is_free) in [
            ("/a/b", true, false), ("/a/b/c", true, false), ("/a", false, false), ("/", false, false), ("/a", true, true),
            ("/a/bc", false, true),
        ] {
            let other = locks.create(lock(path, is_shallow));
            assert_eq!(other.is_some(), is_free, "{path}");
            other.inspect(|token| assert!(locks.remove(token)));
        }
        assert!(locks.is_held("/a/b/c", &[String::new(), deep.clone()]) && !locks.is_held("/a", std::slice::from_ref(&deep)));
        assert!(!locks.is_free("/a/b/c") && locks.is_free("/a"));
        assert_eq!(locks.refresh(&deep, Some(Duration::ZERO)).unwrap().duration, Some(Duration::ZERO));
        assert!(locks.is_free("/a/b") && !locks.remove(&deep) && locks.refresh(&deep, None).is_none());
    }

    #[test]
    fn headers_are_read() {
        let list = |resource: Option<&str>, tokens: &[&str]| Tokens {
            resource: resource.map(str::to_owned),
            tokens: tokens.iter().map(|token| (*token).to_owned()).collect(),
        };
        assert_eq!(parse_if(" (<1> [\"x\"])(Not 2) ").unwrap(), [list(None, &["1", ""]), list(None, &["2"])]);
        assert_eq!(parse_if("<u> (<1>) (<2>) <v>(<3>)").unwrap(), [list(Some("u"), &["1"]), list(Some("u"), &["2"]), list(Some("v"), &["3"])]);
        for wrong in ["", "x", "()", "(", "(<1>", "(<1)", "<u>", "<u> <v> (<1>)", "(<1>) <u>", "(<1>) x", "(Not)", "(])"] {
            assert_eq!(parse_if(wrong), None, "{wrong}");
        }
        let seconds = |seconds| Some(Some(Duration::from_secs(seconds)));
        assert_eq!(["", "Infinite, Second-1", "Second-5", " Second-7 ,x"].map(parse_timeout), [Some(None), Some(None), seconds(5), seconds(7)]);
        assert_eq!(["5", "Second-", "Second-+5", "Second-4294967296"].map(parse_timeout), [None; 4]);
    }
}
