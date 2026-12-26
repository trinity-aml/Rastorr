//! XML in requests, as far as WebDAV and DLNA need it.

use crate::security::redirect::html_escape;
use quick_xml::NsReader;
use quick_xml::events::Event;
use quick_xml::name::{Namespace, ResolveResult};
use std::borrow::Cow;

/// Requests need five levels at most
const MAX_DEPTH: usize = 32;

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

/// Reads the first element, whatever follows it. `None` if the text is not XML.
pub fn parse(text: &str) -> Option<Element<'_>> {
    // the reader leaves it out of positions
    let text = text.trim_start_matches('\u{feff}');
    let mut reader = NsReader::from_str(text);
    reader.config_mut().expand_empty_elements = true;
    let mut open: Vec<(Element<'_>, usize)> = Vec::new();
    loop {
        let position = usize::try_from(reader.buffer_position()).ok()?;
        let (space, event) = reader.read_resolved_event().ok()?;
        match event {
            Event::Start(tag) => {
                let space = match space {
                    ResolveResult::Bound(Namespace(space)) => space.to_owned(),
                    ResolveResult::Unbound => String::new(),
                    ResolveResult::Unknown(prefix) => prefix,
                };
                let local = tag.local_name().as_ref().to_owned();
                if open.len() == MAX_DEPTH || !is_name(&local) {
                    return None;
                }
                let element = Element { name: Name { space, local }, children: Vec::new(), has_text: false, inner: "" };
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

pub fn escape(text: &str) -> String {
    html_escape(text).replace('\t', "&#x9;").replace('\n', "&#xA;").replace('\r', "&#xD;").replace(|char: char| char < ' ', "\u{fffd}")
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
    }
}
