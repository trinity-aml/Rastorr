//! Messages the bot keeps up to date for some time: the state of a torrent and its cache.

use super::Bot;
use super::api::{Button, Keyboard, Message, Result};
use super::lists::{self, List};
use super::snake;
use super::talk::Talk;
use super::texts::{Language, escape, signed_size, size, speed};
use crate::config::InfoHash;
use crate::library::Found;
use crate::library::entry::Entry;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

/// How long a message is kept up to date, and how long to wait for the info of a torrent
const LIFETIME: Duration = Duration::from_secs(120);

/// What a message shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum View {
    Status,
    Cache { columns: usize, rows: usize },
}

impl View {
    pub fn of_button(action: &str, arguments: &[&str]) -> Option<Self> {
        let number = |at: usize, max: usize| arguments.get(at).and_then(|text| text.parse().ok()).filter(|number| (1..=max).contains(number));
        match action {
            "fstatus" | "fstatusrefresh" | "fstatusstop" => Some(Self::Status),
            "fsnakerefresh" | "fsnakestop" => Some(Self::Cache {
                columns: number(0, snake::MAX_COLUMNS).unwrap_or(snake::COLUMNS),
                rows: number(1, snake::MAX_ROWS).unwrap_or(snake::ROWS),
            }),
            _ => None,
        }
    }

    fn interval(self) -> Duration {
        Duration::from_secs(if self == Self::Status { 5 } else { 2 })
    }

    fn keyboard(self, language: Language, hash: InfoHash, is_live: bool) -> Keyboard {
        let (renew, stop, argument) = match self {
            Self::Status => ("fstatusrefresh", "fstatusstop", hash.to_string()),
            Self::Cache { columns, rows } => ("fsnakerefresh", "fsnakestop", format!("{hash}|{columns}|{rows}")),
        };
        if !is_live {
            return Keyboard::row([Button::new(language.text("status_refresh_btn"), renew, &argument)]);
        }
        Keyboard::row([Button::new("🔄", renew, &argument), Button::new(language.text("status_stop_btn"), stop, &argument)])
    }

    /// `None` if there is nothing to show.
    fn text(self, language: Language, found: &Found, start: &mut u32) -> Option<String> {
        let Self::Cache { columns, rows } = self else { return Some(describe(language, found)) };
        let Found::Live(entry) = found else { return None };
        let state = entry.cache_state()?;
        Some(snake::draw(language, &state, columns, rows, start))
    }

    /// The text with a remark under it.
    fn with_remark(self, text: Option<String>, hash: InfoHash, remark: &str) -> String {
        let gap = if self == Self::Status { "\n\n" } else { "\n" };
        format!("{}{gap}{remark}", text.unwrap_or_else(|| format!("<code>{hash}</code>")))
    }
}

/// The messages that are being updated, by chat and number.
#[derive(Default)]
pub struct LiveMessages {
    running: Mutex<HashMap<(i64, i64), Running>>,
}

#[derive(Clone, Default)]
struct Running {
    token: CancellationToken,
    /// Where the picture of the cache starts
    start: Arc<AtomicU32>,
}

impl LiveMessages {
    fn running(&self) -> MutexGuard<'_, HashMap<(i64, i64), Running>> {
        self.running.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn start(&self, message: &Message, start: u32) -> Running {
        let running = Running { start: Arc::new(start.into()), ..Running::default() };
        self.running().insert((message.chat.id, message.id), running.clone());
        running
    }

    /// Returns where the picture started.
    fn stop(&self, message: &Message) -> u32 {
        let Some(running) = self.running().remove(&(message.chat.id, message.id)) else { return 0 };
        running.token.cancel();
        running.start.load(Relaxed)
    }
}

/// Describes a torrent in several lines.
pub fn describe(language: Language, found: &Found) -> String {
    let status = found.status();
    let cache = match found {
        Found::Live(entry) => entry.cache_state(),
        Found::Saved(_) => None,
    };
    let text = |key| language.text(key);
    let mut lines = vec![format!("<b>{}</b>", escape(&status.title)), format!("{}: {}", text("status_label"), status.stat_string)];
    let mut sizes = format!("{}: {}", text("status_size"), signed_size(status.torrent_size));
    if let Some(cache) = cache {
        let (filled, capacity, readers) = (size(cache.filled), size(cache.capacity), cache.readers.len());
        sizes += &format!(" | {}: {filled} / {capacity} · {readers} {}", text("status_cache"), text("status_streams"));
    }
    let (down, up) = (speed(language, status.download_speed), speed(language, status.upload_speed));
    let (active, seeds) = (status.active_peers, status.connected_seeders);
    lines.push(sizes);
    lines.push(format!("{}: {down} | {}: {up}", text("status_download"), text("status_upload")));
    lines.push(format!("{}: {active} {}, {seeds} {}", text("stats_peers"), text("stats_active"), text("stats_seeds")));
    lines.push(format!("<code>{}</code>", status.hash));
    lines.join("\n")
}

/// `/status`: one torrent, or all of them.
pub async fn status(talk: &Talk, words: &[&str]) -> Result {
    match talk.torrent(words.first()).await {
        Some(hash) => open(talk, hash, View::Status).await,
        None => lists::show(talk, List::States, 0).await,
    }
}

/// `/snake <torrent> [columns] [rows]`
pub async fn snake(talk: &Talk, words: &[&str]) -> Result {
    let Some(hash) = talk.torrent(words.first()).await else {
        return talk.say(talk.text("snake_usage")).await;
    };
    let view = View::of_button("fsnakerefresh", words.get(1..).unwrap_or_default()).unwrap_or(View::Status);
    open(talk, hash, view).await
}

