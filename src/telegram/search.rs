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
/// Results that are kept of one search. The list of RuTor has no limit of its own
const MAX_KEPT: usize = 1000;

/// What a search has found.
struct Found {
    /// It is in the buttons, so that those of an older search do not take results of this one
    id: String,
    time: Instant,
    torrents: Vec<TorrentDetails>,
}

/// What every user has found last, by the number of the user.
#[derive(Default)]
pub struct Results(Mutex<HashMap<i64, Arc<Found>>>);

impl Results {
    fn all(&self) -> MutexGuard<'_, HashMap<i64, Arc<Found>>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn keep(&self, user: i64, mut torrents: Vec<TorrentDetails>) -> Arc<Found> {
        torrents.truncate(MAX_KEPT);
        torrents.shrink_to_fit();
        // the numbers of a bot that was started again must not be the same
        let found = Arc::new(Found { id: format!("{:08x}", rand::random::<u32>()), time: Instant::now(), torrents });
        let mut all = self.all();
        if all.len() >= MAX_USERS
            && let Some(oldest) = all.iter().min_by_key(|(_, found)| found.time).map(|(user, _)| *user)
        {
            all.remove(&oldest);
        }
        all.insert(user, Arc::clone(&found));
        found
    }

    /// The results that a button belongs to.
    fn of(&self, user: i64, id: Option<&str>) -> Option<Arc<Found>> {
        self.all().get(&user).filter(|found| found.time.elapsed() < LIFETIME && Some(&*found.id) == id).cloned()
    }

    fn forget_old(&self) {
        self.all().retain(|_, found| found.time.elapsed() < LIFETIME);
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
    let found = sources.search(&bot.app, &query, options).await;
    if found.is_empty() {
        return bot.api.edit(&message, &talk.fill("search_not_found", &[&escape(&query), &sources.names().join("+")]), None).await;
    }
    let _ = bot.api.delete(&message).await;
    let found = bot.found.keep(talk.user.id, found);
    bot.spawn({
        let bot = Arc::clone(bot);
        async move {
            tokio::time::sleep(LIFETIME).await;
            bot.found.forget_old();
        }
    });
    show(talk, &found, 0).await
}

/// Sends every result as a message with a button.
async fn show(talk: &Talk, Found { id, torrents: found, .. }: &Found, start: usize) -> Result {
    let (bot, place): (_, Place) = (&talk.bot, talk.private());
    let page: Range<usize> = start..(start + PAGE).min(found.len());
    let mut result = Ok(());
    for (index, torrent) in page.clone().zip(&found[page.clone()]) {
        if link(torrent).is_none() {
            continue;
        }
        let TorrentDetails { title, seed, peer, .. } = torrent;
        let text = format!("{}. <b>{}</b> ({}) S:{seed} P:{peer}", index + 1, escape(title), escape(size_of(torrent)));
        let keyboard = Keyboard::row([Button::new(talk.text("btn_add"), "fadd", &format!("{index}|{id}"))]);
        // one that cannot be sent does not stop the others
        result = result.and(bot.api.send_text(place, &text, Some(&keyboard)).await.map(drop));
    }
    if page.end < found.len() {
        let keyboard = Keyboard::row([Button::new(format!("🔍 {}", talk.text("search_more")), "fmore", &format!("{}|{id}", page.end))]);
        let text = talk.fill("search_more_hint", &[&page.end, &found.len()]);
        bot.api.send_text(place, &text, Some(&keyboard)).await?;
    }
    result
}

pub async fn more(talk: &Talk, start: Option<usize>, id: Option<&str>) -> Result {
    let Some(start) = start else { return talk.note(talk.text("error")).await };
    let Some(found) = talk.bot.found.of(talk.user.id, id).filter(|found| start < found.torrents.len()) else {
        return talk.note(talk.text("search_expired")).await;
    };
    talk.note("").await?;
    talk.forget().await;
    show(talk, &found, start).await
}

/// Adds a result.
pub async fn add(talk: &Talk, index: Option<usize>, id: Option<&str>) -> Result {
    let Some(index) = index else { return talk.note(talk.text("error")).await };
    let found = talk.bot.found.of(talk.user.id, id);
    let Some(torrent) = found.as_ref().and_then(|found| found.torrents.get(index)) else {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn buttons_of_an_older_search_are_not_mixed_up() {
        let torrent = |title: &str| TorrentDetails { title: title.to_owned(), ..Default::default() };
        let results = Results::default();
        let first = results.keep(1, vec![torrent("first")]);
        let other = results.keep(2, vec![torrent("other")]);
        let second = results.keep(1, vec![torrent("second"); MAX_KEPT + 5]);
        assert!(results.of(1, Some(&first.id)).is_none() && results.of(1, None).is_none() && results.of(1, Some(&other.id)).is_none());
        assert_eq!(results.of(1, Some(&second.id)).unwrap().torrents.len(), MAX_KEPT);
        assert_eq!(results.of(2, Some(&other.id)).unwrap().torrents[0].title, "other");

        let button = Button::new("", "fmore", &format!("{MAX_KEPT}|{}", second.id));
        assert!(button.callback_data.len() <= 64, "Telegram takes no more");
    }

    #[test]
    fn old_results_are_not_kept() {
        let results = Results::default();
        results.keep(1, vec![TorrentDetails::default()]);
        let Some(long_ago) = Instant::now().checked_sub(LIFETIME) else { return };
        results.all().insert(2, Arc::new(Found { id: "a".to_owned(), time: long_ago, torrents: Vec::new() }));
        assert!(results.of(2, Some("a")).is_none());
        results.forget_old();
        assert_eq!(results.all().keys().collect::<Vec<_>>(), [&1]);
    }
}
