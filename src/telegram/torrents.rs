//! What can be done with the torrents of the server, and what is told about them.

use super::api::Result;
use super::talk::Talk;
use super::texts::{escape, signed_size, size};
use crate::config::{InfoHash, Viewed};
use crate::library::{Details, Found, blocking};
use crate::web::api::stream::active_streams;
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::sync::Arc;

pub async fn remove(talk: &Talk, words: &[&str]) -> Result {
    let app = &talk.bot.app;
    let Some(hash) = talk.torrent(words.first()).await else { return talk.say(talk.text("remove_usage")).await };
    if !app.library.contains(hash).await {
        return talk.say(&talk.not_found(hash)).await;
    }
    app.remove_torrent(hash).await;
    talk.say(&talk.fill("remove_done", &[&hash])).await
}

/// Ends a torrent; if it is saved, it stays in the list.
pub async fn drop(talk: &Talk, words: &[&str]) -> Result {
    let Some(hash) = talk.torrent(words.first()).await else { return talk.say(talk.text("remove_usage")).await };
    talk.bot.app.drop_torrent(hash).await;
    talk.say(&talk.fill("drop_done_hash", &[&hash])).await
}

pub async fn ask_to_clear(talk: &Talk) -> Result {
    match talk.bot.app.library.list().await.len() {
        0 => talk.say(talk.text("no_torrents")).await,
        count => talk.ask(&talk.fill("clear_confirm", &[&count]), "fclear").await,
    }
}

/// Deletes all torrents.
pub async fn clear(talk: &Talk, is_sure: bool) -> Result {
    if !is_sure {
        talk.note(talk.text("canceled")).await?;
        talk.forget().await;
        return Ok(());
    }
    let torrents = talk.bot.app.library.list().await;
    for torrent in &torrents {
        talk.bot.app.remove_torrent(torrent.hash()).await;
    }
    talk.note(talk.text("deleted")).await?;
    talk.forget().await;
    talk.say(&talk.fill("clear_done", &[&torrents.len()])).await
}

/// `/set <torrent> <title>`
pub async fn rename(talk: &Talk, words: &[&str]) -> Result {
    let [torrent, title @ ..] = words else { return talk.say(talk.text("set_usage")).await };
    let library = &talk.bot.app.library;
    // in an answer to a torrent all words are the title
    let (hash, title) = match (talk.torrent(Some(torrent)).await, talk.torrent(None).await) {
        (Some(hash), None) => (hash, title),
        (_, Some(hash)) => (hash, words),
        (None, None) => return talk.say(talk.text("invalid_hash")).await,
    };
    if title.is_empty() {
        return talk.say(talk.text("set_usage")).await;
    }
    let Some(found) = library.get(hash).await else { return talk.say(&talk.not_found(hash)).await };
    let title = title.join(" ");
    library.set(hash, Details { title: title.clone(), data: String::new(), ..found.details() }).await;
    talk.bot.app.torrents_changed();
    talk.say(&talk.fill("set_done", &[&escape(&title)])).await
}

/// Finds the torrent of a command, or says what is wrong.
async fn find(talk: &Talk, word: Option<&&str>, usage: &'static str) -> Result<Option<(InfoHash, Found)>> {
    let Some(hash) = talk.torrent(word).await else {
        talk.say(talk.text(usage)).await?;
        return Ok(None);
    };
    let found = talk.bot.app.library.get(hash).await;
    if found.is_none() {
        talk.say(&talk.not_found(hash)).await?;
    }
    Ok(found.map(|found| (hash, found)))
}

async fn say_link(talk: &Talk, hash: InfoHash, file: usize) -> Result {
    let url = format!("{}/play/{hash}/{file}", talk.bot.host());
    talk.say(&talk.fill("link_play", &[&url])).await
}

/// `/link <torrent> [file]`
pub async fn link(talk: &Talk, words: &[&str]) -> Result {
    let Some((hash, _)) = find(talk, words.first(), "link_usage").await? else { return Ok(()) };
    let file = words.get(1).and_then(|word| word.parse().ok()).filter(|file| *file > 0);
    say_link(talk, hash, file.unwrap_or(1)).await
}

