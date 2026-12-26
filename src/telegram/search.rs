//! Search for torrents, in the chat and, after the name of the bot, in any other chat.

use super::Bot;
use super::adding;
use super::api::{Button, InlineQuery, Keyboard, Place, Result};
use super::lists;
use super::talk::Talk;
use super::texts::{escape, shorten};
use crate::search::{Sources, TorrentDetails, torznab};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::ops::Range;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

/// How many results are shown at once
const PAGE: usize = 10;
const MAX_INLINE: usize = 20;
/// How long the buttons of results work, and for how many users
const LIFETIME: Duration = Duration::from_secs(600);
const MAX_USERS: usize = 1000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    All,
    Rutor,
    Torznab,
    JacRed,
}

/// Results that one search may ask of an indexer
const MAX_FOUND: usize = 100;

/// Found torrents by the number of the user, and when they were found
type ByUser = HashMap<i64, (Instant, Arc<Vec<TorrentDetails>>)>;

/// What every user has found last.
#[derive(Default)]
pub struct Results(Mutex<ByUser>);

impl Results {
    fn all(&self) -> MutexGuard<'_, ByUser> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn keep(&self, user: i64, found: Arc<Vec<TorrentDetails>>) {
        let mut all = self.all();
        all.retain(|_, (time, _)| time.elapsed() < LIFETIME);
        if all.len() >= MAX_USERS
            && let Some(oldest) = all.iter().min_by_key(|(_, (time, _))| *time).map(|(user, _)| *user)
        {
            all.remove(&oldest);
        }
        all.insert(user, (Instant::now(), found));
    }

    fn of(&self, user: i64) -> Option<Arc<Vec<TorrentDetails>>> {
        self.all().get(&user).filter(|(time, _)| time.elapsed() < LIFETIME).map(|(_, found)| Arc::clone(found))
    }
}

fn link(torrent: &TorrentDetails) -> Option<&str> {
    [&torrent.magnet, &torrent.link].into_iter().map(String::as_str).find(|link| !link.is_empty())
}

fn size_of(torrent: &TorrentDetails) -> &str {
    if torrent.size.is_empty() { "?" } else { &torrent.size }
}

/// `/search`, `/rutor`, `/jacred` and `/torznab`, which takes the number of an indexer as its last word.
pub async fn command(talk: &Talk, words: &[&str], source: Source) -> Result {
    let on = Sources::enabled(&talk.bot.app.store.sets());
    let none = Sources { rutor: false, torznab: false, jacred: false };
    let (sources, disabled, usage) = match source {
        Source::All => (on, "search_disabled_rutor", "search_usage"),
        Source::Rutor => (Sources { rutor: on.rutor, ..none }, "search_disabled_rutor", "rutor_usage"),
        Source::Torznab => (Sources { torznab: on.torznab, ..none }, "search_disabled_torznab", "torznab_usage"),
        Source::JacRed => (Sources { jacred: on.jacred, ..none }, "search_disabled_jacred", "jacred_usage"),
    };
    if sources == none {
        return talk.say(talk.text(disabled)).await;
    }
    let (query, index) = match words {
        [] => return talk.say(talk.text(usage)).await,
        [query @ .., last] if source == Source::Torznab && !query.is_empty() => match last.parse().ok().filter(|index| *index < 100) {
            Some(index) => (query, Some(index)),
            None => (words, None),
        },
        words => (words, None),
    };
    let (bot, query) = (&talk.bot, query.join(" "));
    let message = bot.api.send_text(talk.private(), talk.text("searching"), None).await?;
    let options = torznab::Options { index, limit: MAX_FOUND, ..Default::default() };
    let found = Arc::new(sources.search(&bot.app, &query, options).await);
    if found.is_empty() {
        return bot.api.edit(&message, &talk.fill("search_not_found", &[&escape(&query), &sources.names().join("+")]), None).await;
    }
    let _ = bot.api.delete(&message).await;
    bot.found.keep(talk.user.id, Arc::clone(&found));
    show(talk, &found, 0).await
}