pub async fn open_pressed(talk: &Talk, hash: InfoHash, view: View) -> Result {
    if !talk.bot.app.library.contains(hash).await {
        return talk.note(talk.text("torrent_not_found")).await;
    }
    talk.note("").await?;
    open(talk, hash, view).await
}

/// Replaces a message by a new one at the end of the chat.
pub async fn renew(talk: &Talk, hash: InfoHash, view: View) -> Result {
    if !talk.bot.app.library.contains(hash).await {
        return talk.note(talk.text("torrent_not_found")).await;
    }
    if let Some(message) = &talk.message {
        talk.bot.live.stop(message);
    }
    talk.forget().await;
    talk.note("").await?;
    open(talk, hash, view).await
}

pub async fn stop(talk: &Talk, hash: InfoHash, view: View) -> Result {
    let (bot, language) = (&talk.bot, talk.language());
    if let Some(message) = &talk.message {
        let mut start = bot.live.stop(message);
        let text = bot.app.library.get(hash).await.and_then(|found| view.text(language, &found, &mut start));
        let text = view.with_remark(text, hash, language.text("status_stopped"));
        let _ = bot.api.edit(message, &text, Some(&view.keyboard(language, hash, false))).await;
    }
    talk.note("🛑").await
}

/// Sends a message to the user and keeps it up to date.
async fn open(talk: &Talk, hash: InfoHash, view: View) -> Result {
    let (bot, language) = (&talk.bot, talk.language());
    let library = &bot.app.library;
    let Some(found) = library.get(hash).await else { return talk.say(&talk.not_found(hash)).await };
    let Some(entry) = library.load(found).await else {
        return talk.say(&talk.fill("cache_unavailable", &[&hash])).await;
    };
    let is_ready = entry.info().is_some() && entry.ready().await;
    let mut start = 0;
    let text = is_ready.then(|| Found::Live(entry.clone())).and_then(|found| view.text(language, &found, &mut start));
    let keyboard = text.is_some().then(|| view.keyboard(language, hash, true));
    let text = text.unwrap_or_else(|| language.text("status_waiting").to_owned());
    let message = bot.api.send_text(talk.private(), &text, keyboard.as_ref()).await?;
    let update = update(Arc::clone(bot), language, message, entry, view, is_ready.then_some(start));
    bot.spawn(update);
    Ok(())
}

async fn update(bot: Arc<Bot>, language: Language, message: Message, entry: Arc<Entry>, view: View, shown: Option<u32>) {
    let hash = entry.hash();
    if shown.is_none() && !tokio::time::timeout(LIFETIME, entry.ready()).await.unwrap_or(false) {
        let text = format!("{}\n\n{}", language.text("status_waiting"), language.text("status_auto_ended"));
        let _ = bot.api.edit(&message, &text, None).await;
        return;
    }
    let Running { token, start } = bot.live.start(&message, shown.unwrap_or_default());
    let end = Instant::now() + LIFETIME;
    let mut pause = if shown.is_some() { view.interval() } else { Duration::ZERO };
    let work = async {
        loop {
            tokio::time::sleep(pause).await;
            pause = view.interval();
            let is_over = Instant::now() >= end;
            let found = bot.app.library.get(hash).await;
            let is_live = found.is_some() && !is_over;
            let mut first = start.load(Relaxed);
            let text = found.as_ref().and_then(|found| view.text(language, found, &mut first));
            start.store(first, Relaxed);
            let text = match (&found, text) {
                (None, _) => view.with_remark(None, hash, language.text("status_torrent_gone")),
                (_, text) if is_over => view.with_remark(text, hash, language.text("status_auto_ended")),
                (_, Some(text)) => text,
                // the torrent has just been started again
                (_, None) => continue,
            };
            match bot.api.edit(&message, &text, Some(&view.keyboard(language, hash, is_live))).await {
                Ok(()) if is_live => {}
                Err(err) if is_live && err.is_temporary() => tracing::debug!("Telegram bot cannot update a message: {err}"),
                _ => return,
            }
        }
    };
    if token.run_until_cancelled(work).await.is_some() {
        bot.live.stop(&message);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_stays_of_messages_that_have_ended() {
        let messages = LiveMessages::default();
        let message: Message = serde_json::from_value(serde_json::json!({"message_id": 7, "chat": {"id": 1}})).unwrap();
        let running = messages.start(&message, 5);
        running.start.store(9, Relaxed);
        assert_eq!((messages.stop(&message), messages.stop(&message)), (9, 0));
        assert!(running.token.is_cancelled() && messages.running().is_empty());
    }

    #[test]
    fn views_survive_in_buttons() {
        let hash = InfoHash([0xab; 20]);
        for view in [View::Status, View::Cache { columns: 7, rows: 2 }] {
            for button in &view.keyboard(Language::English, hash, true).inline_keyboard[0] {
                let data: Vec<&str> = button.callback_data.trim_start_matches('\x0c').split('|').collect();
                assert_eq!(View::of_button(data[0], &data[2..]), Some(view));
                assert!(button.callback_data.len() <= 64, "Telegram takes no more");
            }
        }
        let big = View::of_button("fsnakestop", &["51", "x"]);
        assert_eq!(big, Some(View::Cache { columns: snake::COLUMNS, rows: snake::ROWS }));
    }
}
