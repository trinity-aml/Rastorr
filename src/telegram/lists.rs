//! Lists of torrents that are shown page by page.

use super::api::{Button, Keyboard, Result};
use super::live;
use super::talk::Talk;
use super::texts::{escape, signed_size};
use crate::config::query_escape;
use crate::library::{Found, blocking};
use std::ops::Range;
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum List {
    /// One message for every torrent, see [`torrents`]
    Torrents,
    Hashes,
    Saved,
    Export,
    States,
}

impl List {
    /// The list to which a button for turning pages or for an update belongs.
    pub fn of_button(action: &str) -> Option<Self> {
        Some(match action {
            "flist" | "frefresh" => Self::Torrents,
            "fhash" | "fhashrefresh" => Self::Hashes,
            "fdb" | "fdbrefresh" => Self::Saved,
            "fexport" | "fexportrefresh" => Self::Export,
            "fstatusall" | "fstatusallrefresh" => Self::States,
            _ => return None,
        })
    }

    fn actions(self) -> (&'static str, &'static str) {
        match self {
            Self::Torrents => ("flist", "frefresh"),
            Self::Hashes => ("fhash", "fhashrefresh"),
            Self::Saved => ("fdb", "fdbrefresh"),
            Self::Export => ("fexport", "fexportrefresh"),
            Self::States => ("fstatusall", "fstatusallrefresh"),
        }
    }

    fn page_size(self) -> usize {
        if matches!(self, Self::Torrents | Self::States) { 5 } else { 10 }
    }
}

/// A part of a list.
pub struct Page {
    pub number: usize,
    pub count: usize,
    pub items: Range<usize>,
}

impl Page {
    /// The page with this number, or the last one. The list must not be empty.
    pub fn new(number: usize, items: usize, size: usize) -> Self {
        let count = items.div_ceil(size);
        let number = number.min(count - 1);
        Self { number, count, items: number * size..((number + 1) * size).min(items) }
    }

    /// Buttons to turn the pages and to update this one. `more` follows the number of the page.
    pub fn buttons(&self, (turn, update): (&str, &str), more: &str) -> Vec<Button> {
        let mut buttons = Vec::new();
        let to = |page: usize| format!("{page}{more}");
        if self.number > 0 {
            buttons.push(Button::new("◀️", turn, &to(self.number - 1)));
        }
        if self.count > 1 {
            buttons.push(Button::new(self.to_string(), "fnop", ""));
        }
        if self.number + 1 < self.count {
            buttons.push(Button::new("▶️", turn, &to(self.number + 1)));
        }
        buttons.push(Button::new("🔄", update, &to(self.number)));
        buttons
    }
}

impl std::fmt::Display for Page {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}/{}", self.number + 1, self.count)
    }
}

/// Sends a message with buttons for every torrent of a page.
pub async fn torrents(talk: &Talk, page: usize, is_compact: bool) -> Result {
    let torrents = talk.bot.app.library.list().await;
    if torrents.is_empty() {
        return talk.say(talk.text("no_torrents")).await;
    }
    let page = Page::new(page, torrents.len(), List::Torrents.page_size());
    for torrent in &torrents[page.items.clone()] {
        let status = torrent.status();
        let button = |text, action| Button::new(talk.text(text), action, &status.hash);
        let (files, delete, state) = (button("btn_files", "files"), button("btn_delete", "delete"), button("btn_status", "fstatus"));
        let rows = if is_compact {
            vec![vec![files, state, delete]]
        } else {
            let others = vec![button("btn_link", "flink"), button("btn_drop", "fdrop")];
            vec![vec![files, delete, state, button("btn_m3u", "fm3u")], others]
        };
        let mut text = format!("<b>{}</b>", escape(&status.title));
        if status.torrent_size > 0 {
            text += &format!(" <i>{}</i>", signed_size(status.torrent_size));
        }
        text += &format!("\n<code>{}</code>", status.hash);
        talk.show(&text, &Keyboard { inline_keyboard: rows }).await?;
    }
    let buttons = page.buttons(List::Torrents.actions(), if is_compact { "|1" } else { "|0" });
    talk.show(&format!("{} {page}", talk.text("page")), &Keyboard::row(buttons)).await.map(drop)
}

