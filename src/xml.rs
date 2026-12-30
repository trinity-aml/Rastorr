//! XML in requests, as far as WebDAV and DLNA need it.

use crate::security::redirect::html_escape;
use quick_xml::NsReader;
use quick_xml::events::Event;
use quick_xml::name::{Namespace, ResolveResult};
use std::borrow::Cow;

/// Longer requests have to be refused before they are read; real ones have less than 2 KB.
pub const MAX_TEXT: usize = 64 << 10;
/// Requests need five levels at most
const MAX_DEPTH: usize = 32;
/// The length of all names together. A name space that is declared once belongs to every element, so a
/// short text can stand for gigabytes of names.
const MAX_NAMES: usize = 16 << 10;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Name {
    pub space: String,
    pub local: String,
}

#[derive(Debug)]
pub struct Element<'a> {
    pub name: Name,
    pub children: Vec<Self>,
    pub has_text: bool,
    /// What is between its tags, as it is
    pub inner: &'a str,
}

impl Element<'_> {
    /// Looks up a child by its name alone.
    pub fn child(&self, local: &str) -> Option<&Self> {
        self.children.iter().find(|child| child.name.local == local)
    }

    pub fn is_empty(&self) -> bool {
        self.children.is_empty() && !self.has_text
    }

    /// The text of an element without children.
    pub fn text(&self) -> String {
        quick_xml::escape::unescape(self.inner).map_or_else(|_| self.inner.to_owned(), Cow::into_owned)
    }
}

/// Reads the first element, whatever follows it. `None` if the text is not XML, or more than any
/// request needs.
pub fn parse(text: &str) -> Option<Element<'_>> {
    // the reader leaves it out of positions
    let text = text.trim_start_matches('\u{feff}');
    let mut reader = NsReader::from_str(text);
    reader.config_mut().expand_empty_elements = true;
    let mut open: Vec<(Element<'_>, usize)> = Vec::new();
    let mut names = 0;
    loop {
        let position = usize::try_from(reader.buffer_position()).ok()?;
        let (space, event) = reader.read_resolved_event().ok()?;
        match event {
            Event::Start(tag) => {
                let space = match space {
                    ResolveResult::Bound(Namespace(space)) => Cow::Borrowed(space),
                    ResolveResult::Unbound => Cow::Borrowed(""),
                    ResolveResult::Unknown(prefix) => Cow::Owned(prefix),
                };
                let local = tag.local_name().as_ref().to_owned();
                names += space.len() + local.len();
                if open.len() == MAX_DEPTH || names > MAX_NAMES || !is_name(&local) {
                    return None;
                }
                let name = Name { space: space.into_owned(), local };
                let element = Element { name, children: Vec::new(), has_text: false, inner: "" };
                open.push((element, usize::try_from(reader.buffer_position()).ok()?));
            }
            Event::End(_) => {
                let (mut element, start) = open.pop()?;
                element.inner = text.get(start..position).unwrap_or_default();
                match open.last_mut() {
                    Some((parent, _)) => parent.children.push(element),
                    None => return Some(element),
                }
            }
            Event::Text(_) | Event::CData(_) | Event::GeneralRef(_) => {
                if let Some((element, _)) = open.last_mut() {
                    element.has_text = true;
                }
            }
            Event::Eof => return None,
            _ => {}
        }
    }
}

/// Names of properties are repeated in the answer.
fn is_name(name: &str) -> bool {
    let is_allowed = |char: char| char.is_ascii_alphanumeric() || matches!(char, '_' | '-' | '.') || !char.is_ascii();
    name.chars().all(is_allowed) && name.starts_with(|char: char| char.is_ascii_alphabetic() || char == '_' || !char.is_ascii())
}

/// XML may not have some characters at all, not even escaped. One of them in the title of a torrent
/// would make the whole list unreadable.
pub fn escape(text: &str) -> String {
    let is_forbidden = |char: char| char < ' ' || matches!(char, '\u{fffe}' | '\u{ffff}');
    html_escape(text).replace('\t', "&#x9;").replace('\n', "&#xA;").replace('\r', "&#xD;").replace(is_forbidden, "\u{fffd}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn elements_are_read() {
        let text = "\u{feff}<?xml version='1.0'?><!-- x --><D:a xmlns:D='DAV:' xmlns='n:'> <b><c>1 &amp; <D:d/></c></b><E:e/></D:a><rest";
        let root = parse(text).unwrap();
        assert_eq!((&*root.name.space, &*root.name.local, root.has_text, root.children.len()), ("DAV:", "a", true, 2));
        let c = root.child("b").and_then(|b| b.child("c")).unwrap();
        assert_eq!((c.name.space.as_str(), c.inner, c.children[0].inner), ("n:", "1 &amp; <D:d/>", ""));
        assert!(c.has_text && c.children[0].is_empty());
        assert_eq!(c.text(), "1 & <D:d/>");
        assert_eq!(root.child("e").unwrap().name.space, "E");
        for wrong in ["", " ", "x", "<a>", "<a></b>", "<a", "<1/>", "<a\"b/>", &"<a>".repeat(100_000)] {
            assert!(parse(wrong).is_none(), "{wrong:.20}");
        }
    }

    #[test]
    fn text_is_escaped() {
        assert_eq!(escape("a\t<\u{1}'"), "a&#x9;&lt;\u{fffd}&#39;");
        assert_eq!(escape("\u{fffe}\u{fffd}\u{ffff}\u{10000}ё"), "\u{fffd}\u{fffd}\u{fffd}\u{10000}ё");
    }

    /// 140 KB have taken a gigabyte.
    #[test]
    fn long_name_spaces_are_not_repeated() {
        let list = |space: usize, count: usize| format!("<a xmlns='{}'>{}</a>", "x".repeat(space), "<b/>".repeat(count));
        assert_eq!(parse(&list(100, 100)).unwrap().children.len(), 100);
        for (space, count) in [(100_000, 0), (1000, 20), (0, 20_000)] {
            assert!(parse(&list(space, count)).is_none(), "{space} {count}");
        }
        let unknown = format!("<a>{}</a>", format!("<{}:b/>", "x".repeat(1000)).repeat(20));
        assert!(parse(&unknown).is_none());
    }
}