/// Asks for the file first if there are several.
pub async fn link_pressed(talk: &Talk, hash: InfoHash, file: Option<usize>) -> Result {
    use super::api::{Button, Keyboard};
    const MAX_FILES: usize = 5;
    let library = &talk.bot.app.library;
    let Some(found) = library.get(hash).await else {
        return talk.note(talk.text("torrent_not_found")).await;
    };
    talk.note("").await?;
    if let Some(file) = file {
        return say_link(talk, hash, file).await;
    }
    let files = match library.load(found).await {
        Some(entry) if entry.info().is_some() => entry.status().file_stats,
        _ => Vec::new(),
    };
    if files.len() < 2 {
        return say_link(talk, hash, 1).await;
    }
    let button = |id: usize| vec![Button::new(format!("#{id}"), "flink", &format!("{hash}|{id}"))];
    let rows = files.iter().take(MAX_FILES).map(|file| button(file.id)).collect();
    talk.show(&format!("🔗 {}:", talk.text("btn_link")), &Keyboard { inline_keyboard: rows }).await.map(std::mem::drop)
}

/// `/m3u <torrent> [fromlast]`
pub async fn playlist(talk: &Talk, words: &[&str]) -> Result {
    let Some((hash, _)) = find(talk, words.first(), "m3u_usage").await? else { return Ok(()) };
    let from_last = words.get(1).is_some_and(|word| word.eq_ignore_ascii_case("fromlast"));
    say_playlist(talk, hash, if from_last { "&fromlast=1" } else { "" }).await
}

async fn say_playlist(talk: &Talk, hash: InfoHash, more: &str) -> Result {
    let url = escape(&format!("{}/playlist?hash={hash}{more}", talk.bot.host()));
    talk.say(&talk.fill("m3u_playlist", &[&url])).await
}

pub async fn playlist_pressed(talk: &Talk, hash: InfoHash) -> Result {
    if !talk.bot.app.library.contains(hash).await {
        return talk.note(talk.text("torrent_not_found")).await;
    }
    talk.note("").await?;
    say_playlist(talk, hash, "").await
}

/// Fills the cache in the background.
fn start_preload(talk: &Talk, found: Found, file: usize) {
    let library = Arc::clone(&talk.bot.app.library);
    talk.bot.spawn(async move {
        if let Some(entry) = library.load(found).await {
            library.preload(&entry, Some(file)).await;
        }
    });
}

/// `/preload <torrent> <file>`
pub async fn preload(talk: &Talk, words: &[&str]) -> Result {
    let [torrent, file, ..] = words else { return talk.say(talk.text("preload_usage")).await };
    let Some(file) = file.parse().ok().filter(|file| *file > 0) else {
        return talk.say(talk.text("preload_invalid")).await;
    };
    let Some((_, found)) = find(talk, Some(torrent), "invalid_hash").await? else { return Ok(()) };
    start_preload(talk, found, file);
    talk.say(&talk.fill("preload_started", &[&file])).await
}

pub async fn preload_pressed(talk: &Talk, hash: InfoHash, file: usize) -> Result {
    let Some(found) = talk.bot.app.library.get(hash).await else {
        return talk.note(talk.text("torrent_not_found")).await;
    };
    start_preload(talk, found, file);
    talk.note(&talk.fill("preload_btn", &[&file])).await
}

/// `/cache <torrent>`
pub async fn cache(talk: &Talk, words: &[&str]) -> Result {
    let Some((hash, found)) = find(talk, words.first(), "cache_usage").await? else { return Ok(()) };
    let state = match found {
        Found::Live(entry) => entry.cache_state(),
        Found::Saved(_) => None,
    };
    let Some(state) = state else { return talk.say(&talk.fill("cache_unavailable", &[&hash])).await };
    let text = format!(
        "💾 <b>{}</b>\n\n{}: {}\n{}: {}\n{}: {}\n{}: {}\n<code>{hash}</code>",
        escape(&state.torrent.title),
        talk.text("cache_capacity"),
        size(state.capacity),
        talk.text("cache_filled"),
        size(state.filled),
        talk.text("cache_pieces"),
        state.pieces_count,
        talk.text("cache_readers"),
        state.readers.len(),
    );
    talk.say(&text).await
}