/// Sends every result as a message with a button.
async fn show(talk: &Talk, found: &[TorrentDetails], start: usize) -> Result {
    let (bot, place): (_, Place) = (&talk.bot, talk.private());
    let page: Range<usize> = start..(start + PAGE).min(found.len());
    let mut result = Ok(());
    for (index, torrent) in page.clone().zip(&found[page.clone()]) {
        if link(torrent).is_none() {
            continue;
        }
        let TorrentDetails { title, seed, peer, .. } = torrent;
        let text = format!("{}. <b>{}</b> ({}) S:{seed} P:{peer}", index + 1, escape(title), escape(size_of(torrent)));
        let keyboard = Keyboard::row([Button::new(talk.text("btn_add"), "fadd", &index.to_string())]);
        // one that cannot be sent does not stop the others
        result = result.and(bot.api.send_text(place, &text, Some(&keyboard)).await.map(drop));
    }
    if page.end < found.len() {
        let keyboard = Keyboard::row([Button::new(format!("🔍 {}", talk.text("search_more")), "fmore", &page.end.to_string())]);
        let text = talk.fill("search_more_hint", &[&page.end, &found.len()]);
        bot.api.send_text(place, &text, Some(&keyboard)).await?;
    }
    result
}

pub async fn more(talk: &Talk, start: Option<usize>) -> Result {
    let Some(start) = start else { return talk.note(talk.text("error")).await };
    let Some(found) = talk.bot.found.of(talk.user.id).filter(|found| start < found.len()) else {
        return talk.note(talk.text("search_expired")).await;
    };
    talk.note("").await?;
    talk.forget().await;
    show(talk, &found, start).await
}

/// Adds a result.
pub async fn add(talk: &Talk, index: Option<usize>) -> Result {
    let Some(index) = index else { return talk.note(talk.text("error")).await };
    let found = talk.bot.found.of(talk.user.id);
    let Some(torrent) = found.as_ref().and_then(|found| found.get(index)) else {
        return talk.note(talk.text("search_expired")).await;
    };
    let Some(link) = link(torrent) else { return talk.note(talk.text("search_no_link")).await };
    talk.note(talk.text("search_adding")).await?;
    if adding::add(talk, link).await? { lists::torrents(talk, 0, false).await } else { Ok(()) }
}

/// Offers torrents while somebody types after the name of the bot.
pub async fn inline(bot: &Bot, query: &InlineQuery) -> Result {
    let language = bot.languages.of(query.from.id);
    let text = query.query.trim();
    let mut results: Vec<Value> = Vec::new();
    let mut offer = |title: &str, description: &str, url: &str, message: &str| {
        let mut result = json!({
            "type": "article", "id": results.len().to_string(), "title": title, "description": description,
            "input_message_content": {"message_text": escape(message), "parse_mode": "HTML"},
        });
        if !url.is_empty() {
            result["url"] = url.into();
        }
        results.push(result);
    };
    let mut left = MAX_INLINE;
    if matches!(&*text.to_lowercase(), "" | "list" | "play") {
        let host = bot.host();
        for torrent in bot.app.library.list().await.iter().take(left) {
            let hash = torrent.hash().to_string();
            let url = format!("{host}/play/{hash}/1");
            offer(&format!("▶ {}", shorten(&torrent.details().title, 60)), &format!("{}...", &hash[..8]), &url, &url);
            left -= 1;
        }
    }
    if text.len() >= 2 {
        let options = torznab::Options { limit: MAX_FOUND, ..Default::default() };
        let found = Sources::enabled(&bot.app.store.sets()).search(&bot.app, text, options).await;
        for (torrent, link) in found.iter().filter_map(|torrent| Some((torrent, link(torrent)?))).take(left) {
            let description = format!("{} S:{} P:{}", size_of(torrent), torrent.seed, torrent.peer);
            offer(&format!("➕ {}", shorten(&torrent.title, 60)), &description, "", link);
        }
    }
    if results.is_empty() {
        let (title, hint) = (language.text("no_torrents"), language.text("add_magnet"));
        let mut offer = |title: &str| {
            results.push(json!({
                "type": "article", "id": "0", "title": title, "description": hint,
                "input_message_content": {"message_text": title},
            }));
        };
        offer(title);
    }
    bot.api.answer_inline(&query.id, &results).await
}