/// Sends a page of any other list.
pub async fn show(talk: &Talk, list: List, page: usize) -> Result {
    let bot = &talk.bot;
    // title, hash and size
    let torrents: Vec<(String, String, i64)> = if list == List::Saved {
        let store = Arc::clone(&bot.app.store);
        blocking(move || store.torrents()).await.into_iter().map(|record| (record.title, record.info_hash.to_string(), record.size)).collect()
    } else {
        bot.app.library.list().await.iter().map(|found| (title(found), found.hash().to_string(), 0)).collect()
    };
    if torrents.is_empty() {
        return talk.say(talk.text(if list == List::Saved { "db_empty" } else { "no_torrents" })).await;
    }
    let page = Page::new(page, torrents.len(), list.page_size());
    let shown = torrents[page.items.clone()].iter().zip(page.items.start + 1..);
    let head = |icon, title| format!("{icon} <b>{}</b> ({})\n\n", talk.text(title), torrents.len());
    let items = shown.map(|((title, hash, size), number)| {
        let title = escape(title);
        match list {
            List::Hashes => format!("{number}. <code>{hash}</code>\n   {title}"),
            List::Saved if *size > 0 => format!("{number}. <b>{title}</b> <i>{}</i>\n<code>{hash}</code>", signed_size(*size)),
            List::Saved => format!("{number}. <b>{title}</b>\n<code>{hash}</code>"),
            _ => format!("{number}. {title}\n<code>{hash}</code>"),
        }
    });
    let text = match list {
        List::States => {
            let found = bot.app.library.list().await;
            let states = found.iter().skip(page.items.start).take(page.items.len());
            states.map(|found| live::describe(talk.language(), found)).collect::<Vec<_>>().join("\n\n")
        }
        List::Hashes => head("🔑", "hash_title") + &items.collect::<Vec<_>>().join("\n\n"),
        List::Saved => head("📁", "db_title") + &items.collect::<Vec<_>>().join("\n\n"),
        _ => head("📁", "export_title") + &items.collect::<Vec<_>>().join("\n\n"),
    };
    talk.show(&text, &Keyboard::row(page.buttons(list.actions(), ""))).await.map(drop)
}

/// The title, or the name if it has none.
fn title(found: &Found) -> String {
    let status = found.status();
    if status.title.is_empty() { status.name } else { status.title }
}

/// All hashes, or that of one torrent.
pub async fn hash(talk: &Talk, words: &[&str]) -> Result {
    let Some(word) = words.first() else { return show(talk, List::Hashes, 0).await };
    let torrents = talk.bot.app.library.list().await;
    if torrents.is_empty() {
        return talk.say(talk.text("no_torrents")).await;
    }
    let found = word.parse::<usize>().ok().and_then(|number| torrents.get(number.checked_sub(1)?));
    match found {
        Some(found) => talk.say(&format!("🔑 <code>{}</code>", found.hash())).await,
        None => talk.say(talk.text("invalid_index")).await,
    }
}

/// Sends a file with magnet links of all torrents and a list of them.
pub async fn export(talk: &Talk) -> Result {
    let torrents = talk.bot.app.library.list().await;
    if torrents.is_empty() {
        return talk.say(talk.text("no_torrents")).await;
    }
    let magnet = |found: &Found| {
        let (title, hash) = (title(found), found.hash());
        let name = if title.is_empty() { String::new() } else { format!("&dn={}", query_escape(&title)) };
        format!("magnet:?xt=urn:btih:{hash}{name}")
    };
    let magnets: Vec<String> = torrents.iter().map(magnet).collect();
    let caption = format!("📁 {}", talk.text("export_file_caption"));
    talk.bot.api.send_file(talk.here(), "torrents.txt", &caption, magnets.join("\n").into_bytes()).await?;
    show(talk, List::Export, 0).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pages_have_buttons_to_their_neighbours() {
        let buttons = |number, items| {
            let page = Page::new(number, items, 5);
            let buttons = page.buttons(("turn", "update"), "|x");
            (page.items, buttons.iter().map(|button| button.callback_data.replace('\x0c', "")).collect::<Vec<_>>().join(" "))
        };
        assert_eq!(buttons(0, 5), (0..5, "update|0|x".to_owned()));
        assert_eq!(buttons(0, 6), (0..5, "fnop turn|1|x update|0|x".to_owned()));
        assert_eq!(buttons(1, 11), (5..10, "turn|0|x fnop turn|2|x update|1|x".to_owned()));
        assert_eq!(buttons(9, 11), (10..11, "turn|1|x fnop update|2|x".to_owned()));
    }
}
