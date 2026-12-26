//! Adds torrents: links, files, and lists of links.

use super::api::{Document, Result};
use super::lists;
use super::talk::Talk;
use super::texts::{escape, shorten};
use crate::engine::metainfo::Spec;
use crate::engine::torrshash;
use crate::library::{Details, link as links};
use crate::web::api::torrents::{link_title, set_title};
use regex::Regex;
use std::collections::HashSet;
use std::sync::LazyLock;

/// `/add <link>`
pub async fn command(talk: &Talk, words: &[&str]) -> Result {
    if words.is_empty() {
        return talk.say(talk.text("add_usage")).await;
    }
    link(talk, &words.join(" ")).await
}

/// Adds a torrent and shows the list.
pub async fn link(talk: &Talk, link: &str) -> Result {
    if add(talk, link).await? { lists::torrents(talk, 0, false).await } else { Ok(()) }
}

/// Adds what is in a file somebody has sent.
pub async fn document(talk: &Talk, document: &Document) -> Result {
    let data = talk.bot.api.download(&document.file_id).await;
    let spec = data.map_err(|err| err.to_string()).and_then(|data| Spec::from_torrent(&data).map_err(|err| err.to_string()));
    let name = if document.file_name.is_empty() { ".torrent" } else { &document.file_name };
    let is_added = match spec {
        Ok(spec) => start(talk, spec, Details::default(), name).await?,
        Err(err) => failed(talk, &err).await?,
    };
    if is_added { lists::torrents(talk, 0, false).await } else { Ok(()) }
}

/// `/import`: adds all links and hashes in a text.
pub async fn import(talk: &Talk, text: &str) -> Result {
    let text = text.trim().trim_start_matches("/import").trim();
    if text.is_empty() {
        return talk.say(talk.text("import_usage")).await;
    }
    let links = find_links(text);
    if links.is_empty() {
        return talk.say(talk.text("import_no_links")).await;
    }
    let mut added = 0;
    for link in &links {
        if add(talk, link).await? {
            added += 1;
        }
    }
    talk.say(&talk.fill("import_done", &[&added, &links.len()])).await
}

fn find_links(text: &str) -> Vec<String> {
    static LINKS: LazyLock<[Regex; 3]> = LazyLock::new(|| {
        [r"magnet:\?\S+", r"torrs://\S+", r"\b[a-fA-F0-9]{40}\b"].map(|expression| Regex::new(expression).expect("the expression is valid"))
    });
    let [magnets, tokens, hashes] = &*LINKS;
    let of = |expression: &'static Regex| expression.find_iter(text).map(|found| found.as_str().to_owned());
    let links = of(magnets).chain(of(tokens)).collect::<Vec<_>>();
    // the hash of a magnet link is no torrent of its own
    let is_known = |hash: &str| links.iter().any(|link| link.to_lowercase().contains(hash));
    let hashes = of(hashes).map(|hash| hash.to_lowercase()).filter(|hash| !is_known(hash)).collect::<Vec<_>>();
    let mut seen = HashSet::new();
    links.iter().cloned().chain(hashes).filter(|link| seen.insert(link.clone())).collect()
}

/// Adds a torrent and tells how it goes. The result is whether it was added.
pub async fn add(talk: &Talk, link: &str) -> Result<bool> {
    let link = link.trim().replace("&amp;", "&");
    let is_token = link.get(..torrshash::SCHEME.len()).is_some_and(|scheme| scheme.eq_ignore_ascii_case(torrshash::SCHEME));
    let parsed = if is_token {
        links::parse_token(&format!("{}{}", torrshash::SCHEME, &link[torrshash::SCHEME.len()..])).map_err(|err| err.to_string())
    } else if ["magnet:", "http:", "https:"].iter().any(|scheme| link.to_lowercase().starts_with(scheme)) || !link.contains(':') {
        links::parse(&link).await.map(|spec| (spec, Details::default())).map_err(|err| err.to_string())
    } else {
        // above all files of the server
        Err(format!("unknown link {link}"))
    };
    match parsed {
        Ok((spec, details)) => start(talk, spec, details, &link).await,
        Err(err) => failed(talk, &err).await,
    }
}

async fn failed(talk: &Talk, reason: &str) -> Result<bool> {
    tracing::error!("tg add err: {reason}");
    talk.say(&talk.fill("add_error", &[&escape(reason)])).await?;
    Ok(false)
}

async fn start(talk: &Talk, spec: Spec, details: Details, label: &str) -> Result<bool> {
    let (api, app) = (&talk.bot.api, &talk.bot.app);
    let message = api.send_text(talk.private(), talk.text("connecting"), None).await?;
    let title = link_title(&spec);
    let entry = match app.library.add(spec, details).await {
        Ok(entry) => entry,
        Err(err) => {
            tracing::error!("tg add err: {err}");
            api.edit(&message, &talk.fill("add_error", &[&err]), None).await?;
            return Ok(false);
        }
    };
    if entry.info().is_none() {
        api.edit(&message, talk.text("add_getting_meta"), None).await?;
    }
    if !entry.ready().await {
        tracing::error!("tg add err: timeout connection get torrent info");
        api.edit(&message, talk.text("add_timeout"), None).await?;
        return Ok(false);
    }
    set_title(&entry, &title);
    app.library.save(&entry).await;
    app.torrents_changed();
    api.edit(&message, &talk.fill("add_success", &[&escape(&shorten(label, 80))]), None).await?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_are_found_in_a_text() {
        let (a, b) = ("A".repeat(40), "b".repeat(40));
        let magnet = format!("magnet:?xt=urn:btih:{a}&dn=x");
        let text = format!("1. {magnet}\n2. {magnet} torrs://abc, {b} {b} x{b} {a}");
        assert_eq!(find_links(&text), [magnet, "torrs://abc,".to_owned(), b]);
        assert!(find_links("nothing here").is_empty());
    }
}