/// `/viewed <torrent>`, `/viewed set <torrent> <file>`, `/viewed rem <torrent> [file]`
pub async fn viewed(talk: &Talk, words: &[&str]) -> Result {
    let Some(first) = words.first() else { return talk.say(talk.text("viewed_usage")).await };
    let store = Arc::clone(&talk.bot.app.store);
    let action = first.to_lowercase();
    if !matches!(&*action, "set" | "rem") {
        let Some(hash) = talk.torrent(Some(first)).await else { return talk.say(talk.text("viewed_usage")).await };
        let viewed = blocking(move || store.viewed(&hash.to_string())).await.unwrap_or_default();
        if viewed.is_empty() {
            return talk.say(talk.text("viewed_empty")).await;
        }
        let files: String = viewed.iter().map(|viewed| format!("  #{}\n", viewed.file_index)).collect();
        return talk.say(&format!("<b>{}</b>\n\n<code>{hash}</code>\n\n{files}", talk.text("viewed_list"))).await;
    }
    let Some(torrent) = words.get(1) else { return talk.say(&talk.fill("viewed_usage_action", &[&action])).await };
    let Some(hash) = talk.torrent(Some(torrent)).await else { return talk.say(talk.text("invalid_hash")).await };
    let file = words.get(2).and_then(|word| word.parse::<i64>().ok()).filter(|file| *file > 0);
    let entry = move |file_index| Viewed { hash: hash.to_string(), file_index, timecode: 0.0 };
    let (result, answer) = match (&*action, file) {
        ("set", Some(file)) => (blocking(move || store.set_viewed(&entry(file))).await, talk.fill("viewed_marked", &[&hash, &file])),
        ("set", None) => {
            return talk.say(talk.text(if words.len() < 3 { "viewed_usage_set" } else { "viewed_file_index" })).await;
        }
        // a number that is none must not clear everything
        (_, None) if words.len() > 2 => return talk.say(talk.text("viewed_file_index")).await,
        (_, Some(file)) => (blocking(move || store.remove_viewed(&entry(file))).await, talk.fill("viewed_unmarked", &[&hash, &file])),
        (_, None) => (blocking(move || store.remove_viewed(&entry(-1))).await, talk.fill("viewed_cleared", &[&hash])),
    };
    match result {
        Ok(()) => talk.say(&answer).await,
        Err(err) => talk.say(&talk.fill("settings_error", &[&escape(&err.to_string())])).await,
    }
}

pub async fn categories(talk: &Talk) -> Result {
    let torrents = talk.bot.app.library.list().await;
    if torrents.is_empty() {
        return talk.say(talk.text("no_torrents")).await;
    }
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    for torrent in &torrents {
        let category = Some(torrent.details().category).filter(|category| !category.is_empty());
        *counts.entry(category.unwrap_or_else(|| talk.text("categories_uncategorized").to_owned())).or_default() += 1;
    }
    let lines: Vec<String> = counts.iter().map(|(category, count)| format!("• {}: {count}", escape(category))).collect();
    talk.say(&format!("📁 <b>{}</b>\n\n{}", talk.text("categories_title"), lines.join("\n"))).await
}

pub async fn server(talk: &Talk) -> Result {
    let (app, text) = (&talk.bot.app, |key| talk.text(key));
    let mut lines = format!("🖥 <b>{}</b>\n\n{}: <code>{}</code>\n", text("server_title"), text("server_url"), escape(&talk.bot.host()));
    let _ = writeln!(lines, "{}: {}", text("server_port"), app.ports.http);
    if app.args.ssl {
        let _ = writeln!(lines, "SSL {}: {}", text("server_port"), app.ports.https);
    }
    let _ = writeln!(lines, "{}: {}", text("stats_torrents"), app.library.list().await.len());
    let _ = writeln!(lines, "{}: {}", text("server_streams"), active_streams());
    talk.say(&lines).await
}

pub async fn stats(talk: &Talk) -> Result {
    let torrents = talk.bot.app.library.list().await;
    if torrents.is_empty() {
        return talk.say(talk.text("no_torrents")).await;
    }
    let (mut total, mut loaded, mut active, mut seeds) = (0, 0, 0, 0);
    for status in torrents.iter().map(Found::status) {
        total += status.torrent_size;
        loaded += status.loaded_size;
        active += status.active_peers;
        seeds += status.connected_seeders;
    }
    let progress = if total > 0 { loaded as f64 / total as f64 * 100.0 } else { 0.0 };
    let text = |key| talk.text(key);
    let mut lines = format!("📊 <b>{}</b>\n\n{}: {}\n", text("stats_title"), text("stats_torrents"), torrents.len());
    let _ = writeln!(lines, "{}: {}", text("stats_total_size"), signed_size(total));
    let _ = writeln!(lines, "{}: {} ({progress:.1}%)", text("stats_loaded"), size(loaded));
    let _ = writeln!(lines, "{}: {active} {}, {seeds} {}", text("stats_peers"), text("stats_active"), text("stats_seeds"));
    let _ = writeln!(lines, "{}: {}", text("stats_streams"), active_streams());
    talk.say(&lines).await
}
