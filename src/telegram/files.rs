//! The list of the files of a torrent, with buttons to send, open and preload them.

use super::api::{Button, Keyboard, Result};
use super::lists::Page;
use super::talk::Talk;
use super::texts::{escape, signed_size, size};
use crate::config::InfoHash;
use crate::engine::names::base;
use crate::library::blocking;
use crate::library::status::TorrentStatus;
use crate::web::api::playlist::path_escape;
use std::collections::HashSet;
use std::sync::Arc;

/// Telegram limits the size of a keyboard
const PAGE: usize = 5;
/// Length of the text of a button
const MAX_TEXT: usize = 64;

/// Two numbers of files, such as `2-12`.
pub fn range(text: &str) -> Option<(usize, usize)> {
    let (from, to) = text.split_once('-')?;
    let (from, to) = (from.trim().parse().ok()?, to.trim().parse().ok()?);
    (1 <= from && from <= to).then_some((from, to))
}

/// Sends the list once the files are known.
pub async fn open(talk: &Talk, hash: InfoHash) -> Result {
    let bot = &talk.bot;
    talk.note("").await?;
    let waiting = bot.api.send_text(talk.private(), talk.text("connecting"), None).await?;
    let Some(status) = load(talk, hash).await else {
        return bot.api.edit(&waiting, &talk.not_found(hash), None).await;
    };
    let _ = bot.api.delete(&waiting).await;
    if let Some((text, keyboard)) = view(talk, &status, 0).await {
        bot.api.send_text(talk.private(), &text, Some(&keyboard)).await?;
    }
    Ok(())
}

/// Shows another page in the same message.
pub async fn turn(talk: &Talk, hash: InfoHash, page: usize) -> Result {
    let Some(status) = load(talk, hash).await else {
        return talk.say(&talk.not_found(hash)).await;
    };
    match view(talk, &status, page).await {
        Some((text, keyboard)) => talk.replace(&text, &keyboard).await,
        None => Ok(()),
    }
}

/// Starts the torrent and waits for its info. `None` if it is not here or nobody has the info.
async fn load(talk: &Talk, hash: InfoHash) -> Option<TorrentStatus> {
    let library = &talk.bot.app.library;
    let entry = library.load(library.get(hash).await?).await?;
    entry.ready().await.then(|| entry.status())
}

async fn view(talk: &Talk, status: &TorrentStatus, page: usize) -> Option<(String, Keyboard)> {
    let (files, hash) = (&status.file_stats, &status.hash);
    if files.is_empty() {
        return None;
    }
    let page = Page::new(page, files.len(), PAGE);
    let viewed = {
        let (store, hash) = (Arc::clone(&talk.bot.app.store), hash.clone());
        blocking(move || store.viewed(&hash)).await
    };
    let viewed: HashSet<i64> = viewed.unwrap_or_default().into_iter().map(|viewed| viewed.file_index).collect();

    let mut text = format!("📁 <b>{}</b> <i>{}</i>\n\n<code>{hash}</code>", escape(&status.title), signed_size(status.torrent_size));
    if page.count > 1 {
        text += &format!("\n\n{} {page}", talk.text("page"));
    }
    if files.len() > 1 {
        text += &format!("\n\n{}", talk.fill("files_range_hint", &[&files.len()]));
    }
    let host = talk.bot.host();
    let mut rows: Vec<Vec<Button>> = Vec::new();
    for file in &files[page.items.clone()] {
        let (id, name) = (file.id, base(&file.path));
        let mark = if i64::try_from(id).is_ok_and(|id| viewed.contains(&id)) { "✓ " } else { "" };
        let label = format!("{mark}#{id}: {} — {name}", size(file.length));
        let url = format!("{host}/stream/{}?link={hash}&index={id}&play", path_escape(name));
        let argument = format!("{hash}|{id}");
        rows.push(vec![
            Button::new(fit(&label), "upload", &argument),
            Button::link(talk.text("files_link"), url),
            Button::new("⏳", "fpreload", &argument),
        ]);
    }
    rows.push(page.buttons(("fitems", "fifresh"), &format!("|{hash}")));
    if files.len() > 1 {
        rows.push(vec![Button::new(talk.text("files_download_all"), "fall", &format!("all|{hash}"))]);
    }
    Some((text, Keyboard { inline_keyboard: rows }))
}

/// Shortens the text of a button.
fn fit(label: &str) -> String {
    if label.chars().count() <= MAX_TEXT { label.to_owned() } else { label.chars().take(MAX_TEXT - 1).chain(['…']).collect() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ranges_have_two_ordered_numbers() {
        assert_eq!([range("2-12"), range(" 3 - 3 ")], [Some((2, 12)), Some((3, 3))]);
        assert_eq!(["5", "0-3", "4-2", "1-2-3", "a-b", "-1-2"].map(range), [None; 6]);
    }

    #[test]
    fn labels_are_cut_by_characters() {
        assert_eq!(fit(&"я".repeat(64)), "я".repeat(64));
        assert_eq!(fit(&"я".repeat(65)), "я".repeat(63) + "…");
    }
}
